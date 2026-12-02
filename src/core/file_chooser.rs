//! GTK-free logic for the custom file and folder chooser dialog.
//!
//! Covers directory listing with metadata, sorting, live filtering, Places
//! discovery (including ChromeOS shared folders under `/mnt/chromeos`),
//! back/forward navigation history, location/filename validation, and
//! persistent chooser preferences under `$XDG_DATA_HOME/based/file-chooser`.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::explorer::MAX_ENTRIES_PER_DIR;
use super::fsutil;
use super::trash::SortDirection;

const MAX_NAV_HISTORY: usize = 128;
const MAX_RECENT_PLACES: usize = 6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChooserSortColumn {
    #[default]
    Name,
    Size,
    Modified,
}

impl ChooserSortColumn {
    fn as_setting(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Size => "size",
            Self::Modified => "modified",
        }
    }

    fn from_setting(value: &str) -> Option<Self> {
        match value {
            "name" => Some(Self::Name),
            "size" => Some(Self::Size),
            "modified" => Some(Self::Modified),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChooserPrefs {
    pub show_hidden: bool,
    pub sort_column: ChooserSortColumn,
    pub sort_direction: SortDirection,
}

impl Default for ChooserPrefs {
    fn default() -> Self {
        Self {
            show_hidden: false,
            sort_column: ChooserSortColumn::Name,
            sort_direction: SortDirection::Ascending,
        }
    }
}

impl ChooserPrefs {
    pub fn default_path() -> PathBuf {
        fsutil::data_home().join("based").join("file-chooser")
    }

    pub fn load(path: &Path) -> Self {
        let mut prefs = Self::default();
        let Ok(text) = fsutil::read_utf8_limited(path, 4096) else {
            return prefs;
        };
        for line in text.lines() {
            match line.split_once('=') {
                Some(("show-hidden", value)) => {
                    if let Ok(parsed) = value.parse::<bool>() {
                        prefs.show_hidden = parsed;
                    }
                }
                Some(("sort-column", value)) => {
                    if let Some(col) = ChooserSortColumn::from_setting(value) {
                        prefs.sort_column = col;
                    }
                }
                Some(("sort-direction", value)) => match value {
                    "asc" => prefs.sort_direction = SortDirection::Ascending,
                    "desc" => prefs.sort_direction = SortDirection::Descending,
                    _ => {}
                },
                _ => {}
            }
        }
        prefs
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let dir_str = match self.sort_direction {
            SortDirection::Ascending => "asc",
            SortDirection::Descending => "desc",
        };
        let rendered = format!(
            "show-hidden={}\nsort-column={}\nsort-direction={}\n",
            self.show_hidden,
            self.sort_column.as_setting(),
            dir_str,
        );
        fsutil::atomic_write_if_changed(path, &rendered, true)?;
        Ok(())
    }

    /// Toggle sorting by `column`: clicking the active column flips direction;
    /// clicking a different column switches to it with a natural default
    /// direction (ascending for Name, descending for Size and Modified).
    pub fn toggle_sort(&mut self, column: ChooserSortColumn) {
        if self.sort_column == column {
            self.sort_direction = self.sort_direction.toggle();
        } else {
            self.sort_column = column;
            self.sort_direction = match column {
                ChooserSortColumn::Name => SortDirection::Ascending,
                ChooserSortColumn::Size | ChooserSortColumn::Modified => SortDirection::Descending,
            };
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChooserEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_hidden: bool,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChooserListing {
    pub entries: Vec<ChooserEntry>,
    pub truncated: bool,
}

/// Read immediate children of `dir` with file metadata, bounded by
/// [`MAX_ENTRIES_PER_DIR`]. Symlinks to directories are treated as directories.
pub fn list_directory(dir: &Path, show_hidden: bool) -> io::Result<ChooserListing> {
    let mut entries = Vec::new();
    let mut truncated = false;

    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_hidden = name.starts_with('.');
        if !show_hidden && is_hidden {
            continue;
        }
        if entries.len() >= MAX_ENTRIES_PER_DIR {
            truncated = true;
            break;
        }

        let path = entry.path();
        let sym_meta = fs::symlink_metadata(&path).ok();
        let is_symlink = sym_meta
            .as_ref()
            .is_some_and(|m| m.file_type().is_symlink());
        let target_meta = if is_symlink {
            fs::metadata(&path).ok().or(sym_meta)
        } else {
            sym_meta
        };
        let is_dir = target_meta.as_ref().is_some_and(|m| m.is_dir());
        let size = if is_dir {
            None
        } else {
            target_meta.as_ref().map(|m| m.len())
        };
        let modified = target_meta.as_ref().and_then(|m| m.modified().ok());

        entries.push(ChooserEntry {
            name,
            path,
            is_dir,
            is_symlink,
            is_hidden,
            size,
            modified,
        });
    }

    Ok(ChooserListing { entries, truncated })
}

fn cmp_names(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// Sort chooser entries in place. Directories always precede files.
pub fn sort_entries(
    entries: &mut [ChooserEntry],
    column: ChooserSortColumn,
    direction: SortDirection,
) {
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let ord = match column {
                ChooserSortColumn::Name => cmp_names(&a.name, &b.name),
                ChooserSortColumn::Size => {
                    if a.is_dir && b.is_dir {
                        return cmp_names(&a.name, &b.name);
                    }
                    match (a.size, b.size) {
                        (Some(sa), Some(sb)) => sa.cmp(&sb),
                        (Some(_), None) => Ordering::Less,
                        (None, Some(_)) => Ordering::Greater,
                        (None, None) => Ordering::Equal,
                    }
                }
                ChooserSortColumn::Modified => match (a.modified, b.modified) {
                    (Some(ma), Some(mb)) => ma.cmp(&mb),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => Ordering::Equal,
                },
            };
            let directed = match direction {
                SortDirection::Ascending => ord,
                SortDirection::Descending => ord.reverse(),
            };
            directed.then_with(|| cmp_names(&a.name, &b.name))
        })
    });
}

/// Filter entries by a case-insensitive substring match on their file name.
pub fn filter_entries(entries: &[ChooserEntry], query: &str) -> Vec<ChooserEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return entries.to_vec();
    }
    let needle = trimmed.to_lowercase();
    entries
        .iter()
        .filter(|e| e.name.to_lowercase().contains(&needle))
        .cloned()
        .collect()
}

/// Format a byte count into a concise human-readable string (e.g. `1.4 KiB`).
pub fn format_file_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MIB {
        format!("{:.1} KiB", b / KIB)
    } else if b < GIB {
        format!("{:.1} MiB", b / MIB)
    } else {
        format!("{:.1} GiB", b / GIB)
    }
}

/// Bounded back/forward directory navigation history.
#[derive(Clone, Debug, Default)]
pub struct NavHistory {
    entries: Vec<PathBuf>,
    index: Option<usize>,
}

impl NavHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Option<&Path> {
        self.index
            .and_then(|idx| self.entries.get(idx))
            .map(PathBuf::as_path)
    }

    pub fn visit(&mut self, dir: PathBuf) {
        if self.current() == Some(dir.as_path()) {
            return;
        }
        if let Some(idx) = self.index {
            self.entries.truncate(idx + 1);
        }
        self.entries.push(dir);
        if self.entries.len() > MAX_NAV_HISTORY {
            let overflow = self.entries.len() - MAX_NAV_HISTORY;
            self.entries.drain(0..overflow);
        }
        self.index = Some(self.entries.len() - 1);
    }

    pub fn can_go_back(&self) -> bool {
        self.index.is_some_and(|idx| idx > 0)
    }

    pub fn can_go_forward(&self) -> bool {
        self.index.is_some_and(|idx| idx + 1 < self.entries.len())
    }

    pub fn go_back(&mut self) -> Option<&Path> {
        let idx = self.index?;
        if idx == 0 {
            return None;
        }
        self.index = Some(idx - 1);
        self.current()
    }

    pub fn go_forward(&mut self) -> Option<&Path> {
        let idx = self.index?;
        if idx + 1 >= self.entries.len() {
            return None;
        }
        self.index = Some(idx + 1);
        self.current()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceGroup {
    Context,
    Standard,
    ChromeOs,
    Recent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceItem {
    pub group: PlaceGroup,
    pub label: String,
    pub path: PathBuf,
    pub icon: &'static str,
}

/// Build the sidebar Places list: optional context shortcuts, standard user
/// folders, ChromeOS shared mounts under `/mnt/chromeos` (when present), and
/// recent folders. Duplicate paths are omitted in priority order.
pub fn discover_places(
    home: &Path,
    chromeos_root: &Path,
    context_folders: &[(String, PathBuf)],
    recent_folders: &[PathBuf],
) -> Vec<PlaceItem> {
    let mut items = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    let mut push_if_new =
        |group: PlaceGroup, label: String, path: PathBuf, icon: &'static str| -> bool {
            if !path.is_dir() {
                return false;
            }
            let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(key) {
                items.push(PlaceItem {
                    group,
                    label,
                    path,
                    icon,
                });
                true
            } else {
                false
            }
        };

    for (label, path) in context_folders {
        push_if_new(
            PlaceGroup::Context,
            label.clone(),
            path.clone(),
            "folder-symbolic",
        );
    }

    push_if_new(
        PlaceGroup::Standard,
        "Home".to_string(),
        home.to_path_buf(),
        "user-home-symbolic",
    );
    for (name, icon) in [
        ("Desktop", "user-desktop-symbolic"),
        ("Documents", "folder-documents-symbolic"),
        ("Downloads", "folder-download-symbolic"),
    ] {
        push_if_new(
            PlaceGroup::Standard,
            name.to_string(),
            home.join(name),
            icon,
        );
    }
    push_if_new(
        PlaceGroup::Standard,
        "Filesystem".to_string(),
        PathBuf::from("/"),
        "drive-harddisk-symbolic",
    );

    if chromeos_root.is_dir() {
        let mut mounts: Vec<(String, PathBuf, &'static str)> = Vec::new();
        if let Ok(rd) = fs::read_dir(chromeos_root) {
            for entry in rd.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let raw = entry.file_name().to_string_lossy().into_owned();
                if raw.starts_with('.') {
                    continue;
                }
                let (label, icon) = match raw.as_str() {
                    "MyFiles" => ("My Files".to_string(), "folder-symbolic"),
                    "GoogleDrive" => ("Google Drive".to_string(), "folder-remote-symbolic"),
                    "removable" => ("Removable".to_string(), "drive-removable-media-symbolic"),
                    "LinuxFiles" => ("Linux Files".to_string(), "folder-symbolic"),
                    _ => (raw, "folder-remote-symbolic"),
                };
                mounts.push((label, path, icon));
            }
        }
        mounts.sort_by(|a, b| cmp_names(&a.0, &b.0));
        for (label, path, icon) in mounts {
            push_if_new(PlaceGroup::ChromeOs, label, path, icon);
        }
    }

    let mut recent_added = 0;
    for path in recent_folders {
        if recent_added >= MAX_RECENT_PLACES {
            break;
        }
        let label = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        if push_if_new(
            PlaceGroup::Recent,
            label,
            path.clone(),
            "document-open-recent-symbolic",
        ) {
            recent_added += 1;
        }
    }

    items
}

/// Resolution result for a user-typed location in the chooser's path entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationTarget {
    Directory(PathBuf),
    File(PathBuf),
    NewPath { parent: PathBuf, name: String },
    Invalid,
}

/// Expand `~` / `~/...` or resolve relative to `current_dir`, then classify
/// the resulting path.
pub fn resolve_location_input(input: &str, current_dir: &Path, home: &Path) -> LocationTarget {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return LocationTarget::Invalid;
    }

    let expanded = if trimmed == "~" {
        home.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home.join(rest)
    } else {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() {
            p
        } else {
            current_dir.join(p)
        }
    };

    if expanded.is_dir() {
        let resolved = fs::canonicalize(&expanded).unwrap_or(expanded);
        return LocationTarget::Directory(resolved);
    }
    if expanded.exists() {
        return LocationTarget::File(expanded);
    }

    let Some(parent) = expanded.parent() else {
        return LocationTarget::Invalid;
    };
    let Some(name) = expanded
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
    else {
        return LocationTarget::Invalid;
    };
    if parent.is_dir() && validate_entry_name(&name).is_ok() {
        let resolved_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        return LocationTarget::NewPath {
            parent: resolved_parent,
            name,
        };
    }

    LocationTarget::Invalid
}

/// Validate a single file or folder name (no path separators, NULs, `.` or `..`).
pub fn validate_entry_name(name: &str) -> Result<String, &'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Enter a name.");
    }
    if trimmed == "." || trimmed == ".." {
        return Err("That name is reserved.");
    }
    if trimmed.contains('/') || trimmed.contains('\0') {
        return Err("Name cannot contain ‘/’.");
    }
    Ok(trimmed.to_string())
}

/// Character length of the filename stem before the final extension, for
/// pre-selecting the editable part of a filename in Save As mode.
/// Leading dotfiles like `.gitignore` or extensionless names like `Makefile`
/// select the entire name.
pub fn filename_stem_char_len(name: &str) -> usize {
    if let Some(dot) = name.rfind('.')
        && dot > 0
        && dot + 1 < name.len()
    {
        return name[..dot].chars().count();
    }
    name.chars().count()
}

/// Pick the best existing starting directory for the chooser.
pub fn initial_directory(
    initial_folder: Option<&Path>,
    initial_file: Option<&Path>,
    home: &Path,
) -> PathBuf {
    let candidate = initial_folder
        .map(Path::to_path_buf)
        .or_else(|| initial_file.and_then(|f| f.parent().map(Path::to_path_buf)));

    if let Some(mut dir) = candidate {
        loop {
            if dir.is_dir() {
                return fs::canonicalize(&dir).unwrap_or(dir);
            }
            if !dir.pop() {
                break;
            }
        }
    }

    if home.is_dir() {
        fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf())
    } else {
        PathBuf::from("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "based-chooser-test-{prefix}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn prefs_roundtrip_and_toggle_sort() {
        let dir = unique_temp_dir("prefs");
        let path = dir.join("file-chooser");

        let mut prefs = ChooserPrefs::load(&path);
        assert_eq!(prefs, ChooserPrefs::default());

        prefs.show_hidden = true;
        prefs.toggle_sort(ChooserSortColumn::Modified);
        assert_eq!(prefs.sort_column, ChooserSortColumn::Modified);
        assert_eq!(prefs.sort_direction, SortDirection::Descending);

        prefs.toggle_sort(ChooserSortColumn::Modified);
        assert_eq!(prefs.sort_direction, SortDirection::Ascending);

        prefs.save(&path).unwrap();
        let reloaded = ChooserPrefs::load(&path);
        assert_eq!(reloaded, prefs);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_directory_hides_dotfiles_and_sorts_dirs_first() {
        let dir = unique_temp_dir("list");
        fs::create_dir(dir.join("beta")).unwrap();
        fs::create_dir(dir.join(".hidden_dir")).unwrap();
        fs::write(dir.join("alpha.txt"), "hello").unwrap();
        fs::write(dir.join("Zeta.txt"), "longer content").unwrap();
        fs::write(dir.join(".secret"), "shh").unwrap();

        let hidden_off = list_directory(&dir, false).unwrap();
        assert!(!hidden_off.truncated);
        let mut entries = hidden_off.entries;
        sort_entries(
            &mut entries,
            ChooserSortColumn::Name,
            SortDirection::Ascending,
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["beta", "alpha.txt", "Zeta.txt"]);

        let hidden_on = list_directory(&dir, true).unwrap();
        assert_eq!(hidden_on.entries.len(), 5);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sort_by_size_keeps_dirs_first() {
        let mut entries = vec![
            ChooserEntry {
                name: "small.txt".into(),
                path: PathBuf::from("/small.txt"),
                is_dir: false,
                is_symlink: false,
                is_hidden: false,
                size: Some(10),
                modified: None,
            },
            ChooserEntry {
                name: "big.txt".into(),
                path: PathBuf::from("/big.txt"),
                is_dir: false,
                is_symlink: false,
                is_hidden: false,
                size: Some(1000),
                modified: None,
            },
            ChooserEntry {
                name: "folder".into(),
                path: PathBuf::from("/folder"),
                is_dir: true,
                is_symlink: false,
                is_hidden: false,
                size: None,
                modified: None,
            },
        ];

        sort_entries(
            &mut entries,
            ChooserSortColumn::Size,
            SortDirection::Descending,
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["folder", "big.txt", "small.txt"]);
    }

    #[test]
    fn sort_by_modified_orders_newest_first_when_descending() {
        let t1 = UNIX_EPOCH + Duration::from_secs(100);
        let t2 = UNIX_EPOCH + Duration::from_secs(200);
        let mut entries = vec![
            ChooserEntry {
                name: "old.txt".into(),
                path: PathBuf::from("/old.txt"),
                is_dir: false,
                is_symlink: false,
                is_hidden: false,
                size: Some(1),
                modified: Some(t1),
            },
            ChooserEntry {
                name: "new.txt".into(),
                path: PathBuf::from("/new.txt"),
                is_dir: false,
                is_symlink: false,
                is_hidden: false,
                size: Some(1),
                modified: Some(t2),
            },
        ];

        sort_entries(
            &mut entries,
            ChooserSortColumn::Modified,
            SortDirection::Descending,
        );
        assert_eq!(entries[0].name, "new.txt");
    }

    #[test]
    fn filter_entries_matches_case_insensitively() {
        let entries = vec![
            ChooserEntry {
                name: "README.md".into(),
                path: PathBuf::from("/README.md"),
                is_dir: false,
                is_symlink: false,
                is_hidden: false,
                size: Some(10),
                modified: None,
            },
            ChooserEntry {
                name: "Cargo.toml".into(),
                path: PathBuf::from("/Cargo.toml"),
                is_dir: false,
                is_symlink: false,
                is_hidden: false,
                size: Some(20),
                modified: None,
            },
        ];

        let filtered = filter_entries(&entries, "read");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "README.md");
    }

    #[test]
    fn nav_history_back_forward_and_branching() {
        let mut nav = NavHistory::new();
        assert!(!nav.can_go_back());
        assert!(!nav.can_go_forward());

        nav.visit(PathBuf::from("/a"));
        nav.visit(PathBuf::from("/b"));
        nav.visit(PathBuf::from("/c"));
        assert!(nav.can_go_back());
        assert!(!nav.can_go_forward());

        assert_eq!(nav.go_back(), Some(Path::new("/b")));
        assert!(nav.can_go_forward());
        assert_eq!(nav.go_back(), Some(Path::new("/a")));
        assert!(!nav.can_go_back());

        assert_eq!(nav.go_forward(), Some(Path::new("/b")));
        nav.visit(PathBuf::from("/d"));
        assert!(!nav.can_go_forward());
        assert_eq!(nav.current(), Some(Path::new("/d")));
    }

    #[test]
    fn discover_places_includes_chromeos_and_deduplicates() {
        let root = unique_temp_dir("places");
        let home = root.join("home");
        let docs = home.join("Documents");
        let chromeos = root.join("chromeos");
        let my_files = chromeos.join("MyFiles");
        let recent_extra = root.join("notes");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&my_files).unwrap();
        fs::create_dir_all(&recent_extra).unwrap();

        let places = discover_places(
            &home,
            &chromeos,
            &[("Current Folder".to_string(), docs.clone())],
            &[docs.clone(), recent_extra.clone()],
        );

        let labels: Vec<&str> = places.iter().map(|p| p.label.as_str()).collect();
        assert!(labels.contains(&"Current Folder"));
        assert!(labels.contains(&"Home"));
        assert!(labels.contains(&"My Files"));
        assert!(labels.contains(&"notes"));
        // `docs` was already added as Context, so not duplicated as Documents or Recent.
        assert!(!labels.contains(&"Documents"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_location_input_handles_dir_file_new_and_invalid() {
        let dir = unique_temp_dir("resolve");
        let sub = dir.join("sub");
        let file = dir.join("note.md");
        fs::create_dir(&sub).unwrap();
        fs::write(&file, "hi").unwrap();

        assert!(matches!(
            resolve_location_input("sub", &dir, &dir),
            LocationTarget::Directory(_)
        ));
        assert!(matches!(
            resolve_location_input("note.md", &dir, &dir),
            LocationTarget::File(_)
        ));
        assert!(matches!(
            resolve_location_input("new.md", &dir, &dir),
            LocationTarget::NewPath { ref name, .. } if name == "new.md"
        ));
        assert_eq!(
            resolve_location_input("missing/new.md", &dir, &dir),
            LocationTarget::Invalid
        );
        assert_eq!(
            resolve_location_input("", &dir, &dir),
            LocationTarget::Invalid
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn filename_stem_char_len_cases() {
        assert_eq!(filename_stem_char_len("notes.md"), 5);
        assert_eq!(filename_stem_char_len("archive.tar.gz"), 11);
        assert_eq!(filename_stem_char_len(".gitignore"), 10);
        assert_eq!(filename_stem_char_len("Makefile"), 8);
        assert_eq!(filename_stem_char_len("trailing."), 9);
    }

    #[test]
    fn format_file_size_units() {
        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(999), "999 B");
        assert_eq!(format_file_size(1536), "1.5 KiB");
        assert_eq!(format_file_size(2 * 1024 * 1024), "2.0 MiB");
    }
}
