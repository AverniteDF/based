//! Freedesktop Trash (`$XDG_DATA_HOME/Trash`) listing, restore and permanent
//! deletion, free of any toolkit types.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use super::fsutil::{data_home, move_file, rename_noreplace};

#[derive(Debug, Clone)]
pub struct TrashStore {
    root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashEntry {
    pub trash_name: OsString,
    pub trashed_path: PathBuf,
    pub info_path: PathBuf,
    pub original_path: Option<PathBuf>,
    pub deletion_date: Option<String>,
    pub is_dir: bool,
}

impl TrashEntry {
    pub fn display_name(&self) -> String {
        self.original_path
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.trash_name.to_string_lossy().into_owned())
    }
}

impl Default for TrashStore {
    fn default() -> Self {
        Self::at(data_home().join("Trash"))
    }
}

impl TrashStore {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn files_dir(&self) -> PathBuf {
        self.root.join("files")
    }

    pub fn info_dir(&self) -> PathBuf {
        self.root.join("info")
    }

    /// Ensure the `files/` directory exists so it can be opened in the Folder
    /// Sidebar even when Trash has never been populated yet.
    pub fn ensure_files_dir(&self) -> io::Result<PathBuf> {
        let dir = self.files_dir();
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn canonical_files_dir(&self) -> PathBuf {
        let dir = self.files_dir();
        fs::canonicalize(&dir).unwrap_or(dir)
    }

    /// True when `path` is the Trash `files/` directory itself or lies inside it.
    pub fn is_inside_trash(&self, path: &Path) -> bool {
        let files_dir = self.canonical_files_dir();
        let candidate = path
            .parent()
            .and_then(|parent| fs::canonicalize(parent).ok())
            .and_then(|canon_parent| path.file_name().map(|name| canon_parent.join(name)))
            .unwrap_or_else(|| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        candidate == files_dir || candidate.starts_with(&files_dir)
    }

    /// If `path` is a direct child of `Trash/files/`, return its `TrashEntry`.
    pub fn entry_for_path(&self, path: &Path) -> Option<TrashEntry> {
        let files_dir = self.canonical_files_dir();
        let parent = path.parent()?;
        let canon_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        if canon_parent != files_dir {
            return None;
        }
        let trash_name = path.file_name()?.to_os_string();
        let trashed_path = files_dir.join(&trash_name);
        let meta = fs::symlink_metadata(&trashed_path).ok()?;
        Some(self.make_entry(trash_name, trashed_path, meta.is_dir()))
    }

    /// List entries currently in Trash, sorted newest deletion first.
    pub fn list(&self) -> Vec<TrashEntry> {
        let files_dir = self.files_dir();
        let Ok(read_dir) = fs::read_dir(&files_dir) else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for item in read_dir.flatten() {
            let trashed_path = item.path();
            let is_dir = fs::symlink_metadata(&trashed_path)
                .map(|m| m.file_type().is_dir())
                .unwrap_or(false);
            entries.push(self.make_entry(item.file_name(), trashed_path, is_dir));
        }
        entries.sort_by(|a, b| {
            b.deletion_date
                .cmp(&a.deletion_date)
                .then_with(|| a.trash_name.cmp(&b.trash_name))
        });
        entries
    }

    fn make_entry(&self, trash_name: OsString, trashed_path: PathBuf, is_dir: bool) -> TrashEntry {
        let mut info_name = trash_name.clone();
        info_name.push(".trashinfo");
        let info_path = self.info_dir().join(info_name);
        let (original_path, deletion_date) = fs::read_to_string(&info_path)
            .ok()
            .map(|text| parse_trashinfo(&text))
            .unwrap_or((None, None));
        TrashEntry {
            trash_name,
            trashed_path,
            info_path,
            original_path,
            deletion_date,
            is_dir,
        }
    }

    /// Restore `entry` to its recorded original path, refusing to overwrite an
    /// existing file or folder at that location.
    pub fn restore(&self, entry: &TrashEntry) -> Result<PathBuf, String> {
        let Some(original) = entry.original_path.as_ref() else {
            return Err("No original path recorded for this item.".to_string());
        };
        if fs::symlink_metadata(original).is_ok() {
            return Err(format!("{} already exists.", original.display()));
        }
        if let Some(parent) = original.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            fs::create_dir_all(parent)
                .map_err(|err| format!("Could not recreate {}: {err}", parent.display()))?;
        }
        let meta = fs::symlink_metadata(&entry.trashed_path)
            .map_err(|err| format!("{}: {err}", entry.trashed_path.display()))?;
        if meta.file_type().is_dir() || meta.file_type().is_symlink() {
            match rename_noreplace(&entry.trashed_path, original) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
                    restore_cross_device(&entry.trashed_path, original, meta.file_type().is_dir())
                        .map_err(|copy_err| {
                            format!("Could not restore {}: {copy_err}", original.display())
                        })?;
                }
                Err(err) => {
                    return Err(format!("Could not restore {}: {err}", original.display()));
                }
            }
        } else {
            move_file(&entry.trashed_path, original)
                .map_err(|err| format!("Could not restore {}: {err}", original.display()))?;
        }
        let _ = fs::remove_file(&entry.info_path);
        Ok(fs::canonicalize(original).unwrap_or_else(|_| original.clone()))
    }

    /// Permanently delete `entry` and its `.trashinfo` metadata. Symlinks are
    /// unlinked directly without recursing into their targets.
    pub fn delete_permanently(&self, entry: &TrashEntry) -> Result<(), String> {
        match fs::symlink_metadata(&entry.trashed_path) {
            Ok(meta) => {
                let res = if meta.file_type().is_dir() {
                    fs::remove_dir_all(&entry.trashed_path)
                } else {
                    fs::remove_file(&entry.trashed_path)
                };
                res.map_err(|err| format!("Could not delete {}: {err}", entry.display_name()))?;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!("Could not delete {}: {err}", entry.display_name()));
            }
        }
        match fs::remove_file(&entry.info_path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "Deleted {}, but could not remove metadata: {err}",
                    entry.display_name()
                ));
            }
        }
        Ok(())
    }

    /// Permanently delete every entry in Trash.
    pub fn empty(&self) -> Result<usize, String> {
        let entries = self.list();
        let mut deleted = 0;
        let mut first_error = None;
        for entry in &entries {
            match self.delete_permanently(entry) {
                Ok(()) => deleted += 1,
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_error {
            Err(err)
        } else {
            Ok(deleted)
        }
    }
}

fn parse_trashinfo(text: &str) -> (Option<PathBuf>, Option<String>) {
    let mut in_section = false;
    let mut path = None;
    let mut date = None;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line == "[Trash Info]";
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some(rest) = line.strip_prefix("Path=") {
            let decoded = percent_decode_path(rest);
            // The home Trash records absolute paths only; anything else would
            // make a restore land relative to the process's working directory.
            path = decoded.is_absolute().then_some(decoded);
        } else if let Some(rest) = line.strip_prefix("DeletionDate=") {
            date = Some(rest.to_string());
        }
    }
    (path, date)
}

fn percent_decode_path(input: &str) -> PathBuf {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    PathBuf::from(OsString::from_vec(out))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashSortColumn {
    Item,
    Location,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    pub fn toggle(self) -> Self {
        match self {
            SortDirection::Ascending => SortDirection::Descending,
            SortDirection::Descending => SortDirection::Ascending,
        }
    }
}

/// Sort Trash entries in place by `column` and `direction`.
pub fn sort_entries(entries: &mut [TrashEntry], column: TrashSortColumn, direction: SortDirection) {
    entries.sort_by(|a, b| {
        let ord = match column {
            TrashSortColumn::Item => a
                .display_name()
                .to_lowercase()
                .cmp(&b.display_name().to_lowercase())
                .then_with(|| a.display_name().cmp(&b.display_name())),
            TrashSortColumn::Location => {
                let loc_a = a
                    .original_path
                    .as_deref()
                    .map(original_parent_display)
                    .unwrap_or_default();
                let loc_b = b
                    .original_path
                    .as_deref()
                    .map(original_parent_display)
                    .unwrap_or_default();
                loc_a
                    .to_lowercase()
                    .cmp(&loc_b.to_lowercase())
                    .then_with(|| loc_a.cmp(&loc_b))
            }
            TrashSortColumn::Deleted => a.deletion_date.cmp(&b.deletion_date),
        };
        let ord = match direction {
            SortDirection::Ascending => ord,
            SortDirection::Descending => ord.reverse(),
        };
        ord.then_with(|| {
            a.display_name()
                .to_lowercase()
                .cmp(&b.display_name().to_lowercase())
        })
        .then_with(|| a.trash_name.cmp(&b.trash_name))
    });
}

/// Format an optional deletion timestamp (`YYYY-MM-DDTHH:MM:SS`) for display.
pub fn format_deletion_date(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    if raw.as_bytes().get(10) == Some(&b'T')
        && let (Some(date), Some(time)) = (raw.get(..10), raw.get(11..16))
    {
        Some(format!("{date} {time}"))
    } else {
        Some(raw.to_string())
    }
}

/// Shorten an original path for display inside the Trash popover.
pub fn original_parent_display(original: &Path) -> String {
    original
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

fn restore_cross_device(source: &Path, destination: &Path, is_dir: bool) -> io::Result<()> {
    if is_dir {
        copy_tree_noreplace(source, destination)?;
        fs::remove_dir_all(source)
    } else {
        #[cfg(unix)]
        {
            let link_target = fs::read_link(source)?;
            std::os::unix::fs::symlink(&link_target, destination)?;
            if let Err(err) = fs::remove_file(source) {
                let _ = fs::remove_file(destination);
                return Err(err);
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "restoring symlinks across filesystems is not supported on this platform",
            ))
        }
    }
}

fn copy_tree_noreplace(source: &Path, destination: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(source)?;
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let link_target = fs::read_link(source)?;
            return std::os::unix::fs::symlink(&link_target, destination);
        }
        #[cfg(not(unix))]
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "copying symlinks is not supported on this platform",
            ));
        }
    }
    if meta.file_type().is_dir() {
        fs::create_dir(destination)?;
        let result = (|| -> io::Result<()> {
            for item in fs::read_dir(source)? {
                let entry = item?;
                copy_tree_noreplace(&entry.path(), &destination.join(entry.file_name()))?;
            }
            // Apply source directory permissions after populating so restrictive
            // modes do not block creating child entries.
            fs::set_permissions(destination, meta.permissions())?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(destination);
        }
        return result;
    }
    if let Err(err) = fs::copy(source, destination) {
        let _ = fs::remove_file(destination);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn deletion_date_with_multibyte_text_does_not_panic() {
        let raw = "0000000000T\u{1F642}\u{e9}";
        assert_eq!(format_deletion_date(Some(raw)).as_deref(), Some(raw));
        assert_eq!(
            format_deletion_date(Some("2024-01-02T03:04:05")).as_deref(),
            Some("2024-01-02 03:04")
        );
    }

    #[test]
    fn trashinfo_rejects_relative_original_paths() {
        let (path, date) = parse_trashinfo("[Trash Info]\nPath=rel/file.txt\nDeletionDate=x\n");
        assert_eq!(path, None);
        assert_eq!(date.as_deref(), Some("x"));
        let (path, _) = parse_trashinfo("[Trash Info]\nPath=/home/u/file.txt\n");
        assert_eq!(path, Some(PathBuf::from("/home/u/file.txt")));
    }

    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "based-trash-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn seed_trashed_file(
        store: &TrashStore,
        trash_name: &str,
        original: &Path,
        date: &str,
        content: &str,
    ) {
        fs::create_dir_all(store.files_dir()).unwrap();
        fs::create_dir_all(store.info_dir()).unwrap();
        fs::write(store.files_dir().join(trash_name), content).unwrap();
        let encoded = original.to_string_lossy().replace(' ', "%20");
        let info = format!("[Trash Info]\nPath={encoded}\nDeletionDate={date}\n");
        fs::write(
            store.info_dir().join(format!("{trash_name}.trashinfo")),
            info,
        )
        .unwrap();
    }

    #[test]
    fn lists_entries_newest_first_and_decodes_paths() {
        let dir = temp_dir("list");
        let store = TrashStore::at(dir.join("Trash"));
        let orig_old = dir.join("my notes/old file.md");
        let orig_new = dir.join("recent.md");
        seed_trashed_file(
            &store,
            "old file.md",
            &orig_old,
            "2026-11-25T10:00:00",
            "old",
        );
        seed_trashed_file(&store, "recent.md", &orig_new, "2026-11-26T08:00:00", "new");

        let entries = store.list();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].trash_name, "recent.md");
        assert_eq!(
            entries[0].original_path.as_deref(),
            Some(orig_new.as_path())
        );
        assert_eq!(entries[1].trash_name, "old file.md");
        assert_eq!(
            entries[1].original_path.as_deref(),
            Some(orig_old.as_path())
        );
        assert_eq!(
            format_deletion_date(entries[0].deletion_date.as_deref()).as_deref(),
            Some("2026-11-26 08:00")
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_moves_back_and_refuses_overwrite() {
        let dir = temp_dir("restore");
        let store = TrashStore::at(dir.join("Trash"));
        let orig = dir.join("restored_parent/note.md");
        seed_trashed_file(&store, "note.md", &orig, "2026-11-26T08:00:00", "hello");

        let entry = store.list().pop().unwrap();
        let restored = store.restore(&entry).unwrap();
        assert_eq!(restored, orig);
        assert_eq!(fs::read_to_string(&orig).unwrap(), "hello");
        assert!(!entry.trashed_path.exists());
        assert!(!entry.info_path.exists());

        // Refuses overwrite if destination already exists.
        seed_trashed_file(&store, "note.2.md", &orig, "2026-11-26T08:01:00", "other");
        let entry2 = store.list().pop().unwrap();
        assert!(store.restore(&entry2).is_err());
        assert_eq!(fs::read_to_string(&orig).unwrap(), "hello");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn trash_entries_with_the_same_lossy_name_keep_separate_paths() {
        let dir = temp_dir("raw-name");
        let store = TrashStore::at(dir.join("Trash"));
        let neighbor = store.files_dir().join("note\u{fffd}");
        let neighbor_original = dir.join("neighbor");
        seed_trashed_file(
            &store,
            "note\u{fffd}",
            &neighbor_original,
            "2026-11-26T08:00:00",
            "neighbor",
        );
        let raw = OsString::from_vec(b"note\xff".to_vec());
        let raw_path = store.files_dir().join(&raw);
        let mut raw_info_name = raw;
        raw_info_name.push(".trashinfo");
        let raw_info = store.info_dir().join(raw_info_name);
        let original = dir.join("original");
        fs::write(&raw_path, "raw").unwrap();
        fs::write(
            &raw_info,
            format!("[Trash Info]\nPath={}\n", original.display()),
        )
        .unwrap();

        let direct = store.entry_for_path(&raw_path).unwrap();
        assert_eq!(direct.trashed_path, raw_path);
        assert_eq!(direct.info_path, raw_info);
        assert!(store.list().contains(&direct));
        store.delete_permanently(&direct).unwrap();
        assert!(!raw_path.exists());
        assert!(!raw_info.exists());
        assert_eq!(fs::read_to_string(&neighbor).unwrap(), "neighbor");
        assert_eq!(
            store.entry_for_path(&neighbor).unwrap().original_path,
            Some(neighbor_original)
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn delete_permanently_unlinks_symlink_without_touching_target() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("symlink");
        let store = TrashStore::at(dir.join("Trash"));
        fs::create_dir_all(store.files_dir()).unwrap();
        fs::create_dir_all(store.info_dir()).unwrap();

        let real_dir = dir.join("keep_me");
        fs::create_dir_all(&real_dir).unwrap();
        fs::write(real_dir.join("precious.md"), "safe").unwrap();
        symlink(&real_dir, store.files_dir().join("dir_link")).unwrap();

        let entries = store.list();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].is_dir);
        store.delete_permanently(&entries[0]).unwrap();
        assert!(real_dir.join("precious.md").is_file());
        assert!(store.list().is_empty());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_removes_all_files_and_folders() {
        let dir = temp_dir("empty");
        let store = TrashStore::at(dir.join("Trash"));
        seed_trashed_file(
            &store,
            "a.md",
            &dir.join("a.md"),
            "2026-11-26T08:00:00",
            "a",
        );
        let trashed_dir = store.files_dir().join("folder");
        fs::create_dir_all(&trashed_dir).unwrap();
        fs::write(trashed_dir.join("inner.md"), "in").unwrap();

        assert_eq!(store.list().len(), 2);
        assert_eq!(store.empty().unwrap(), 2);
        assert!(store.list().is_empty());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sort_entries_orders_by_item_location_and_deleted() {
        let dir = temp_dir("sort");
        let store = TrashStore::at(dir.join("Trash"));
        seed_trashed_file(
            &store,
            "beta.md",
            &dir.join("z_dir/beta.md"),
            "2026-11-26T09:00:00",
            "b",
        );
        seed_trashed_file(
            &store,
            "Alpha.md",
            &dir.join("a_dir/Alpha.md"),
            "2026-11-25T09:00:00",
            "a",
        );
        seed_trashed_file(
            &store,
            "gamma.md",
            &dir.join("m_dir/gamma.md"),
            "2026-11-26T12:00:00",
            "g",
        );

        let mut entries = store.list();
        sort_entries(
            &mut entries,
            TrashSortColumn::Item,
            SortDirection::Ascending,
        );
        let names: Vec<String> = entries.iter().map(TrashEntry::display_name).collect();
        assert_eq!(names, vec!["Alpha.md", "beta.md", "gamma.md"]);

        sort_entries(
            &mut entries,
            TrashSortColumn::Item,
            SortDirection::Descending,
        );
        let names: Vec<String> = entries.iter().map(TrashEntry::display_name).collect();
        assert_eq!(names, vec!["gamma.md", "beta.md", "Alpha.md"]);

        sort_entries(
            &mut entries,
            TrashSortColumn::Location,
            SortDirection::Ascending,
        );
        let names: Vec<String> = entries.iter().map(TrashEntry::display_name).collect();
        assert_eq!(names, vec!["Alpha.md", "gamma.md", "beta.md"]);

        sort_entries(
            &mut entries,
            TrashSortColumn::Deleted,
            SortDirection::Descending,
        );
        let names: Vec<String> = entries.iter().map(TrashEntry::display_name).collect();
        assert_eq!(names, vec!["gamma.md", "beta.md", "Alpha.md"]);

        // Top-level trashed items resolve via entry_for_path; nested items are
        // still detected as inside Trash without returning a top-level entry.
        let top_file = store.files_dir().join("beta.md");
        assert!(store.is_inside_trash(&store.files_dir()));
        assert!(store.is_inside_trash(&top_file));
        let resolved = store.entry_for_path(&top_file).unwrap();
        assert_eq!(resolved.display_name(), "beta.md");

        let trashed_dir = store.files_dir().join("folder");
        fs::create_dir_all(&trashed_dir).unwrap();
        let nested = trashed_dir.join("inner.md");
        fs::write(&nested, "in").unwrap();
        assert!(store.is_inside_trash(&nested));
        assert!(store.entry_for_path(&nested).is_none());
        assert!(!store.is_inside_trash(&dir.join("outside.md")));

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn restore_cross_device_copies_dirs_and_symlinks_then_removes_source() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("cross-dev-restore");
        let src_dir = dir.join("src_dir");
        let sub_dir = src_dir.join("sub");
        fs::create_dir_all(&sub_dir).unwrap();
        fs::write(sub_dir.join("file.txt"), "hello").unwrap();
        std::os::unix::fs::symlink("../outside.txt", sub_dir.join("link")).unwrap();
        fs::set_permissions(&sub_dir, fs::Permissions::from_mode(0o750)).unwrap();

        let dst_dir = dir.join("dst_dir");
        restore_cross_device(&src_dir, &dst_dir, true).unwrap();
        assert!(!src_dir.exists());
        assert_eq!(
            fs::read_to_string(dst_dir.join("sub/file.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            fs::read_link(dst_dir.join("sub/link")).unwrap(),
            PathBuf::from("../outside.txt")
        );
        assert_eq!(
            fs::metadata(dst_dir.join("sub"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o750
        );

        let src_link = dir.join("src_link");
        let dst_link = dir.join("dst_link");
        std::os::unix::fs::symlink("target.txt", &src_link).unwrap();
        restore_cross_device(&src_link, &dst_link, false).unwrap();
        assert!(fs::symlink_metadata(&src_link).is_err());
        assert_eq!(
            fs::read_link(&dst_link).unwrap(),
            PathBuf::from("target.txt")
        );

        let _ = fs::remove_dir_all(dir);
    }
}
