//! The central baseline store.
//!
//! A document's identity is its canonical absolute path. The store mirrors
//! that path beneath `$XDG_DATA_HOME/based/baselines`, so a document at
//! `/home/you/notes/todo.md` has its baseline at
//! `.../based/baselines/home/you/notes/todo.md`.
//!
//! Baselines are plain byte-for-byte text files with no metadata. Existence
//! and modification time are enough.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use super::MAX_OPEN_BYTES;
use super::fsutil::{ReadError, data_home, prune_empty_dirs, read_utf8_limited, write_private};

#[derive(Debug, Clone)]
pub struct BaselineStore {
    root: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LivePathState {
    /// The live file exists.
    Present,
    /// The live file is missing, but its location is reachable.
    Orphan,
    /// An ancestor mount (for example an unshared `/mnt/chromeos` folder) is
    /// absent, so the app cannot know whether the file still exists.
    Unavailable,
}

/// How a baseline is linked to another document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkMode {
    /// The baseline changes owner: the old baseline is removed. Used for
    /// orphans, whose old live file is gone.
    Move,
    /// The baseline is duplicated: the original stays with its own file.
    Copy,
}

#[derive(Debug, Clone)]
pub struct BaselineEntry {
    pub baseline_path: PathBuf,
    pub live_path: PathBuf,
    pub modified: Option<SystemTime>,
    pub state: LivePathState,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FolderBaselineStatus {
    pub has_baselines: bool,
    pub diffed: Vec<PathBuf>,
}

impl Default for BaselineStore {
    fn default() -> Self {
        Self::at(data_home().join("based").join("baselines"))
    }
}

impl BaselineStore {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Map an already-canonical live path into the store.
    pub fn baseline_path_for_canonical(&self, canonical: &Path) -> PathBuf {
        let mut relative = PathBuf::new();
        for component in canonical.components() {
            if let Component::Normal(value) = component {
                relative.push(value);
            }
        }
        self.root.join(relative)
    }

    pub fn read_for_canonical(&self, canonical: &Path) -> Result<Option<String>, ReadError> {
        let path = self.baseline_path_for_canonical(canonical);
        match read_utf8_limited(&path, MAX_OPEN_BYTES) {
            Ok(text) => Ok(Some(text)),
            Err(ReadError::Io(err)) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// True when a baseline file exists for the canonical live path.
    pub fn has_for_canonical(&self, canonical: &Path) -> bool {
        self.baseline_path_for_canonical(canonical).is_file()
    }

    /// The baseline file's modification time, for the Diff Mode header.
    pub fn mtime_for_canonical(&self, canonical: &Path) -> Option<SystemTime> {
        fs::metadata(self.baseline_path_for_canonical(canonical))
            .ok()?
            .modified()
            .ok()
    }

    pub fn write_for_canonical(&self, canonical: &Path, text: &str) -> io::Result<()> {
        if text.len() as u64 > MAX_OPEN_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the baseline is larger than the supported size limit",
            ));
        }
        let path = self.baseline_path_for_canonical(canonical);
        write_private(&self.root, &path, text, true)
    }

    /// Write a baseline only if no entry already exists at `canonical`'s
    /// baseline path. Fails with [`io::ErrorKind::AlreadyExists`] without
    /// modifying an existing baseline.
    pub fn write_for_canonical_if_absent(&self, canonical: &Path, text: &str) -> io::Result<()> {
        if text.len() as u64 > MAX_OPEN_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the baseline is larger than the supported size limit",
            ));
        }
        let path = self.baseline_path_for_canonical(canonical);
        write_private(&self.root, &path, text, false)
    }

    pub fn delete_for_canonical(&self, canonical: &Path) -> io::Result<()> {
        let path = self.baseline_path_for_canonical(canonical);
        delete_file_and_prune(&path, &self.root)
    }

    /// Delete a baseline using the mirrored baseline path directly. This is
    /// how orphaned baselines are removed, because their live path cannot be
    /// canonicalized any more.
    pub fn delete_baseline_path(&self, baseline_path: &Path) -> io::Result<()> {
        if !within_store(&self.root, baseline_path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to delete a path outside the baseline store",
            ));
        }
        delete_file_and_prune(baseline_path, &self.root)
    }

    /// Give the document at `target_canonical` a baseline taken from
    /// `source_baseline` (a path inside the store). Linking never replaces an
    /// existing baseline. The target is written first and the source removed
    /// afterwards (for `Move`), so a failure never loses the baseline. If only
    /// the final removal fails, the error says the transfer itself succeeded.
    pub fn link(
        &self,
        source_baseline: &Path,
        target_canonical: &Path,
        mode: LinkMode,
    ) -> io::Result<()> {
        if !within_store(&self.root, source_baseline) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to link a baseline from outside the baseline store",
            ));
        }
        let destination = self.baseline_path_for_canonical(target_canonical);
        if destination == source_baseline {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a baseline cannot be linked to its own document",
            ));
        }
        let source_meta = match fs::symlink_metadata(source_baseline) {
            Ok(meta) => meta,
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the baseline to link no longer exists",
                ));
            }
        };
        if !source_meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to link a baseline that is not a regular file inside the store",
            ));
        }
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the document already has a baseline; linking never replaces one",
            ));
        }
        self.transfer(source_baseline, &destination, mode == LinkMode::Move, false)
    }

    /// Move the baseline of `from` to `to` after the live file was renamed.
    /// Returns false when `from` had no baseline. A baseline already stored
    /// under `to` is replaced: `to` did not exist as a file, so it was an
    /// orphan.
    pub fn move_baseline(&self, from: &Path, to: &Path) -> io::Result<bool> {
        let source = self.baseline_path_for_canonical(from);
        let destination = self.baseline_path_for_canonical(to);
        if source == destination {
            return Ok(false);
        }
        let source_meta = match fs::symlink_metadata(&source) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        if !source_meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to move a baseline that is not a regular file inside the store",
            ));
        }
        self.transfer(&source, &destination, true, true)?;
        Ok(true)
    }

    /// Move every baseline stored beneath `old_dir` to its corresponding
    /// canonical path beneath `new_dir`. Returns the count of moved baselines
    /// and any per-file errors (leaving failed baselines in place as orphans).
    pub fn move_baselines_under(
        &self,
        old_dir: &Path,
        new_dir: &Path,
    ) -> (usize, Vec<(PathBuf, io::Error)>) {
        if old_dir == new_dir {
            return (0, Vec::new());
        }
        let start = self.baseline_path_for_canonical(old_dir);
        if !start.is_dir() {
            return (0, Vec::new());
        }
        let mut entries = Vec::new();
        if let Err(err) = walk(&self.root, &start, &mut entries) {
            return (0, vec![(old_dir.to_path_buf(), err)]);
        }
        let mut moved = 0;
        let mut errors = Vec::new();
        for entry in entries {
            let Ok(rel) = entry.live_path.strip_prefix(old_dir) else {
                continue;
            };
            let target = new_dir.join(rel);
            match self.move_baseline(&entry.live_path, &target) {
                Ok(true) => moved += 1,
                Ok(false) => {}
                Err(err) => errors.push((entry.live_path, err)),
            }
        }
        (moved, errors)
    }

    /// Delete every baseline stored beneath `canonical_dir`, pruning empty
    /// directories in the baseline store.
    pub fn delete_baselines_under(
        &self,
        canonical_dir: &Path,
    ) -> (usize, Vec<(PathBuf, io::Error)>) {
        let start = self.baseline_path_for_canonical(canonical_dir);
        if !start.is_dir() {
            return (0, Vec::new());
        }
        let mut entries = Vec::new();
        if let Err(err) = walk(&self.root, &start, &mut entries) {
            return (0, vec![(canonical_dir.to_path_buf(), err)]);
        }
        let mut deleted = 0;
        let mut errors = Vec::new();
        for entry in entries {
            if !entry.live_path.starts_with(canonical_dir) {
                continue;
            }
            match self.delete_baseline_path(&entry.baseline_path) {
                Ok(()) => deleted += 1,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => errors.push((entry.live_path, err)),
            }
        }
        (deleted, errors)
    }

    fn transfer(
        &self,
        source: &Path,
        destination: &Path,
        remove_source: bool,
        overwrite: bool,
    ) -> io::Result<()> {
        let text = read_utf8_limited(source, MAX_OPEN_BYTES).map_err(read_error_to_io)?;
        write_private(&self.root, destination, &text, overwrite)?;
        if remove_source {
            delete_file_and_prune(source, &self.root).map_err(|err| {
                io::Error::new(
                    err.kind(),
                    format!(
                        "the baseline was moved, but the old baseline could not be removed: {err}"
                    ),
                )
            })?;
        }
        Ok(())
    }

    /// Walk the whole store and report every baseline, including orphans and
    /// baselines on unavailable mounts.
    pub fn scan(&self) -> io::Result<Vec<BaselineEntry>> {
        let mut entries = Vec::new();
        if self.root.exists() {
            walk(&self.root, &self.root, &mut entries)?;
        }
        entries.sort_by(|a, b| a.live_path.cmp(&b.live_path));
        Ok(entries)
    }

    /// Walk baselines under `canonical_dir` (recursively, including hidden
    /// files) and report whether any present baseline exists along with sorted
    /// canonical live paths whose live content differs from their stored
    /// baseline.
    ///
    /// `open_text` returns the live in-memory text for an open canonical path,
    /// or `None` to compare against the file on disk.
    pub fn diffed_files_under(
        &self,
        canonical_dir: &Path,
        mut open_text: impl FnMut(&Path) -> Option<String>,
    ) -> FolderBaselineStatus {
        let start = self.baseline_path_for_canonical(canonical_dir);
        if !start.is_dir() {
            return FolderBaselineStatus::default();
        }
        let mut entries = Vec::new();
        let _ = walk(&self.root, &start, &mut entries);
        let mut has_baselines = false;
        let mut diffed = Vec::new();
        for entry in entries {
            if entry.state != LivePathState::Present || !entry.live_path.starts_with(canonical_dir)
            {
                continue;
            }
            has_baselines = true;
            let Ok(baseline) = read_utf8_limited(&entry.baseline_path, MAX_OPEN_BYTES) else {
                continue;
            };
            let differs = if let Some(live) = open_text(&entry.live_path) {
                live != baseline
            } else {
                match read_utf8_limited(&entry.live_path, MAX_OPEN_BYTES) {
                    Ok(live) => live != baseline,
                    Err(_) => false,
                }
            };
            if differs {
                diffed.push(entry.live_path);
            }
        }
        diffed.sort();
        FolderBaselineStatus {
            has_baselines,
            diffed,
        }
    }
}

fn walk(root: &Path, directory: &Path, entries: &mut Vec<BaselineEntry>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            walk(root, &path, entries)?;
        } else if file_type.is_file() {
            let Some(relative) = path.strip_prefix(root).ok() else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                continue;
            }
            let live_path = Path::new("/").join(relative);
            let state = live_path_state(&live_path);
            let modified = entry.metadata().ok().and_then(|meta| meta.modified().ok());
            entries.push(BaselineEntry {
                baseline_path: path,
                live_path,
                modified,
                state,
            });
        }
    }
    Ok(())
}

/// Classify a live path: present, missing (orphan) or on an unavailable
/// mount. Used by the baseline cleanup.
pub fn live_path_state(path: &Path) -> LivePathState {
    if path.exists() {
        return LivePathState::Present;
    }

    if location_unavailable(path) {
        return LivePathState::Unavailable;
    }

    LivePathState::Orphan
}

/// The expected mount point for a path on a shared-volume root. A missing
/// nested folder below this point is deleted content (an orphan), while a
/// missing mount point means the volume itself is unavailable.
fn mount_root(path: &Path) -> Option<PathBuf> {
    let components: Vec<&std::ffi::OsStr> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(value) => Some(value),
            _ => None,
        })
        .collect();

    let first = components.first().and_then(|value| value.to_str())?;
    let second = components.get(1).and_then(|value| value.to_str());
    let third = components.get(2).and_then(|value| value.to_str());
    let root_len = match (first, second, third) {
        ("mnt", Some("chromeos"), Some("removable")) => 4,
        ("mnt", Some("chromeos"), _) => 3,
        ("mnt", _, _) => 2,
        ("media", _, _) => 3,
        ("run", Some("media"), _) => 4,
        _ => return None,
    };
    if components.len() <= root_len {
        return None;
    }

    let mut root = PathBuf::from("/");
    for component in &components[..root_len] {
        root.push(component);
    }
    Some(root)
}

/// ChromeOS shared folders live under `/mnt/chromeos` (and occasionally other
/// mount roots). If the volume mount point is absent at container start,
/// report "location unavailable" rather than an orphan.
fn location_unavailable(path: &Path) -> bool {
    match mount_root(path) {
        Some(root) => !root.exists(),
        None => false,
    }
}

fn read_error_to_io(err: ReadError) -> io::Error {
    match err {
        ReadError::Io(err) => err,
        ReadError::NotUtf8 => io::Error::new(
            io::ErrorKind::InvalidData,
            "the baseline is not valid UTF-8",
        ),
        ReadError::NotRegularFile => io::Error::new(
            io::ErrorKind::InvalidData,
            "the baseline is not a regular file",
        ),
        ReadError::NulByte => io::Error::new(
            io::ErrorKind::InvalidData,
            "the baseline contains a NUL byte",
        ),
        ReadError::TooLarge { .. } => io::Error::new(
            io::ErrorKind::InvalidData,
            "the baseline is larger than the supported size limit",
        ),
    }
}

fn within_store(root: &Path, path: &Path) -> bool {
    path != root
        && path.starts_with(root)
        && !path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
}

fn delete_file_and_prune(path: &Path, root: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                prune_empty_dirs(parent, root);
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "based-store-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn maps_absolute_paths_under_the_store() {
        let store = BaselineStore::at(PathBuf::from("/data/baselines"));
        let mapped = store.baseline_path_for_canonical(Path::new("/home/you/notes/todo.md"));
        assert_eq!(
            mapped,
            PathBuf::from("/data/baselines/home/you/notes/todo.md")
        );
    }

    #[test]
    fn write_read_delete_roundtrip() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let live = dir.join("live.md");
        fs::write(&live, "live\n").unwrap();
        let canonical = live.canonicalize().unwrap();

        assert_eq!(store.read_for_canonical(&canonical).unwrap(), None);
        assert!(!store.has_for_canonical(&canonical));
        store
            .write_for_canonical(&canonical, "baseline\r\n")
            .unwrap();
        assert!(store.has_for_canonical(&canonical));
        assert_eq!(
            store.read_for_canonical(&canonical).unwrap().as_deref(),
            Some("baseline\r\n")
        );
        assert!(store.baseline_path_for_canonical(&canonical).exists());
        assert!(store.mtime_for_canonical(&canonical).is_some());

        store.delete_for_canonical(&canonical).unwrap();
        assert_eq!(store.read_for_canonical(&canonical).unwrap(), None);
        assert!(!store.baseline_path_for_canonical(&canonical).exists());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn baseline_writes_and_copies_are_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = test_dir();
        let root = dir.join("store");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        let store = BaselineStore::at(root.clone());
        let source = Path::new("/notes/original.md");
        let destination = Path::new("/new/copied.md");
        store
            .write_for_canonical(source, "private contents")
            .unwrap();
        let baseline = store.baseline_path_for_canonical(source);
        store.link(&baseline, destination, LinkMode::Copy).unwrap();
        let copy = store.baseline_path_for_canonical(destination);
        for path in [
            &baseline,
            &copy,
            &root,
            &root.join("notes"),
            &root.join("new"),
        ] {
            assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
        }
        assert_eq!(fs::read_to_string(copy).unwrap(), "private contents");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unreadable_baseline_paths_are_errors_not_missing() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        fs::create_dir_all(dir.join("store")).unwrap();
        // A regular file where the baseline's parent directory should be makes
        // lookup fail with NotADirectory; that must not look like "no baseline".
        fs::write(dir.join("store/blocked"), "not a directory").unwrap();
        let error = store
            .read_for_canonical(Path::new("/blocked/notes.md"))
            .unwrap_err();
        assert!(matches!(
            error,
            ReadError::Io(err) if err.kind() == io::ErrorKind::NotADirectory
        ));

        // A directory at the baseline path is reported as a non-regular file.
        fs::create_dir_all(dir.join("store/ok/notes.md")).unwrap();
        let error = store
            .read_for_canonical(Path::new("/ok/notes.md"))
            .unwrap_err();
        assert!(matches!(error, ReadError::NotRegularFile));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_baselines_are_refused() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let live = dir.join("live.md");
        fs::write(&live, "live\n").unwrap();
        let canonical = live.canonicalize().unwrap();
        let text = "x".repeat(MAX_OPEN_BYTES as usize + 1);

        let error = store.write_for_canonical(&canonical, &text).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(!store.has_for_canonical(&canonical));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn scan_separates_orphans_and_unavailable() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let live = dir.join("present.md");
        fs::write(&live, "live\n").unwrap();
        store
            .write_for_canonical(&live.canonicalize().unwrap(), "baseline\n")
            .unwrap();

        store
            .write_for_canonical(Path::new("/definitely/missing/orphan.md"), "orphan\n")
            .unwrap();

        // Simulate a path under a missing mount. We cannot write through the
        // real /mnt, so invoke the helper directly.
        assert!(location_unavailable(Path::new(
            "/mnt/based-test-unavailable/notes/file.md"
        )));
        assert!(!location_unavailable(Path::new(
            "/home/you/missing/file.md"
        )));

        let entries = store.scan().unwrap();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .any(|entry| entry.state == LivePathState::Present)
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.state == LivePathState::Orphan)
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn identifies_shared_volume_mount_roots() {
        assert_eq!(
            mount_root(Path::new("/mnt/chromeos/Downloads/notes/todo.md")),
            Some(PathBuf::from("/mnt/chromeos/Downloads"))
        );
        assert_eq!(
            mount_root(Path::new("/mnt/data/notes/todo.md")),
            Some(PathBuf::from("/mnt/data"))
        );
        assert_eq!(
            mount_root(Path::new("/media/you/DRIVE/notes/todo.md")),
            Some(PathBuf::from("/media/you/DRIVE"))
        );
        assert_eq!(
            mount_root(Path::new("/run/media/you/DRIVE/notes/todo.md")),
            Some(PathBuf::from("/run/media/you/DRIVE"))
        );
        assert_eq!(mount_root(Path::new("/home/you/notes/todo.md")), None);
        assert_eq!(mount_root(Path::new("/mnt/chromeos")), None);
    }

    #[test]
    fn refuses_to_delete_outside_store() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let outside = dir.join("outside.txt");
        fs::write(&outside, "keep\n").unwrap();
        assert!(store.delete_baseline_path(&outside).is_err());
        assert!(outside.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn refuses_parent_dir_paths_in_the_store() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let outside = dir.join("outside.txt");
        fs::write(&outside, "keep\n").unwrap();
        let traversal = store.root().join("../outside.txt");

        assert!(store.delete_baseline_path(&traversal).is_err());
        assert!(outside.exists());
        assert!(
            store
                .link(&traversal, &dir.join("target.md"), LinkMode::Copy)
                .is_err()
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn link_move_transfers_and_removes_the_source() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let old = Path::new("/gone/old/name.md");
        let new = dir.join("new.md");
        store.write_for_canonical(old, "baseline\r\n").unwrap();
        let source = store.baseline_path_for_canonical(old);

        store.link(&source, &new, LinkMode::Move).unwrap();

        assert_eq!(
            store.read_for_canonical(&new).unwrap().as_deref(),
            Some("baseline\r\n")
        );
        assert!(!source.exists());
        assert!(!store.root().join("gone").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn link_copy_keeps_the_source() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let original = dir.join("original.md");
        let copy = dir.join("copy.md");
        store.write_for_canonical(&original, "baseline\n").unwrap();
        let source = store.baseline_path_for_canonical(&original);

        store.link(&source, &copy, LinkMode::Copy).unwrap();

        assert_eq!(
            store.read_for_canonical(&original).unwrap().as_deref(),
            Some("baseline\n")
        );
        assert_eq!(
            store.read_for_canonical(&copy).unwrap().as_deref(),
            Some("baseline\n")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn link_never_replaces_an_existing_baseline() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let old = Path::new("/gone/old.md");
        let target = dir.join("target.md");
        store.write_for_canonical(old, "from the orphan\n").unwrap();
        store.write_for_canonical(&target, "mine\n").unwrap();
        let source = store.baseline_path_for_canonical(old);

        let err = store.link(&source, &target, LinkMode::Move).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            store.read_for_canonical(&target).unwrap().as_deref(),
            Some("mine\n")
        );
        assert!(source.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn link_refuses_sources_outside_the_store_and_self_links() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let outside = dir.join("outside.txt");
        fs::write(&outside, "keep\n").unwrap();
        let target = dir.join("target.md");
        let err = store.link(&outside, &target, LinkMode::Move).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(outside.exists());

        store.write_for_canonical(&target, "own\n").unwrap();
        let own = store.baseline_path_for_canonical(&target);
        let err = store.link(&own, &target, LinkMode::Copy).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        let missing = store.root().join("nothing/here.md");
        let other = dir.join("other.md");
        let err = store.link(&missing, &other, LinkMode::Move).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn move_baseline_follows_a_rename() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let from = dir.join("a.md");
        let to = dir.join("b.md");

        assert!(!store.move_baseline(&from, &to).unwrap());

        store.write_for_canonical(&from, "base\n").unwrap();
        assert!(store.move_baseline(&from, &to).unwrap());
        assert!(!store.has_for_canonical(&from));
        assert_eq!(
            store.read_for_canonical(&to).unwrap().as_deref(),
            Some("base\n")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mount_root_requires_a_path_inside_the_mount_and_handles_chromeos_removable() {
        assert_eq!(mount_root(Path::new("/mnt/foo.md")), None);
        assert_eq!(
            mount_root(Path::new("/mnt/drive/foo.md")),
            Some(PathBuf::from("/mnt/drive"))
        );
        assert_eq!(mount_root(Path::new("/mnt/chromeos/foo.md")), None);
        assert_eq!(
            mount_root(Path::new("/mnt/chromeos/MyFiles/foo.md")),
            Some(PathBuf::from("/mnt/chromeos/MyFiles"))
        );
        assert_eq!(mount_root(Path::new("/mnt/chromeos/removable/USB")), None);
        assert_eq!(
            mount_root(Path::new("/mnt/chromeos/removable/USB/notes.md")),
            Some(PathBuf::from("/mnt/chromeos/removable/USB"))
        );
    }

    #[test]
    fn within_store_rejects_store_root_and_link_rejects_symlinks() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        assert!(!within_store(store.root(), store.root()));
        assert!(within_store(store.root(), &store.root().join("a.md")));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = dir.join("secret.txt");
            fs::write(&outside, "secret\n").unwrap();
            let link_in_store = store.root().join("gone/link.md");
            fs::create_dir_all(link_in_store.parent().unwrap()).unwrap();
            symlink(&outside, &link_in_store).unwrap();
            let target = dir.join("target.md");
            let err = store
                .link(&link_in_store, &target, LinkMode::Copy)
                .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        }

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn diffed_files_under_finds_recursive_hidden_and_open_buffer_diffs() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let root = dir.join("project");
        let sub = root.join("sub");
        let other = dir.join("other");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&other).unwrap();

        let unchanged = root.join("same.md");
        let changed_disk = sub.join("nested.md");
        let changed_hidden = root.join(".hidden");
        let changed_open = root.join("open.md");
        let orphan = root.join("deleted.md");
        let outside = other.join("outside.md");

        for (path, initial) in [
            (&unchanged, "same\n"),
            (&changed_disk, "old\n"),
            (&changed_hidden, "secret\n"),
            (&changed_open, "base\n"),
            (&orphan, "gone\n"),
            (&outside, "out\n"),
        ] {
            fs::write(path, initial).unwrap();
            let canonical = path.canonicalize().unwrap();
            store.write_for_canonical(&canonical, initial).unwrap();
        }

        fs::write(&changed_disk, "new\n").unwrap();
        fs::write(&changed_hidden, "secret-changed\n").unwrap();
        fs::write(&outside, "out-changed\n").unwrap();
        fs::remove_file(&orphan).unwrap();

        let canonical_root = root.canonicalize().unwrap();
        let canonical_open = changed_open.canonicalize().unwrap();
        let mut expected = vec![
            changed_disk.canonicalize().unwrap(),
            changed_hidden.canonicalize().unwrap(),
            canonical_open.clone(),
        ];
        expected.sort();

        let found = store.diffed_files_under(&canonical_root, |path| {
            (path == canonical_open).then(|| "edited in buffer\n".to_string())
        });
        assert!(found.has_baselines);
        assert_eq!(found.diffed, expected);

        let empty_dir = dir.join("no-baselines");
        fs::create_dir_all(&empty_dir).unwrap();
        let empty_status = store.diffed_files_under(&empty_dir.canonicalize().unwrap(), |_| None);
        assert!(!empty_status.has_baselines);
        assert!(empty_status.diffed.is_empty());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn move_baselines_under_relocates_subtree_and_prunes_empty_dirs() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let old_dir = dir.join("old");
        let nested = old_dir.join("sub");
        let new_dir = dir.join("new");
        let sibling = dir.join("sibling");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        let file_a = old_dir.join("a.md");
        let file_b = nested.join("b.md");
        let file_s = sibling.join("s.md");
        fs::write(&file_a, "a\n").unwrap();
        fs::write(&file_b, "b\n").unwrap();
        fs::write(&file_s, "s\n").unwrap();

        let canon_old = old_dir.canonicalize().unwrap();
        let canon_a = file_a.canonicalize().unwrap();
        let canon_b = file_b.canonicalize().unwrap();
        let canon_s = file_s.canonicalize().unwrap();
        store.write_for_canonical(&canon_a, "base-a\n").unwrap();
        store.write_for_canonical(&canon_b, "base-b\n").unwrap();
        store.write_for_canonical(&canon_s, "base-s\n").unwrap();

        fs::rename(&old_dir, &new_dir).unwrap();
        let canon_new = new_dir.canonicalize().unwrap();

        let (moved, errors) = store.move_baselines_under(&canon_old, &canon_new);
        assert_eq!(moved, 2);
        assert!(errors.is_empty());
        assert!(!store.has_for_canonical(&canon_a));
        assert!(!store.has_for_canonical(&canon_b));
        assert!(!store.baseline_path_for_canonical(&canon_old).exists());
        assert_eq!(
            store
                .read_for_canonical(&canon_new.join("a.md"))
                .unwrap()
                .as_deref(),
            Some("base-a\n")
        );
        assert_eq!(
            store
                .read_for_canonical(&canon_new.join("sub/b.md"))
                .unwrap()
                .as_deref(),
            Some("base-b\n")
        );
        assert_eq!(
            store.read_for_canonical(&canon_s).unwrap().as_deref(),
            Some("base-s\n")
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn delete_baselines_under_removes_subtree_and_keeps_siblings() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let target = dir.join("target");
        let nested = target.join("sub");
        let sibling = dir.join("sibling");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        let file_a = target.join("a.md");
        let file_b = nested.join("b.md");
        let file_s = sibling.join("s.md");
        fs::write(&file_a, "a\n").unwrap();
        fs::write(&file_b, "b\n").unwrap();
        fs::write(&file_s, "s\n").unwrap();

        let canon_target = target.canonicalize().unwrap();
        let canon_a = file_a.canonicalize().unwrap();
        let canon_b = file_b.canonicalize().unwrap();
        let canon_s = file_s.canonicalize().unwrap();
        store.write_for_canonical(&canon_a, "base-a\n").unwrap();
        store.write_for_canonical(&canon_b, "base-b\n").unwrap();
        store.write_for_canonical(&canon_s, "base-s\n").unwrap();

        let (deleted, errors) = store.delete_baselines_under(&canon_target);
        assert_eq!(deleted, 2);
        assert!(errors.is_empty());
        assert!(!store.has_for_canonical(&canon_a));
        assert!(!store.has_for_canonical(&canon_b));
        assert!(!store.baseline_path_for_canonical(&canon_target).exists());
        assert!(store.has_for_canonical(&canon_s));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn write_for_canonical_if_absent_does_not_overwrite() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let doc = dir.join("doc.txt");
        fs::write(&doc, "v1\n").unwrap();
        let canon = doc.canonicalize().unwrap();

        store
            .write_for_canonical_if_absent(&canon, "first\n")
            .unwrap();
        let err = store
            .write_for_canonical_if_absent(&canon, "second\n")
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            store.read_for_canonical(&canon).unwrap().as_deref(),
            Some("first\n")
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn move_baseline_rejects_symlink_source() {
        let dir = test_dir();
        let store = BaselineStore::at(dir.join("store"));
        let secret = dir.join("secret.txt");
        fs::write(&secret, "do not copy\n").unwrap();
        let from = dir.join("from.md");
        let to = dir.join("to.md");
        let source = store.baseline_path_for_canonical(&from);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&secret, &source).unwrap();

        let err = store.move_baseline(&from, &to).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(!store.has_for_canonical(&to));
        assert!(fs::symlink_metadata(&source).is_ok());

        let _ = fs::remove_dir_all(dir);
    }
}
