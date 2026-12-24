//! Safe one-sided copying and transactional file ↔ folder replacement for
//! Folder Compare entries.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::fsutil;

fn validate_rel_path(rel_path: &Path) -> io::Result<()> {
    if rel_path.as_os_str().is_empty()
        || rel_path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid relative path for copy.",
        ));
    }
    Ok(())
}

fn ensure_not_into_self_or_descendant(src: &Path, dst: &Path) -> io::Result<()> {
    let Ok(src_canon) = fs::canonicalize(src) else {
        return Ok(());
    };
    let dst_resolved = if let Ok(canon) = fs::canonicalize(dst) {
        canon
    } else if let (Some(parent), Some(name)) = (dst.parent(), dst.file_name()) {
        let parent_dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let Ok(parent_canon) = fs::canonicalize(parent_dir) else {
            return Ok(());
        };
        parent_canon.join(name)
    } else {
        return Ok(());
    };
    if dst_resolved == src_canon || dst_resolved.starts_with(&src_canon) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Cannot copy a folder into itself or one of its descendants.",
        ));
    }
    Ok(())
}

fn unique_sibling_path(parent: &Path, prefix: &str) -> PathBuf {
    let nonce = REPLACE_TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    parent.join(format!(
        ".based-{prefix}-{}-{stamp}-{nonce}.tmp",
        std::process::id()
    ))
}

fn remove_staged_entry(path: &Path, is_dir: bool) {
    if is_dir {
        let _ = fs::remove_dir_all(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

/// Copy a one-sided file or folder from `src_root/rel_path` to
/// `dst_root/rel_path` without overwriting any existing destination.
///
/// Missing parent directories under `dst_root` are created. Symlinked
/// directories are skipped to avoid cycles, matching [`super::scan_folders`].
pub fn copy_side_entry(src_root: &Path, dst_root: &Path, rel_path: &Path) -> io::Result<()> {
    validate_rel_path(rel_path)?;
    let src = src_root.join(rel_path);
    let dst = dst_root.join(rel_path);
    if fs::symlink_metadata(&dst).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The destination already exists.",
        ));
    }
    let src_sym_meta = fs::symlink_metadata(&src)?;
    if src_sym_meta.file_type().is_dir() {
        ensure_not_into_self_or_descendant(&src, &dst)?;
    }
    if let Some(parent) = dst.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    copy_entry_recursive(&src, &dst)
}

static REPLACE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReplaceKind {
    File,
    SymlinkFile,
    Dir,
}

fn classify_replace_entry(path: &Path) -> io::Result<(ReplaceKind, fs::Metadata)> {
    let sym_meta = fs::symlink_metadata(path)?;
    let ft = sym_meta.file_type();
    if ft.is_symlink() {
        match fs::metadata(path) {
            Ok(target) if target.is_file() => Ok((ReplaceKind::SymlinkFile, sym_meta)),
            Ok(target) if target.is_dir() => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Symbolic links to folders cannot be replaced or copied.",
            )),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Only regular files, folders, and file symlinks can be replaced.",
            )),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Broken symbolic links cannot be replaced or copied.",
            )),
        }
    } else if ft.is_dir() {
        Ok((ReplaceKind::Dir, sym_meta))
    } else if ft.is_file() {
        Ok((ReplaceKind::File, sym_meta))
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Only regular files, folders, and file symlinks can be replaced.",
        ))
    }
}

/// Transactionally replace `dst_root/rel_path` with `src_root/rel_path`.
///
/// Supports regular files, file symlinks (copied as symlinks, never followed),
/// and real folders, including file ↔ folder overwrites. Refuses special
/// entries, broken symlinks, symlinked directories, folder-into-itself or
/// descendant copies, missing sources, and invalid relative paths.
///
/// The incoming entry is staged completely in a unique hidden sibling before
/// the existing destination is moved aside to a unique hidden backup path with
/// a no-replace rename. If installing the staged entry fails, the backup is
/// restored. After installation succeeds, the backup is removed; if backup
/// cleanup fails, an error naming the leftover path is returned without rolling
/// back the installed destination.
pub fn replace_side_entry(src_root: &Path, dst_root: &Path, rel_path: &Path) -> io::Result<()> {
    validate_rel_path(rel_path)?;
    let src = src_root.join(rel_path);
    let dst = dst_root.join(rel_path);

    let (src_kind, _src_meta) = classify_replace_entry(&src)?;
    if src_kind == ReplaceKind::Dir {
        ensure_not_into_self_or_descendant(&src, &dst)?;
    }

    let existing = match classify_replace_entry(&dst) {
        Ok((kind, meta)) => Some((kind, meta)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };

    let existing_permissions = match (src_kind, &existing) {
        (ReplaceKind::File, Some((ReplaceKind::File, meta))) => Some(meta.permissions()),
        _ => None,
    };

    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    // Stage the incoming entry completely before touching the destination.
    let mut staged_path = None;
    let staged_is_dir = src_kind == ReplaceKind::Dir;
    match src_kind {
        ReplaceKind::File => {
            let mut src_file = File::open(&src)?;
            let mut opened = None;
            let mut last_error = None;
            for attempt in 0..4 {
                let candidate = unique_sibling_path(parent, "stage");
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(true);
                if let Some(permissions) = &existing_permissions {
                    use std::os::unix::fs::PermissionsExt;
                    options.mode(permissions.mode() & 0o777);
                }
                match options.open(&candidate) {
                    Ok(file) => {
                        opened = Some((candidate, file));
                        break;
                    }
                    Err(err) => {
                        let retry = matches!(
                            err.kind(),
                            io::ErrorKind::AlreadyExists | io::ErrorKind::Interrupted
                        ) && attempt < 3;
                        last_error = Some(err);
                        if !retry {
                            break;
                        }
                    }
                }
            }
            let Some((candidate, mut temp_file)) = opened else {
                return Err(
                    last_error.unwrap_or_else(|| io::Error::other("Could not create temp file."))
                );
            };
            let copy_result =
                io::copy(&mut src_file, &mut temp_file).and_then(|_| temp_file.sync_all());
            if let Err(err) = copy_result {
                drop(temp_file);
                remove_staged_entry(&candidate, false);
                return Err(err);
            }
            if let Some(permissions) = &existing_permissions {
                let _ = temp_file.set_permissions(permissions.clone());
            }
            drop(temp_file);
            staged_path = Some(candidate);
        }
        ReplaceKind::SymlinkFile => {
            let target = fs::read_link(&src)?;
            let mut last_error = None;
            for attempt in 0..4 {
                let candidate = unique_sibling_path(parent, "stage");
                #[cfg(unix)]
                let res = std::os::unix::fs::symlink(&target, &candidate);
                match res {
                    Ok(()) => {
                        staged_path = Some(candidate);
                        break;
                    }
                    Err(err) => {
                        let retry = err.kind() == io::ErrorKind::AlreadyExists && attempt < 3;
                        last_error = Some(err);
                        if !retry {
                            break;
                        }
                    }
                }
            }
            if staged_path.is_none() {
                return Err(last_error
                    .unwrap_or_else(|| io::Error::other("Could not stage symbolic link.")));
            }
        }
        ReplaceKind::Dir => {
            let mut last_error = None;
            for attempt in 0..4 {
                let candidate = unique_sibling_path(parent, "stage");
                match fs::create_dir(&candidate) {
                    Ok(()) => {
                        let mut failed = None;
                        match fs::read_dir(&src) {
                            Ok(entries) => {
                                for entry in entries {
                                    match entry.and_then(|e| {
                                        copy_entry_recursive(
                                            &e.path(),
                                            &candidate.join(e.file_name()),
                                        )
                                    }) {
                                        Ok(()) => {}
                                        Err(err) => {
                                            failed = Some(err);
                                            break;
                                        }
                                    }
                                }
                            }
                            Err(err) => failed = Some(err),
                        }
                        if let Some(err) = failed {
                            remove_staged_entry(&candidate, true);
                            return Err(err);
                        }
                        staged_path = Some(candidate);
                        break;
                    }
                    Err(err) => {
                        let retry = err.kind() == io::ErrorKind::AlreadyExists && attempt < 3;
                        last_error = Some(err);
                        if !retry {
                            break;
                        }
                    }
                }
            }
            if staged_path.is_none() {
                return Err(
                    last_error.unwrap_or_else(|| io::Error::other("Could not stage folder."))
                );
            }
        }
    }

    let staged = staged_path.expect("staged path set on success");

    let Some((dst_kind, _)) = existing else {
        // Destination did not exist when checked; install without replacing.
        return match fsutil::rename_noreplace(&staged, &dst) {
            Ok(()) => {
                fsutil::sync_parent_dir(parent);
                Ok(())
            }
            Err(err) => {
                remove_staged_entry(&staged, staged_is_dir);
                Err(err)
            }
        };
    };

    // Move existing destination to a unique hidden backup sibling using no-replace rename.
    let mut backup_path = None;
    let mut last_error = None;
    for attempt in 0..4 {
        let candidate = unique_sibling_path(parent, "backup");
        match fsutil::rename_noreplace(&dst, &candidate) {
            Ok(()) => {
                backup_path = Some(candidate);
                break;
            }
            Err(err) => {
                let retry = err.kind() == io::ErrorKind::AlreadyExists && attempt < 3;
                last_error = Some(err);
                if !retry {
                    break;
                }
            }
        }
    }
    let Some(backup) = backup_path else {
        remove_staged_entry(&staged, staged_is_dir);
        return Err(last_error.unwrap_or_else(|| {
            io::Error::other("Could not move existing destination to backup.")
        }));
    };

    // Atomically install the staged entry at the destination path.
    if let Err(err) = fsutil::rename_noreplace(&staged, &dst) {
        let _ = fsutil::rename_noreplace(&backup, &dst);
        remove_staged_entry(&staged, staged_is_dir);
        return Err(err);
    }

    // Installation succeeded; clean up backup without rolling back on cleanup failure.
    let backup_is_dir = dst_kind == ReplaceKind::Dir;
    let cleanup = if backup_is_dir {
        fs::remove_dir_all(&backup)
    } else {
        fs::remove_file(&backup)
    };
    fsutil::sync_parent_dir(parent);
    if let Err(err) = cleanup {
        return Err(io::Error::new(
            err.kind(),
            format!(
                "Replaced destination, but could not remove backup {}: {err}",
                backup.display()
            ),
        ));
    }
    Ok(())
}

fn copy_entry_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        if let Ok(target_meta) = fs::metadata(src)
            && target_meta.is_dir()
        {
            // Skip symlinked directories to avoid cycles.
            return Ok(());
        }
        let target = fs::read_link(src)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, dst)?;
        return Ok(());
    }
    if ft.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_entry_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if ft.is_file() {
        fs::copy(src, dst)?;
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Only regular files, folders, and file symlinks can be copied.",
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tests::temp_dir;
    use super::*;
    use crate::core::MAX_OPEN_BYTES;
    use std::os::unix::fs::symlink;

    #[test]
    fn copy_side_entry_copies_files_and_folders_without_overwriting() {
        let root = temp_dir("copy-side");
        let left = root.join("left");
        let right = root.join("right");
        fs::create_dir_all(left.join("extra_dir/sub")).unwrap();
        fs::create_dir_all(&right).unwrap();
        fs::write(left.join("bin.dat"), [0u8, 159, 146, 150, 0]).unwrap();
        fs::write(left.join("extra_dir/sub/note.txt"), "hello\n").unwrap();

        copy_side_entry(&left, &right, Path::new("bin.dat")).unwrap();
        assert_eq!(
            fs::read(right.join("bin.dat")).unwrap(),
            vec![0u8, 159, 146, 150, 0]
        );
        assert_eq!(
            copy_side_entry(&left, &right, Path::new("bin.dat"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );

        copy_side_entry(&left, &right, Path::new("extra_dir")).unwrap();
        assert_eq!(
            fs::read_to_string(right.join("extra_dir/sub/note.txt")).unwrap(),
            "hello\n"
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn replace_side_entry_handles_files_folders_symlinks_and_validation() {
        let base = temp_dir("replace_side_entry");
        let left = base.join("left");
        let right = base.join("right");
        fs::create_dir_all(left.join("sub")).unwrap();
        fs::create_dir_all(right.join("sub")).unwrap();

        // 1. Replaces an existing file and preserves permissions.
        fs::write(left.join("a.txt"), "new content").unwrap();
        fs::write(right.join("a.txt"), "old content").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(right.join("a.txt"), fs::Permissions::from_mode(0o640)).unwrap();
        }
        replace_side_entry(&left, &right, Path::new("a.txt")).unwrap();
        assert_eq!(
            fs::read_to_string(right.join("a.txt")).unwrap(),
            "new content"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(right.join("a.txt"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o640
            );
        }

        // 2. Streams a file larger than MAX_OPEN_BYTES (16 MiB).
        let big_size = MAX_OPEN_BYTES + 4096;
        let big_data = vec![b'x'; big_size as usize];
        fs::write(left.join("big.bin"), &big_data).unwrap();
        fs::write(right.join("big.bin"), b"small").unwrap();
        replace_side_entry(&left, &right, Path::new("big.bin")).unwrap();
        assert_eq!(fs::metadata(right.join("big.bin")).unwrap().len(), big_size);

        // 3. Replaces a folder with a file.
        fs::write(left.join("file_over_dir"), "plain").unwrap();
        fs::create_dir_all(right.join("file_over_dir/nested")).unwrap();
        fs::write(right.join("file_over_dir/nested/old.txt"), "old").unwrap();
        replace_side_entry(&left, &right, Path::new("file_over_dir")).unwrap();
        assert!(
            fs::symlink_metadata(right.join("file_over_dir"))
                .unwrap()
                .is_file()
        );
        assert_eq!(
            fs::read_to_string(right.join("file_over_dir")).unwrap(),
            "plain"
        );

        // 4. Replaces a file with a folder.
        fs::create_dir_all(left.join("dir_over_file/sub")).unwrap();
        fs::write(left.join("dir_over_file/sub/new.txt"), "inside").unwrap();
        fs::write(right.join("dir_over_file"), "old file").unwrap();
        replace_side_entry(&left, &right, Path::new("dir_over_file")).unwrap();
        assert!(
            fs::symlink_metadata(right.join("dir_over_file"))
                .unwrap()
                .is_dir()
        );
        assert_eq!(
            fs::read_to_string(right.join("dir_over_file/sub/new.txt")).unwrap(),
            "inside"
        );

        // 5. Replaces a folder with another folder.
        fs::create_dir_all(left.join("dir_over_dir")).unwrap();
        fs::write(left.join("dir_over_dir/new.txt"), "new").unwrap();
        fs::create_dir_all(right.join("dir_over_dir")).unwrap();
        fs::write(right.join("dir_over_dir/old.txt"), "old").unwrap();
        replace_side_entry(&left, &right, Path::new("dir_over_dir")).unwrap();
        assert!(right.join("dir_over_dir/new.txt").is_file());
        assert!(!right.join("dir_over_dir/old.txt").exists());

        // 6. Symlink to file is copied as a symlink, not followed.
        let ext_target = base.join("ext_target.txt");
        fs::write(&ext_target, "external").unwrap();
        symlink(&ext_target, left.join("sym.txt")).unwrap();
        fs::write(right.join("sym.txt"), "old").unwrap();
        replace_side_entry(&left, &right, Path::new("sym.txt")).unwrap();
        let sym_meta = fs::symlink_metadata(right.join("sym.txt")).unwrap();
        assert!(sym_meta.file_type().is_symlink());
        assert_eq!(fs::read_link(right.join("sym.txt")).unwrap(), ext_target);
        assert_eq!(fs::read_to_string(&ext_target).unwrap(), "external");

        // 7. Refuses path traversal and empty paths.
        assert!(replace_side_entry(&left, &right, Path::new("")).is_err());
        assert!(replace_side_entry(&left, &right, Path::new("../outside")).is_err());
        assert!(replace_side_entry(&left, &right, Path::new("/etc/passwd")).is_err());

        // 8. Refuses broken symlink source and leaves destination untouched.
        symlink(base.join("missing-target"), left.join("broken")).unwrap();
        fs::write(right.join("broken"), "keep").unwrap();
        assert!(replace_side_entry(&left, &right, Path::new("broken")).is_err());
        assert_eq!(fs::read_to_string(right.join("broken")).unwrap(), "keep");

        // 9. Refuses symlinked directory source and destination.
        let ext_dir = base.join("ext_dir");
        fs::create_dir_all(&ext_dir).unwrap();
        symlink(&ext_dir, left.join("dir_link")).unwrap();
        fs::write(right.join("dir_link"), "keep").unwrap();
        assert!(replace_side_entry(&left, &right, Path::new("dir_link")).is_err());
        assert_eq!(fs::read_to_string(right.join("dir_link")).unwrap(), "keep");

        // 10. Refuses copying a folder into itself or a descendant.
        let nested_parent = base.join("nested_src");
        fs::create_dir_all(nested_parent.join("item/sub")).unwrap();
        assert_eq!(
            replace_side_entry(
                &nested_parent,
                &nested_parent.join("item"),
                Path::new("item")
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            copy_side_entry(
                &nested_parent,
                &nested_parent.join("item/sub"),
                Path::new("item")
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidInput
        );

        // 11. Missing source leaves destination untouched.
        fs::write(right.join("only_dst.txt"), "original").unwrap();
        assert!(replace_side_entry(&left, &right, Path::new("only_dst.txt")).is_err());
        assert_eq!(
            fs::read_to_string(right.join("only_dst.txt")).unwrap(),
            "original"
        );

        let _ = fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn replace_side_entry_unwritable_parent_leaves_destination_untouched() {
        use std::os::unix::fs::PermissionsExt;

        let base = temp_dir("replace_unwritable");
        let left = base.join("left");
        let right = base.join("right");
        let src_dir = left.join("locked");
        let dst_dir = right.join("locked");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();
        fs::write(src_dir.join("target.txt"), "new content").unwrap();
        fs::write(dst_dir.join("target.txt"), "original").unwrap();

        let original_mode = fs::metadata(&dst_dir).unwrap().permissions().mode();
        fs::set_permissions(&dst_dir, fs::Permissions::from_mode(0o555)).unwrap();

        // When running as root, chmod 0o555 does not deny writes; only assert failure
        // when the OS actually rejected staging.
        let res = replace_side_entry(&left, &right, Path::new("locked/target.txt"));
        fs::set_permissions(&dst_dir, fs::Permissions::from_mode(original_mode)).unwrap();
        if let Err(err) = res {
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(
                fs::read_to_string(dst_dir.join("target.txt")).unwrap(),
                "original"
            );
            // No leftover temp/backup files in the parent directory.
            let entries: Vec<_> = fs::read_dir(&dst_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(entries, vec!["target.txt".to_string()]);
        }

        let _ = fs::remove_dir_all(base);
    }
}
