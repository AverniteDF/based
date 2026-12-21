//! GTK-free directory listing logic for the optional folder-scoped Explorer panel.

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use crate::core::trash::SortDirection;

/// Cap entries per directory so pathological directories cannot stall the UI.
pub const MAX_ENTRIES_PER_DIR: usize = 5_000;

/// Cap total entries collected during a recursive folder index so huge trees
/// (such as `$HOME`) cannot stall the UI.
pub const MAX_RECURSIVE_ENTRIES: usize = 10_000;

/// Heavy build/VCS directories skipped during recursive folder indexing unless
/// explicitly opened as the root folder.
pub(crate) const IGNORED_RECURSIVE_DIRS: &[&str] = &[
    ".git",
    ".svn",
    ".hg",
    "node_modules",
    "target",
    "dist",
    "build",
    "venv",
    ".venv",
    "__pycache__",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileIndexEntry {
    pub name: String,
    /// Relative directory under the indexed root (`""` for direct children).
    pub relative_dir: String,
    pub path: PathBuf,
    pub is_dir: bool,
    /// File size in bytes (`None` for directories or unreadable metadata).
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecursiveListing {
    pub entries: Vec<FileIndexEntry>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSearchSortColumn {
    Name,
    Location,
    Size,
    Modified,
}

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

/// Resolve a user-typed folder path relative to `base_dir`, expanding a
/// leading `~` or `~/` to `home`. Returns `None` for blank input or when the
/// resolved path is not an existing directory.
pub fn resolve_folder_input(input: &str, base_dir: &Path, home: &Path) -> Option<PathBuf> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let expanded = if trimmed == "~" {
        home.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home.join(rest)
    } else {
        let path = PathBuf::from(trimmed);
        if path.is_absolute() {
            path
        } else {
            base_dir.join(path)
        }
    };
    let canonical = fs::canonicalize(&expanded).ok()?;
    canonical.is_dir().then_some(canonical)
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

/// Choose a non-colliding destination path inside `dest_dir` for `name`.
/// If `dest_dir/name` does not exist, returns it directly; otherwise appends
/// ` (copy)`, ` (copy 2)`, etc. before any file extension (for non-directories).
pub fn unique_copy_target(dest_dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let direct = dest_dir.join(name);
    if fs::symlink_metadata(&direct).is_err() {
        return direct;
    }
    let (stem, ext) = if is_dir {
        (name, None)
    } else {
        split_stem_and_ext(name)
    };
    for index in 1..10_000usize {
        let suffix = if index == 1 {
            " (copy)".to_string()
        } else {
            format!(" (copy {index})")
        };
        let candidate_name = match ext {
            Some(ext) => format!("{stem}{suffix}.{ext}"),
            None => format!("{stem}{suffix}"),
        };
        let candidate = dest_dir.join(candidate_name);
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    direct
}

fn split_stem_and_ext(name: &str) -> (&str, Option<&str>) {
    // Keep dotfiles like `.gitignore` whole unless they have a later extension
    // like `.env.local`.
    let search_from = usize::from(name.starts_with('.'));
    if let Some(rel_dot) = name[search_from..].rfind('.') {
        let dot = search_from + rel_dot;
        if dot > search_from && dot + 1 < name.len() {
            return (&name[..dot], Some(&name[dot + 1..]));
        }
    }
    (name, None)
}

/// Copy a file, symlink, or directory into `dest_dir` without overwriting any
/// existing entry. Directories cannot be copied into themselves or a
/// descendant. Symlinks are recreated as links rather than dereferenced.
pub fn copy_entry(source: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let meta =
        fs::symlink_metadata(source).map_err(|err| format!("{}: {err}", source.display()))?;
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| "That is not a valid file name".to_string())?;
    let is_symlink = meta.file_type().is_symlink();
    let is_dir = !is_symlink && meta.file_type().is_dir();

    let canon_dest =
        fs::canonicalize(dest_dir).map_err(|err| format!("{}: {err}", dest_dir.display()))?;
    if !canon_dest.is_dir() {
        return Err(format!("{} is not a folder.", dest_dir.display()));
    }
    if is_dir {
        let canon_src =
            fs::canonicalize(source).map_err(|err| format!("{}: {err}", source.display()))?;
        if canon_dest == canon_src || canon_dest.starts_with(&canon_src) {
            return Err("A folder cannot be copied into itself.".to_string());
        }
    }

    let target = unique_copy_target(&canon_dest, &name, is_dir);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(format!("{} already exists.", target.display()));
    }

    copy_recursive(source, &target, if is_dir { Some(source) } else { None })?;
    Ok(target)
}

fn copy_recursive(source: &Path, target: &Path, copy_root: Option<&Path>) -> Result<(), String> {
    let meta =
        fs::symlink_metadata(source).map_err(|err| format!("{}: {err}", source.display()))?;
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let link_target =
                fs::read_link(source).map_err(|err| format!("{}: {err}", source.display()))?;
            let final_target = adjust_relative_symlink(source, target, &link_target, copy_root);
            std::os::unix::fs::symlink(&final_target, target)
                .map_err(|err| format!("{}: {err}", target.display()))?;
            return Ok(());
        }
        #[cfg(not(unix))]
        {
            return Err("Copying symlinks is not supported on this platform.".to_string());
        }
    }
    if meta.file_type().is_dir() {
        fs::create_dir(target).map_err(|err| format!("{}: {err}", target.display()))?;
        let result = (|| -> Result<(), String> {
            let read_dir =
                fs::read_dir(source).map_err(|err| format!("{}: {err}", source.display()))?;
            for item in read_dir {
                let entry = item.map_err(|err| format!("{}: {err}", source.display()))?;
                copy_recursive(&entry.path(), &target.join(entry.file_name()), copy_root)?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(target);
        }
        return result;
    }
    if let Err(err) = fs::copy(source, target) {
        let _ = fs::remove_file(target);
        return Err(format!("{}: {err}", target.display()));
    }
    Ok(())
}

#[cfg(unix)]
fn adjust_relative_symlink(
    source: &Path,
    target: &Path,
    link_target: &Path,
    copy_root: Option<&Path>,
) -> PathBuf {
    if link_target.is_absolute() {
        return link_target.to_path_buf();
    }
    let (Some(src_parent), Some(dst_parent)) = (source.parent(), target.parent()) else {
        return link_target.to_path_buf();
    };
    if src_parent == dst_parent {
        return link_target.to_path_buf();
    }
    let resolved = normalize_lexical(&src_parent.join(link_target));
    // When copying a directory tree, keep internal relative symlinks pointing
    // inside the copied tree verbatim (like `cp -a`).
    if let Some(root) = copy_root {
        let norm_root = normalize_lexical(root);
        if resolved.starts_with(&norm_root) {
            return link_target.to_path_buf();
        }
    }
    let norm_dst = normalize_lexical(dst_parent);
    relative_path_between(&norm_dst, &resolved).unwrap_or(resolved)
}

#[cfg(unix)]
fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::RootDir)) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(unix)]
fn relative_path_between(from_dir: &Path, to: &Path) -> Option<PathBuf> {
    use std::path::Component;
    if from_dir.is_absolute() != to.is_absolute() {
        return None;
    }
    let from_comps: Vec<Component<'_>> = from_dir.components().collect();
    let to_comps: Vec<Component<'_>> = to.components().collect();
    let mut common = 0;
    while common < from_comps.len()
        && common < to_comps.len()
        && from_comps[common] == to_comps[common]
    {
        common += 1;
    }
    let mut rel = PathBuf::new();
    for _ in common..from_comps.len() {
        rel.push("..");
    }
    for comp in &to_comps[common..] {
        rel.push(comp.as_os_str());
    }
    if rel.as_os_str().is_empty() {
        rel.push(".");
    }
    Some(rel)
}

/// Filter out duplicate entries and any entry that is a strict descendant of a
/// selected directory, preserving the original order of the remaining items.
pub fn prune_nested_entries(entries: &[ExplorerEntry]) -> Vec<ExplorerEntry> {
    let mut seen = std::collections::HashSet::new();
    let dirs: Vec<&Path> = entries
        .iter()
        .filter(|e| e.is_dir)
        .map(|e| e.path.as_path())
        .collect();
    let mut result = Vec::with_capacity(entries.len());
    for entry in entries {
        if !seen.insert(entry.path.as_path()) {
            continue;
        }
        let nested = dirs
            .iter()
            .any(|dir| *dir != entry.path.as_path() && entry.path.starts_with(dir));
        if !nested {
            result.push(entry.clone());
        }
    }
    result
}

fn compare_entries(a: &ExplorerEntry, b: &ExplorerEntry) -> Ordering {
    b.is_dir
        .cmp(&a.is_dir)
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

/// Index files and folders under `root` either shallowly (`recursive == false`)
/// or recursively in breadth-first order (`recursive == true`).
///
/// - Dot-prefixed entries are skipped unless `show_hidden` is true.
/// - When `recursive` is true, common VCS/build directories
///   (`IGNORED_RECURSIVE_DIRS`) are skipped below `root` (opening one directly
///   as `root` still indexes it), and directory symlinks are never recursed
///   into.
/// - When `recursive` is false, direct children (including build/VCS folders)
///   are listed without descending into subdirectories.
/// - Results are capped at [`MAX_RECURSIVE_ENTRIES`].
pub fn list_folder_index(
    root: &Path,
    show_hidden: bool,
    recursive: bool,
) -> Result<RecursiveListing, String> {
    list_folder_index_with_limit(root, show_hidden, recursive, MAX_RECURSIVE_ENTRIES)
}

fn list_folder_index_with_limit(
    root: &Path,
    show_hidden: bool,
    recursive: bool,
    limit: usize,
) -> Result<RecursiveListing, String> {
    // Verify the root itself is readable before starting the walk.
    let initial_read = fs::read_dir(root).map_err(|err| format!("{}: {err}", root.display()))?;
    let mut entries = Vec::new();
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::new();
    let mut truncated = false;

    let process_dir = |read_dir: fs::ReadDir,
                       rel_dir: &str,
                       entries: &mut Vec<FileIndexEntry>,
                       queue: &mut VecDeque<(PathBuf, String)>|
     -> bool {
        for item in read_dir {
            let Ok(entry) = item else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let sym_meta = fs::symlink_metadata(&path).ok();
            let is_symlink = sym_meta
                .as_ref()
                .is_some_and(|m| m.file_type().is_symlink());
            let target_meta = if is_symlink {
                fs::metadata(&path).ok()
            } else {
                sym_meta
            };
            let is_dir = target_meta.as_ref().is_some_and(|m| m.is_dir());

            if recursive && is_dir && IGNORED_RECURSIVE_DIRS.contains(&name.as_str()) {
                continue;
            }

            let size = if is_dir {
                None
            } else {
                target_meta.as_ref().map(|m| m.len())
            };
            let modified = target_meta.as_ref().and_then(|m| m.modified().ok());

            if entries.len() >= limit {
                return true;
            }
            entries.push(FileIndexEntry {
                name: name.clone(),
                relative_dir: rel_dir.to_string(),
                path: path.clone(),
                is_dir,
                size,
                modified,
            });

            if recursive && is_dir && !is_symlink {
                let child_rel = if rel_dir.is_empty() {
                    name
                } else {
                    format!("{rel_dir}/{name}")
                };
                queue.push_back((path, child_rel));
            }
        }
        false
    };

    if process_dir(initial_read, "", &mut entries, &mut queue) {
        truncated = true;
    }

    while recursive
        && !truncated
        && let Some((dir_path, rel_dir)) = queue.pop_front()
    {
        let Ok(read_dir) = fs::read_dir(&dir_path) else {
            continue;
        };
        if process_dir(read_dir, &rel_dir, &mut entries, &mut queue) {
            truncated = true;
        }
    }

    Ok(RecursiveListing { entries, truncated })
}

/// Sort recursive file-index entries in place by `column` and `direction`,
/// always grouping folders before files.
pub fn sort_file_index(
    entries: &mut [FileIndexEntry],
    column: FileSearchSortColumn,
    direction: SortDirection,
) {
    entries.sort_by(|a, b| {
        let ord = match column {
            FileSearchSortColumn::Name => a
                .name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name)),
            FileSearchSortColumn::Location => a
                .relative_dir
                .to_lowercase()
                .cmp(&b.relative_dir.to_lowercase())
                .then_with(|| a.relative_dir.cmp(&b.relative_dir)),
            FileSearchSortColumn::Size => a.size.cmp(&b.size),
            FileSearchSortColumn::Modified => a.modified.cmp(&b.modified),
        };
        let ord = match direction {
            SortDirection::Ascending => ord,
            SortDirection::Descending => ord.reverse(),
        };
        b.is_dir
            .cmp(&a.is_dir)
            .then(ord)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.relative_dir.cmp(&b.relative_dir))
    });
}

/// Return true if `entry` matches a whitespace-separated, case-insensitive
/// filter query across its name, relative path, and optional formatted
/// modification date.
pub fn matches_file_filter(
    entry: &FileIndexEntry,
    query: &str,
    modified_text: Option<&str>,
) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return true;
    }
    let rel_path = if entry.relative_dir.is_empty() {
        entry.name.to_lowercase()
    } else {
        format!(
            "{}/{}",
            entry.relative_dir.to_lowercase(),
            entry.name.to_lowercase()
        )
    };
    let date_lower = modified_text.map(str::to_lowercase);
    trimmed.split_whitespace().all(|token| {
        let needle = token.to_lowercase();
        rel_path.contains(&needle)
            || date_lower
                .as_deref()
                .is_some_and(|date| date.contains(&needle))
    })
}

/// Format a byte count into a compact human-readable size (`512 B`, `4.2 KiB`,
/// `1.8 MiB`, `2.0 GiB`).
pub fn format_file_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;

    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MIB {
        let val = b / KIB;
        if val >= 100.0 {
            format!("{val:.0} KiB")
        } else {
            format!("{val:.1} KiB")
        }
    } else if b < GIB {
        let val = b / MIB;
        if val >= 100.0 {
            format!("{val:.0} MiB")
        } else {
            format!("{val:.1} MiB")
        }
    } else {
        format!("{:.1} GiB", b / GIB)
    }
}

/// Fallback terminal emulators checked in order when `$TERMINAL` is unset.
const TERMINAL_CANDIDATES: &[&str] = &[
    "x-terminal-emulator",
    "kgx",
    "ptyxis",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "alacritty",
    "kitty",
    "wezterm",
    "foot",
    "tilix",
    "xterm",
];

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_in_path(name: &str, path_env: Option<&OsStr>) -> Option<PathBuf> {
    let path_env = path_env?;
    for dir in std::env::split_paths(path_env) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Resolve a terminal emulator binary by checking `terminal_env` (`$TERMINAL`)
/// first, then standard Linux terminal emulators on `path_env` (`$PATH`).
pub fn resolve_terminal_binary(
    terminal_env: Option<&str>,
    path_env: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(raw) = terminal_env.map(str::trim).filter(|s| !s.is_empty()) {
        let candidate = Path::new(raw);
        if raw.contains('/') {
            if is_executable_file(candidate) {
                return Some(candidate.to_path_buf());
            }
        } else if let Some(found) = find_in_path(raw, path_env) {
            return Some(found);
        }
    }
    for name in TERMINAL_CANDIDATES {
        if let Some(found) = find_in_path(name, path_env) {
            return Some(found);
        }
    }
    None
}

/// Launch the user's terminal emulator detached in `dir`.
pub fn open_terminal_in(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("{} is not a folder.", dir.display()));
    }
    let terminal_env = std::env::var("TERMINAL").ok();
    let path_env = std::env::var_os("PATH");
    let Some(bin) = resolve_terminal_binary(terminal_env.as_deref(), path_env.as_deref()) else {
        return Err("No terminal emulator found. Install one or set $TERMINAL.".to_string());
    };
    terminal_command(&bin, dir)
        .and_then(|mut command| {
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        })
        .map(|_| ())
        .map_err(|err| format!("Could not open {}: {err}", bin.display()))
}

fn terminal_command(bin: &Path, dir: &Path) -> io::Result<Command> {
    let mut command = Command::new(bin);
    command.current_dir(dir);
    let resolved = bin.canonicalize();
    if resolved
        .as_deref()
        .unwrap_or(bin)
        .ends_with("garcon-terminal-handler")
    {
        // ChromeOS opens a host terminal, which doesn't inherit this process's
        // working directory. Pass the path as an argument to the guest shell.
        let directory = std::path::absolute(dir)?;
        let directory = directory.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "ChromeOS Terminal requires a UTF-8 folder path",
            )
        })?;
        command.args([
            "--",
            "/bin/sh",
            "-c",
            r#"cd -- "$1" && exec "${SHELL:-/bin/sh}" -i"#,
            "based-open-terminal",
            directory,
        ]);
    }
    Ok(command)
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

    #[test]
    fn copy_entry_duplicates_with_unique_names_and_handles_folders() {
        let dir = temp_dir("copy");
        let note = dir.join("note.md");
        fs::write(&note, "hello").unwrap();

        let copy1 = copy_entry(&note, &dir).unwrap();
        assert_eq!(copy1.file_name().unwrap(), "note (copy).md");
        assert_eq!(fs::read_to_string(&copy1).unwrap(), "hello");

        let copy2 = copy_entry(&note, &dir).unwrap();
        assert_eq!(copy2.file_name().unwrap(), "note (copy 2).md");

        let folder = dir.join("sub");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("nested/a.txt"), "inside").unwrap();

        // Copying a folder into itself or a descendant is refused.
        assert!(copy_entry(&folder, &folder).is_err());
        assert!(copy_entry(&folder, &folder.join("nested")).is_err());

        let copied_dir = copy_entry(&folder, &dir).unwrap();
        assert_eq!(copied_dir.file_name().unwrap(), "sub (copy)");
        assert_eq!(
            fs::read_to_string(copied_dir.join("nested/a.txt")).unwrap(),
            "inside"
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn copy_entry_recreates_symlinks_without_dereferencing() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("copy-symlink");
        let target_dir = dir.join("real");
        fs::create_dir_all(&target_dir).unwrap();
        let link = dir.join("link");
        symlink(&target_dir, &link).unwrap();

        let copied = copy_entry(&link, &dir).unwrap();
        assert!(
            fs::symlink_metadata(&copied)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_link(&copied).unwrap(), target_dir);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn resolve_folder_input_handles_relative_absolute_and_home_paths() {
        let dir = temp_dir("resolve-folder");
        let sub = dir.join("sub");
        let file = dir.join("file.md");
        fs::create_dir_all(&sub).unwrap();
        fs::write(&file, "hi").unwrap();
        let canon_dir = dir.canonicalize().unwrap();
        let canon_sub = sub.canonicalize().unwrap();

        assert_eq!(
            resolve_folder_input("sub", &canon_dir, &canon_dir),
            Some(canon_sub.clone())
        );
        assert_eq!(
            resolve_folder_input("~", &canon_sub, &canon_dir),
            Some(canon_dir.clone())
        );
        assert_eq!(
            resolve_folder_input("~/sub", &canon_dir, &canon_dir),
            Some(canon_sub.clone())
        );
        assert_eq!(
            resolve_folder_input(canon_sub.to_str().unwrap(), &canon_dir, &canon_dir),
            Some(canon_sub)
        );
        assert!(resolve_folder_input("", &canon_dir, &canon_dir).is_none());
        assert!(resolve_folder_input("file.md", &canon_dir, &canon_dir).is_none());
        assert!(resolve_folder_input("missing", &canon_dir, &canon_dir).is_none());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prune_nested_entries_drops_descendants_and_duplicates() {
        let entry = |path: &str, is_dir: bool| ExplorerEntry {
            name: Path::new(path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            path: PathBuf::from(path),
            is_dir,
        };
        let input = vec![
            entry("/root/dir", true),
            entry("/root/dir/nested.md", false),
            entry("/root/dir/sub", true),
            entry("/root/dir/sub/deep.md", false),
            entry("/root/dir-sibling/file.md", false),
            entry("/root/top.md", false),
            entry("/root/top.md", false),
        ];
        let pruned = prune_nested_entries(&input);
        let paths: Vec<&Path> = pruned.iter().map(|e| e.path.as_path()).collect();
        assert_eq!(
            paths,
            vec![
                Path::new("/root/dir"),
                Path::new("/root/dir-sibling/file.md"),
                Path::new("/root/top.md"),
            ]
        );
    }

    #[test]
    fn list_folder_index_supports_shallow_and_recursive_modes() {
        let dir = temp_dir("recursive");
        fs::write(dir.join("root.md"), "hello").unwrap();
        fs::write(dir.join(".hidden.md"), "secret").unwrap();
        fs::create_dir_all(dir.join("sub/deep")).unwrap();
        fs::write(dir.join("sub/mid.txt"), "mid").unwrap();
        fs::write(dir.join("sub/deep/leaf.rs"), "fn main() {}").unwrap();
        fs::create_dir_all(dir.join("target/debug")).unwrap();
        fs::write(dir.join("target/debug/artifact"), "bin").unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".git/HEAD"), "ref").unwrap();

        // Non-recursive lists direct children including `target/`, without
        // descending into subdirectories.
        let shallow = list_folder_index(&dir, false, false).unwrap();
        assert!(!shallow.truncated);
        let shallow_names: Vec<&str> = shallow.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(shallow_names.contains(&"root.md"));
        assert!(shallow_names.contains(&"sub"));
        assert!(shallow_names.contains(&"target"));
        assert!(!shallow_names.contains(&"mid.txt"));
        assert!(!shallow_names.contains(&".hidden.md"));

        let hidden_off = list_folder_index(&dir, false, true).unwrap();
        assert!(!hidden_off.truncated);
        let rels: Vec<String> = hidden_off
            .entries
            .iter()
            .map(|e| {
                if e.relative_dir.is_empty() {
                    e.name.clone()
                } else {
                    format!("{}/{}", e.relative_dir, e.name)
                }
            })
            .collect();
        assert!(rels.contains(&"root.md".to_string()));
        assert!(rels.contains(&"sub".to_string()));
        assert!(rels.contains(&"sub/mid.txt".to_string()));
        assert!(rels.contains(&"sub/deep".to_string()));
        assert!(rels.contains(&"sub/deep/leaf.rs".to_string()));
        assert!(!rels.iter().any(|r| r.contains(".hidden")));
        assert!(!rels.iter().any(|r| r.contains("target")));
        assert!(!rels.iter().any(|r| r.contains(".git")));

        let hidden_on = list_folder_index(&dir, true, true).unwrap();
        assert!(hidden_on.entries.iter().any(|e| e.name == ".hidden.md"));
        // `.git` and `target` remain skipped in recursive mode even with hidden files shown.
        assert!(!hidden_on.entries.iter().any(|e| e.name == ".git"));
        assert!(!hidden_on.entries.iter().any(|e| e.name == "target"));

        // Opening an ignored dir directly as root still lists its contents.
        let target_listing = list_folder_index(&dir.join("target"), false, true).unwrap();
        assert!(target_listing.entries.iter().any(|e| e.name == "artifact"));

        // Truncation limit is respected.
        let capped = list_folder_index_with_limit(&dir, false, true, 2).unwrap();
        assert_eq!(capped.entries.len(), 2);
        assert!(capped.truncated);

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn list_recursive_does_not_loop_on_directory_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("recursive-symlink-loop");
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/file.txt"), "ok").unwrap();
        symlink(&dir, dir.join("sub/loop_back")).unwrap();

        let listing = list_folder_index(&dir, false, true).unwrap();
        assert!(!listing.truncated);
        assert!(listing.entries.iter().any(|e| e.name == "file.txt"));
        assert!(
            listing
                .entries
                .iter()
                .any(|e| e.name == "loop_back" && e.is_dir)
        );
        assert_eq!(listing.entries.len(), 3);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sort_and_filter_file_index_and_format_sizes() {
        use std::time::Duration;

        let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let t2 = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000);
        let mut entries = vec![
            FileIndexEntry {
                name: "zeta.md".into(),
                relative_dir: "docs".into(),
                path: PathBuf::from("/root/docs/zeta.md"),
                is_dir: false,
                size: Some(100),
                modified: Some(t1),
            },
            FileIndexEntry {
                name: "Alpha.rs".into(),
                relative_dir: "src".into(),
                path: PathBuf::from("/root/src/Alpha.rs"),
                is_dir: false,
                size: Some(5_000),
                modified: Some(t2),
            },
            FileIndexEntry {
                name: "notes".into(),
                relative_dir: String::new(),
                path: PathBuf::from("/root/notes"),
                is_dir: true,
                size: None,
                modified: Some(t1),
            },
        ];

        sort_file_index(
            &mut entries,
            FileSearchSortColumn::Name,
            SortDirection::Ascending,
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["notes", "Alpha.rs", "zeta.md"]);

        sort_file_index(
            &mut entries,
            FileSearchSortColumn::Size,
            SortDirection::Descending,
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["notes", "Alpha.rs", "zeta.md"]);

        sort_file_index(
            &mut entries,
            FileSearchSortColumn::Modified,
            SortDirection::Descending,
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["notes", "Alpha.rs", "zeta.md"]);

        sort_file_index(
            &mut entries,
            FileSearchSortColumn::Location,
            SortDirection::Ascending,
        );
        assert_eq!(entries[0].name, "notes");

        assert!(matches_file_filter(&entries[0], "", None));
        let alpha = entries.iter().find(|e| e.name == "Alpha.rs").unwrap();
        assert!(matches_file_filter(alpha, "src alpha", None));
        assert!(matches_file_filter(
            alpha,
            "2026-11",
            Some("2026-11-28 08:30")
        ));
        assert!(!matches_file_filter(alpha, "docs alpha", None));

        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(1536), "1.5 KiB");
        assert_eq!(format_file_size(200 * 1024), "200 KiB");
        assert_eq!(format_file_size(2 * 1024 * 1024), "2.0 MiB");
        assert_eq!(format_file_size(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[cfg(unix)]
    #[test]
    fn resolve_terminal_binary_prefers_terminal_env_then_candidates() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("terminal");
        let make_exec = |name: &str| {
            let p = dir.join(name);
            fs::write(&p, "#!/bin/sh\n").unwrap();
            let mut perms = fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&p, perms).unwrap();
            p
        };

        let path_env = dir.as_os_str();
        assert_eq!(resolve_terminal_binary(None, Some(path_env)), None);

        let xterm = make_exec("xterm");
        assert_eq!(
            resolve_terminal_binary(None, Some(path_env)),
            Some(xterm.clone())
        );

        let kgx = make_exec("kgx");
        assert_eq!(
            resolve_terminal_binary(None, Some(path_env)),
            Some(kgx.clone())
        );

        let custom = make_exec("my-term");
        assert_eq!(
            resolve_terminal_binary(Some("my-term"), Some(path_env)),
            Some(custom.clone())
        );
        assert_eq!(
            resolve_terminal_binary(Some(custom.to_str().unwrap()), None),
            Some(custom)
        );
        // Non-existent $TERMINAL falls back to PATH candidates.
        assert_eq!(
            resolve_terminal_binary(Some("missing"), Some(path_env)),
            Some(kgx)
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn chromeos_terminal_gets_the_directory_as_an_argument() {
        let dir = temp_dir("terminal-directory");
        let folder = dir.join("folder with spaces and 'quotes'");
        fs::create_dir(&folder).unwrap();
        let handler = dir.join("garcon-terminal-handler");
        fs::write(&handler, "").unwrap();
        let alternative = dir.join("x-terminal-emulator");
        std::os::unix::fs::symlink(&handler, &alternative).unwrap();

        let command = terminal_command(&alternative, &folder).unwrap();
        assert_eq!(command.get_program(), alternative.as_os_str());
        assert_eq!(command.get_current_dir(), Some(folder.as_path()));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(&args[..3], ["--", "/bin/sh", "-c"]);
        assert_eq!(args.last(), Some(&folder.as_os_str()));

        let command = terminal_command(&dir.join("xterm"), &folder).unwrap();
        assert_eq!(command.get_current_dir(), Some(folder.as_path()));
        assert_eq!(command.get_args().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn copy_entry_retargets_escaping_relative_symlinks_and_keeps_internal_ones() {
        let dir = temp_dir("copy-symlinks");
        let outside = dir.join("outside.txt");
        fs::write(&outside, "shared").unwrap();

        let src = dir.join("proj");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("inside.txt"), "internal").unwrap();
        std::os::unix::fs::symlink("../inside.txt", src.join("sub/internal_link")).unwrap();
        std::os::unix::fs::symlink("../../outside.txt", src.join("sub/external_link")).unwrap();

        let dest = dir.join("dest/nested");
        fs::create_dir_all(&dest).unwrap();

        // Copying the folder keeps internal links pointing inside the copy and
        // retargets external links so they still resolve to `outside.txt`.
        let copied_dir = copy_entry(&src, &dest).unwrap();
        assert_eq!(
            fs::read_link(copied_dir.join("sub/internal_link")).unwrap(),
            PathBuf::from("../inside.txt")
        );
        assert_eq!(
            fs::read_to_string(copied_dir.join("sub/external_link")).unwrap(),
            "shared"
        );

        // Copying a single relative symlink into another folder retargets it.
        let copied_link = copy_entry(&src.join("sub/internal_link"), &dest).unwrap();
        assert_eq!(fs::read_to_string(&copied_link).unwrap(), "internal");

        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn copy_recursive_cleans_up_partial_directory_on_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("copy-cleanup");
        let src = dir.join("src");
        let unreadable = src.join("blocked");
        fs::create_dir_all(&unreadable).unwrap();
        fs::write(src.join("ok.txt"), "ok").unwrap();
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();

        // Only meaningful when not running as root (root bypasses chmod 000).
        let can_read = fs::read_dir(&unreadable).is_ok();
        let target = dir.join("dst");
        if !can_read {
            let err = copy_recursive(&src, &target, Some(&src));
            assert!(err.is_err());
            assert!(!target.exists());
        }

        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
