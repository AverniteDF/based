//! GTK-free directory listing logic for the optional folder-scoped Explorer panel.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

/// Cap entries per directory so pathological directories cannot stall the UI.
pub const MAX_ENTRIES_PER_DIR: usize = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplorerEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryListing {
    pub entries: Vec<ExplorerEntry>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathSegment {
    pub label: String,
    pub path: PathBuf,
}

/// Short display name for a folder: its basename, or the full path for root (`/`).
pub fn folder_display_name(dir: &Path) -> String {
    dir.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string())
}

/// Ordered path segments from filesystem root down to `dir`.
pub fn path_breadcrumbs(dir: &Path) -> Vec<PathSegment> {
    let mut segments: Vec<PathSegment> = dir
        .ancestors()
        .map(|ancestor| PathSegment {
            label: folder_display_name(ancestor),
            path: ancestor.to_path_buf(),
        })
        .collect();
    segments.reverse();
    segments
}

/// List direct children of `dir` (non-recursive).
///
/// - Dot-prefixed entries are skipped unless `show_hidden` is true.
/// - Symlinks are classified by their target via `fs::metadata`; broken
///   symlinks are treated as files without failing the directory read.
/// - Results are sorted directories first, then files, case-insensitively with
///   exact-name tie-breaking.
/// - Results are capped at [`MAX_ENTRIES_PER_DIR`].
pub fn list_directory(dir: &Path, show_hidden: bool) -> Result<DirectoryListing, String> {
    list_directory_with_limit(dir, show_hidden, MAX_ENTRIES_PER_DIR)
}

fn list_directory_with_limit(
    dir: &Path,
    show_hidden: bool,
    limit: usize,
) -> Result<DirectoryListing, String> {
    let read_dir = fs::read_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let mut entries = Vec::new();
    let mut truncated = false;

    for item in read_dir {
        let Ok(entry) = item else {
            continue;
        };
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let is_dir = fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false);
        entries.push(ExplorerEntry { name, path, is_dir });
        if entries.len() > limit {
            truncated = true;
            break;
        }
    }

    entries.sort_by(compare_entries);
    if entries.len() > limit {
        entries.truncate(limit);
        truncated = true;
    }

    Ok(DirectoryListing { entries, truncated })
}

/// Validate a single-segment name for creating a new file or folder.
pub fn validate_new_entry_name(input: &str) -> Result<&str, String> {
    let name = input.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('\0') || name.contains('/') {
        return Err("That is not a valid name".to_string());
    }
    Ok(name)
}

/// Create a new empty file directly inside `dir`, refusing to overwrite an
/// existing entry.
pub fn create_file(dir: &Path, input: &str) -> Result<PathBuf, String> {
    let name = validate_new_entry_name(input)?;
    let target = dir.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(format!("{} already exists.", target.display()));
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|err| format!("{}: {err}", target.display()))?;
    Ok(fs::canonicalize(&target).unwrap_or(target))
}

/// Create a new subfolder directly inside `dir`, refusing to overwrite an
/// existing entry.
pub fn create_folder(dir: &Path, input: &str) -> Result<PathBuf, String> {
    let name = validate_new_entry_name(input)?;
    let target = dir.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(format!("{} already exists.", target.display()));
    }
    fs::create_dir(&target).map_err(|err| format!("{}: {err}", target.display()))?;
    Ok(fs::canonicalize(&target).unwrap_or(target))
}

fn compare_entries(a: &ExplorerEntry, b: &ExplorerEntry) -> Ordering {
    b.is_dir
        .cmp(&a.is_dir)
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "based-explorer-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, AtomicOrdering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sorts_directories_first_then_case_insensitive_with_exact_tie_breaker() {
        let dir = temp_dir("sort");
        fs::create_dir(dir.join("beta")).unwrap();
        fs::create_dir(dir.join("Alpha")).unwrap();
        fs::write(dir.join("zebra.txt"), "").unwrap();
        fs::write(dir.join("apple.txt"), "").unwrap();
        fs::write(dir.join("Apple.txt"), "").unwrap();

        let listing = list_directory(&dir, false).unwrap();
        assert!(!listing.truncated);
        let names: Vec<(&str, bool)> = listing
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir))
            .collect();
        assert_eq!(
            names,
            vec![
                ("Alpha", true),
                ("beta", true),
                ("Apple.txt", false),
                ("apple.txt", false),
                ("zebra.txt", false),
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hides_dotfiles_unless_show_hidden_is_true() {
        let dir = temp_dir("hidden");
        fs::create_dir(dir.join(".git")).unwrap();
        fs::write(dir.join(".env"), "").unwrap();
        fs::write(dir.join("visible.md"), "").unwrap();

        let hidden_off = list_directory(&dir, false).unwrap();
        assert_eq!(hidden_off.entries.len(), 1);
        assert_eq!(hidden_off.entries[0].name, "visible.md");

        let hidden_on = list_directory(&dir, true).unwrap();
        assert_eq!(hidden_on.entries.len(), 3);
        let names: Vec<&str> = hidden_on.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec![".git", ".env", "visible.md"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn classifies_symlinks_by_target_and_handles_broken_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("symlinks");
        let real_dir = dir.join("real_dir");
        let real_file = dir.join("real_file.txt");
        fs::create_dir(&real_dir).unwrap();
        fs::write(&real_file, "hi").unwrap();
        symlink(&real_dir, dir.join("link_dir")).unwrap();
        symlink(&real_file, dir.join("link_file")).unwrap();
        symlink(dir.join("does_not_exist"), dir.join("broken_link")).unwrap();

        let listing = list_directory(&dir, false).unwrap();
        let by_name = |name: &str| {
            listing
                .entries
                .iter()
                .find(|e| e.name == name)
                .expect("entry present")
                .is_dir
        };
        assert!(by_name("real_dir"));
        assert!(by_name("link_dir"));
        assert!(!by_name("real_file.txt"));
        assert!(!by_name("link_file"));
        assert!(!by_name("broken_link"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn caps_entries_at_limit_and_reports_truncation() {
        let dir = temp_dir("cap");
        for i in 0..10 {
            fs::write(dir.join(format!("file-{i:02}.txt")), "").unwrap();
        }
        let listing = list_directory_with_limit(&dir, false, 5).unwrap();
        assert_eq!(listing.entries.len(), 5);
        assert!(listing.truncated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_directory_returns_error() {
        let missing = PathBuf::from("/tmp/based-explorer-definitely-missing-dir");
        assert!(list_directory(&missing, false).is_err());
    }

    #[test]
    fn path_breadcrumbs_walks_from_root_to_target() {
        let crumbs = path_breadcrumbs(Path::new("/home/user/projects/based"));
        let pairs: Vec<(&str, &Path)> = crumbs
            .iter()
            .map(|s| (s.label.as_str(), s.path.as_path()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("/", Path::new("/")),
                ("home", Path::new("/home")),
                ("user", Path::new("/home/user")),
                ("projects", Path::new("/home/user/projects")),
                ("based", Path::new("/home/user/projects/based")),
            ]
        );

        let root_crumbs = path_breadcrumbs(Path::new("/"));
        assert_eq!(
            root_crumbs,
            vec![PathSegment {
                label: "/".into(),
                path: PathBuf::from("/"),
            }]
        );
    }

    #[test]
    fn create_file_and_folder_validate_names_and_refuse_overwrite() {
        let dir = temp_dir("create");
        assert!(validate_new_entry_name("").is_err());
        assert!(validate_new_entry_name("   ").is_err());
        assert!(validate_new_entry_name(".").is_err());
        assert!(validate_new_entry_name("..").is_err());
        assert!(validate_new_entry_name("a/b").is_err());
        assert!(validate_new_entry_name("a\0b").is_err());

        let created_file = create_file(&dir, " notes.md ").unwrap();
        assert!(created_file.is_file());
        assert!(create_file(&dir, "notes.md").is_err());

        let created_dir = create_folder(&dir, "sub").unwrap();
        assert!(created_dir.is_dir());
        assert!(create_folder(&dir, "sub").is_err());

        let _ = fs::remove_dir_all(dir);
    }
}
