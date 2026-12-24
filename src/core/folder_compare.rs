//! GTK-free recursive folder comparison model, scanner, roll-up, single-pair
//! refresh, and in-place side swapping.
//!
//! Scans compare pairs cheaply (size first, then streamed byte comparison)
//! without building text diffs or loading whole files into memory.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::MAX_OPEN_BYTES;
use crate::core::explorer::format_file_size;
use crate::core::fsutil;
use crate::core::textstats::format_thousands;
use crate::core::trash::SortDirection;

/// Explicit entry limit for folder comparison scans (distinct from
/// `core::explorer::MAX_ENTRIES_PER_DIR`).
pub const DEFAULT_MAX_SCAN_ENTRIES: usize = 50_000;

/// Chunk size for streamed equal-size byte comparisons.
const COMPARE_CHUNK_BYTES: usize = 64 * 1024;

/// Entry kind observed on one side of a comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    /// Symlink pointing to a regular file (its target is compared by bytes).
    SymlinkFile,
    /// Symlink pointing to a directory (never followed into subdirectories).
    SymlinkDir,
    /// Broken symlink (target cannot be resolved).
    BrokenSymlink,
    Other,
}

impl EntryKind {
    pub fn is_dir_like(self) -> bool {
        matches!(self, Self::Dir)
    }

    pub fn is_file_like(self) -> bool {
        matches!(self, Self::File | Self::SymlinkFile)
    }

    pub fn is_copyable(self) -> bool {
        matches!(self, Self::File | Self::SymlinkFile | Self::Dir)
    }

    pub fn type_description(self) -> &'static str {
        match self {
            Self::File => "Regular file",
            Self::Dir => "Folder",
            Self::SymlinkFile => "Symbolic link to file",
            Self::SymlinkDir => "Symbolic link to folder",
            Self::BrokenSymlink => "Broken symbolic link",
            Self::Other => "Special entry",
        }
    }
}

/// Visual icon category for a read-only row summary card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntrySummaryKind {
    File,
    Folder,
    BrokenLink,
    Other,
}

/// Read-only metadata summary displayed in one pane of a summary view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntrySummary {
    pub kind: EntrySummaryKind,
    pub label: &'static str,
    pub detail_lines: Vec<String>,
}

/// Recursive folder content counts used by Folder summary cards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderCount {
    pub folders: usize,
    pub files: usize,
    pub truncated: bool,
    pub unreadable: bool,
}

impl FolderCount {
    pub fn total(&self) -> usize {
        self.folders.saturating_add(self.files)
    }
}

impl EntrySummary {
    /// Append an extra note line separated by a blank row above it.
    pub fn with_extra_note(mut self, note: &str) -> Self {
        self.detail_lines.push(String::new());
        self.detail_lines.push(note.to_string());
        self
    }

    /// Insert a symlink target detail line immediately after `Type:` when
    /// present.
    pub fn with_symlink_target(mut self, target: &str) -> Self {
        let insert_at = self
            .detail_lines
            .iter()
            .position(|l| l.starts_with("Type:"))
            .map(|i| i + 1)
            .unwrap_or(self.detail_lines.len());
        self.detail_lines
            .insert(insert_at, format!("Target: {target}"));
        self
    }
}

/// Format a [`FolderCount`] for display inside a folder summary card.
pub fn format_folder_count(count: &FolderCount) -> String {
    if count.unreadable {
        return "Contents unavailable".to_string();
    }
    if count.truncated {
        return format!("{}+ entries", format_thousands(count.total()));
    }
    let folder_noun = if count.folders == 1 {
        "folder"
    } else {
        "folders"
    };
    let file_noun = if count.files == 1 { "file" } else { "files" };
    format!(
        "{} {folder_noun}, {} {file_noun}",
        format_thousands(count.folders),
        format_thousands(count.files)
    )
}

/// Build an [`EntrySummary`] for one side of a row summary view.
///
/// The modified timestamp is displayed in the pane header rather than repeated
/// below the icon. When `folder_count` is `Some`, a `Dir` entry displays the
/// formatted count line; when `None`, it displays `"Counting…"` until
/// background counting completes.
pub fn build_entry_summary(
    kind: EntryKind,
    size: Option<u64>,
    too_large_note: bool,
    folder_count: Option<&FolderCount>,
) -> EntrySummary {
    let mut detail_lines = Vec::new();
    match kind {
        EntryKind::File | EntryKind::SymlinkFile => {
            let size_text = size
                .map(format_file_size)
                .unwrap_or_else(|| "—".to_string());
            detail_lines.push(format!("Size: {size_text}"));
            detail_lines.push(format!("Type: {}", kind.type_description()));
            if too_large_note {
                detail_lines.push(String::new());
                detail_lines.push("Too large to display (16 MiB limit)".to_string());
            }
            EntrySummary {
                kind: EntrySummaryKind::File,
                label: "File",
                detail_lines,
            }
        }
        EntryKind::Dir => {
            let contents = match folder_count {
                Some(count) => format_folder_count(count),
                None => "Counting…".to_string(),
            };
            detail_lines.push(contents);
            EntrySummary {
                kind: EntrySummaryKind::Folder,
                label: "Folder",
                detail_lines,
            }
        }
        EntryKind::BrokenSymlink => {
            detail_lines.push(format!("Type: {}", kind.type_description()));
            EntrySummary {
                kind: EntrySummaryKind::BrokenLink,
                label: "Broken link",
                detail_lines,
            }
        }
        EntryKind::SymlinkDir | EntryKind::Other => {
            detail_lines.push(format!("Type: {}", kind.type_description()));
            EntrySummary {
                kind: EntrySummaryKind::Other,
                label: "Other",
                detail_lines,
            }
        }
    }
}

/// Recursively count folders and files under `dir`, including hidden entries,
/// without following symlinked directories.
///
/// Returns `None` if cancelled via `cancel`. Stops and sets `truncated = true`
/// when `max_entries` is reached.
pub fn count_folder_contents(
    dir: &Path,
    max_entries: usize,
    cancel: &AtomicBool,
) -> Option<FolderCount> {
    let mut count = FolderCount::default();
    let root_entries = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(_) => {
            count.unreadable = true;
            return Some(count);
        }
    };
    let mut stack = vec![root_entries];
    while let Some(iter) = stack.last_mut() {
        if cancel.load(AtomicOrdering::Relaxed) {
            return None;
        }
        let Some(entry_res) = iter.next() else {
            stack.pop();
            continue;
        };
        if count.total() >= max_entries {
            count.truncated = true;
            break;
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        let Ok(sym) = fs::symlink_metadata(&path) else {
            continue;
        };
        let ft = sym.file_type();
        if ft.is_symlink() {
            if fs::metadata(&path).is_ok_and(|target| target.is_file()) {
                count.files += 1;
            }
        } else if ft.is_dir() {
            count.folders += 1;
            if let Ok(sub) = fs::read_dir(&path) {
                stack.push(sub);
            }
        } else if ft.is_file() {
            count.files += 1;
        }
    }
    Some(count)
}

/// Whole-entry side actions available in row views and context menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideAction {
    CopyToRight,
    CopyToLeft,
    OverwriteRight,
    OverwriteLeft,
    DeleteFile,
    DeleteFolder,
}

impl SideAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::CopyToRight => "Copy to Right",
            Self::CopyToLeft => "Copy to Left",
            Self::OverwriteRight => "Overwrite Right Side",
            Self::OverwriteLeft => "Overwrite Left Side",
            Self::DeleteFile => "Delete File",
            Self::DeleteFolder => "Delete Folder",
        }
    }

    pub fn is_destructive(self) -> bool {
        matches!(
            self,
            Self::OverwriteRight | Self::OverwriteLeft | Self::DeleteFile | Self::DeleteFolder
        )
    }
}

/// Left and right side actions for a single row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowSideActions {
    pub left: Option<SideAction>,
    pub right: Option<SideAction>,
}

/// True when `node` represents a pair whose existing entries can overwrite each
/// other (regular files, file symlinks, and real folders in cross-type pairs).
pub fn is_replaceable_pair(node: &CompareNode) -> bool {
    matches!(
        node.status,
        CompareStatus::Different
            | CompareStatus::BinaryDiffers
            | CompareStatus::TooLarge
            | CompareStatus::TypeDiffers
    ) && matches!(
        (node.kind_left, node.kind_right),
        (Some(kl), Some(kr))
            if kl.is_copyable()
                && kr.is_copyable()
                && !(kl == EntryKind::Dir && kr == EntryKind::Dir)
    )
}

/// True when copying left → right is supported for `node`.
pub fn can_copy_right(node: &CompareNode) -> bool {
    match node.status {
        CompareStatus::LeftOnly => node.kind_left.is_some_and(EntryKind::is_copyable),
        CompareStatus::Different
        | CompareStatus::BinaryDiffers
        | CompareStatus::TooLarge
        | CompareStatus::TypeDiffers => is_replaceable_pair(node),
        _ => false,
    }
}

/// True when copying right → left is supported for `node`.
pub fn can_copy_left(node: &CompareNode) -> bool {
    match node.status {
        CompareStatus::RightOnly => node.kind_right.is_some_and(EntryKind::is_copyable),
        CompareStatus::Different
        | CompareStatus::BinaryDiffers
        | CompareStatus::TooLarge
        | CompareStatus::TypeDiffers => is_replaceable_pair(node),
        _ => false,
    }
}

/// True when activating `node` opens the read-only two-pane summary view.
pub fn is_summary_openable(node: &CompareNode) -> bool {
    match node.status {
        CompareStatus::TypeDiffers | CompareStatus::TooLarge | CompareStatus::BinaryDiffers => true,
        CompareStatus::LeftOnly | CompareStatus::RightOnly => node.is_dir(),
        _ => false,
    }
}

/// Derive the explicit left/right side actions for a row view.
pub fn row_side_actions(node: &CompareNode) -> RowSideActions {
    match node.status {
        CompareStatus::LeftOnly => RowSideActions {
            left: node.kind_left.map(|k| {
                if k == EntryKind::Dir {
                    SideAction::DeleteFolder
                } else {
                    SideAction::DeleteFile
                }
            }),
            right: node
                .kind_left
                .filter(|k| k.is_copyable())
                .map(|_| SideAction::CopyToRight),
        },
        CompareStatus::RightOnly => RowSideActions {
            left: node
                .kind_right
                .filter(|k| k.is_copyable())
                .map(|_| SideAction::CopyToLeft),
            right: node.kind_right.map(|k| {
                if k == EntryKind::Dir {
                    SideAction::DeleteFolder
                } else {
                    SideAction::DeleteFile
                }
            }),
        },
        CompareStatus::Different
        | CompareStatus::BinaryDiffers
        | CompareStatus::TooLarge
        | CompareStatus::TypeDiffers => RowSideActions {
            left: can_copy_left(node).then_some(SideAction::OverwriteLeft),
            right: can_copy_right(node).then_some(SideAction::OverwriteRight),
        },
        CompareStatus::Identical | CompareStatus::Unreadable => RowSideActions::default(),
    }
}

/// Comparison status for a file or folder node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareStatus {
    Identical,
    Different,
    LeftOnly,
    RightOnly,
    TypeDiffers,
    BinaryDiffers,
    TooLarge,
    Unreadable,
}

impl CompareStatus {
    /// True when this status represents any difference (including missing or
    /// unreadable entries) for folder roll-ups and summary counts.
    pub fn is_diff(self) -> bool {
        self != Self::Identical
    }

    /// Flip directional statuses when swapping Left ↔ Right.
    pub fn swapped(self) -> Self {
        match self {
            Self::LeftOnly => Self::RightOnly,
            Self::RightOnly => Self::LeftOnly,
            other => other,
        }
    }

    /// Semantic sort rank for Flat view (differences first, identical last).
    pub fn sort_rank(self) -> u8 {
        match self {
            Self::Different => 0,
            Self::LeftOnly => 1,
            Self::RightOnly => 2,
            Self::TypeDiffers => 3,
            Self::BinaryDiffers => 4,
            Self::TooLarge => 5,
            Self::Unreadable => 6,
            Self::Identical => 7,
        }
    }
}

/// Sortable columns in Folder Compare's Flat view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareSortColumn {
    Name,
    Location,
    Status,
    LeftSize,
    LeftModified,
    RightSize,
    RightModified,
}

/// Display label for an entry's parent folder relative to the comparison root.
/// Direct children show `"."`, matching the Search popover.
pub fn node_location(rel_path: &Path) -> String {
    match rel_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_string_lossy().into_owned(),
        _ => ".".to_string(),
    }
}

/// Collect leaf entries across the tree for Flat view. Shared folders are
/// omitted; one-sided folders are flattened to their contained entries (empty
/// one-sided folders are kept so they remain visible).
pub fn flatten_compare_nodes(nodes: &[CompareNode], out: &mut Vec<CompareNode>) {
    for node in nodes {
        if node.is_dir() {
            if !node.children.is_empty() {
                flatten_compare_nodes(&node.children, out);
            } else if !matches!(
                node.status,
                CompareStatus::Identical | CompareStatus::Different
            ) {
                out.push(node.clone());
            }
        } else {
            out.push(node.clone());
        }
    }
}

/// Sort flattened comparison entries by `column` and `direction`. Missing
/// sizes and timestamps always sort last regardless of sort direction.
pub fn sort_flat_nodes(
    nodes: &mut [CompareNode],
    column: CompareSortColumn,
    direction: SortDirection,
) {
    fn cmp_opt<T: Ord>(a: Option<T>, b: Option<T>, dir: SortDirection) -> Ordering {
        match (a, b) {
            (None, None) => Ordering::Equal,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(x), Some(y)) => match dir {
                SortDirection::Ascending => x.cmp(&y),
                SortDirection::Descending => y.cmp(&x),
            },
        }
    }

    nodes.sort_by(|a, b| {
        let primary = match column {
            CompareSortColumn::Name => {
                let ord = a
                    .name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.name.cmp(&b.name));
                if direction == SortDirection::Descending {
                    ord.reverse()
                } else {
                    ord
                }
            }
            CompareSortColumn::Location => {
                let loc_a = node_location(&a.rel_path);
                let loc_b = node_location(&b.rel_path);
                let ord = loc_a
                    .to_lowercase()
                    .cmp(&loc_b.to_lowercase())
                    .then_with(|| loc_a.cmp(&loc_b));
                if direction == SortDirection::Descending {
                    ord.reverse()
                } else {
                    ord
                }
            }
            CompareSortColumn::Status => {
                let ord = a.status.sort_rank().cmp(&b.status.sort_rank());
                if direction == SortDirection::Descending {
                    ord.reverse()
                } else {
                    ord
                }
            }
            CompareSortColumn::LeftSize => cmp_opt(a.size_left, b.size_left, direction),
            CompareSortColumn::LeftModified => cmp_opt(a.mtime_left, b.mtime_left, direction),
            CompareSortColumn::RightSize => cmp_opt(a.size_right, b.size_right, direction),
            CompareSortColumn::RightModified => cmp_opt(a.mtime_right, b.mtime_right, direction),
        };
        primary.then_with(|| a.rel_path.cmp(&b.rel_path))
    });
}

/// Aggregate entry counts across file leaves in a [`CompareTree`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompareCounts {
    pub identical: usize,
    pub different: usize,
    pub left_only: usize,
    pub right_only: usize,
    pub type_differs: usize,
    pub binary_differs: usize,
    pub too_large: usize,
    pub unreadable: usize,
}

impl CompareCounts {
    fn record(&mut self, status: CompareStatus) {
        match status {
            CompareStatus::Identical => self.identical += 1,
            CompareStatus::Different => self.different += 1,
            CompareStatus::LeftOnly => self.left_only += 1,
            CompareStatus::RightOnly => self.right_only += 1,
            CompareStatus::TypeDiffers => self.type_differs += 1,
            CompareStatus::BinaryDiffers => self.binary_differs += 1,
            CompareStatus::TooLarge => self.too_large += 1,
            CompareStatus::Unreadable => self.unreadable += 1,
        }
    }

    pub fn swap_sides(&mut self) {
        std::mem::swap(&mut self.left_only, &mut self.right_only);
    }
}

/// One node in the merged comparison tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareNode {
    pub name: String,
    pub rel_path: PathBuf,
    pub kind_left: Option<EntryKind>,
    pub kind_right: Option<EntryKind>,
    pub size_left: Option<u64>,
    pub size_right: Option<u64>,
    pub mtime_left: Option<SystemTime>,
    pub mtime_right: Option<SystemTime>,
    pub status: CompareStatus,
    pub children: Vec<CompareNode>,
}

impl CompareNode {
    pub fn is_dir(&self) -> bool {
        self.kind_left.is_some_and(EntryKind::is_dir_like)
            || self.kind_right.is_some_and(EntryKind::is_dir_like)
    }

    /// Recompute this folder's roll-up status from its children.
    fn recompute_rollup(&mut self) {
        if self.kind_left.is_none() {
            self.status = CompareStatus::RightOnly;
            return;
        }
        if self.kind_right.is_none() {
            self.status = CompareStatus::LeftOnly;
            return;
        }
        if self.kind_left == Some(EntryKind::Dir) && self.kind_right == Some(EntryKind::Dir) {
            if self.children.iter().any(|c| c.status.is_diff()) {
                self.status = CompareStatus::Different;
            } else {
                self.status = CompareStatus::Identical;
            }
        }
    }

    fn swap_sides_recursive(&mut self) {
        std::mem::swap(&mut self.kind_left, &mut self.kind_right);
        std::mem::swap(&mut self.size_left, &mut self.size_right);
        std::mem::swap(&mut self.mtime_left, &mut self.mtime_right);
        self.status = self.status.swapped();
        for child in &mut self.children {
            child.swap_sides_recursive();
        }
    }

    fn collect_counts(&self, counts: &mut CompareCounts) {
        if self.kind_left == Some(EntryKind::Dir) && self.kind_right == Some(EntryKind::Dir) {
            for child in &self.children {
                child.collect_counts(counts);
            }
        } else {
            counts.record(self.status);
        }
    }
}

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
/// directories are skipped to avoid cycles, matching [`scan_folders`].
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

/// Complete merged tree produced by [`scan_folders`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareTree {
    pub left_root: PathBuf,
    pub right_root: PathBuf,
    pub nodes: Vec<CompareNode>,
    pub counts: CompareCounts,
    pub truncated: bool,
    pub show_hidden: bool,
}

impl CompareTree {
    /// Flip the entire comparison tree left ↔ right in place without rescanning.
    pub fn swap_sides(&mut self) {
        std::mem::swap(&mut self.left_root, &mut self.right_root);
        for node in &mut self.nodes {
            node.swap_sides_recursive();
        }
        self.counts.swap_sides();
    }

    /// Recompute aggregate leaf counts from `self.nodes`.
    pub fn recompute_counts(&mut self) {
        let mut counts = CompareCounts::default();
        for node in &self.nodes {
            node.collect_counts(&mut counts);
        }
        self.counts = counts;
    }

    /// Update the status of a single leaf node (for example after opening a
    /// pair and discovering it is `BinaryDiffers` or `TooLarge`) and refresh
    /// ancestor folder roll-ups and summary counts.
    pub fn set_node_status(&mut self, rel_path: &Path, status: CompareStatus) -> bool {
        if set_status_in_slice(&mut self.nodes, rel_path, status) {
            self.recompute_counts();
            true
        } else {
            false
        }
    }

    /// Re-stat and re-compare a single relative path against disk, updating
    /// the node and its ancestor roll-ups and summary counts.
    pub fn refresh_pair(&mut self, rel_path: &Path) -> bool {
        let updated = refresh_in_slice(
            &mut self.nodes,
            &self.left_root,
            &self.right_root,
            rel_path,
            self.show_hidden,
        );
        if updated {
            self.recompute_counts();
        }
        updated
    }
}

fn set_status_in_slice(nodes: &mut [CompareNode], rel_path: &Path, status: CompareStatus) -> bool {
    for node in nodes {
        if node.rel_path == rel_path {
            node.status = status;
            return true;
        }
        if rel_path.starts_with(&node.rel_path)
            && set_status_in_slice(&mut node.children, rel_path, status)
        {
            node.recompute_rollup();
            return true;
        }
    }
    false
}

fn refresh_in_slice(
    nodes: &mut [CompareNode],
    left_root: &Path,
    right_root: &Path,
    rel_path: &Path,
    show_hidden: bool,
) -> bool {
    for node in nodes {
        if node.rel_path == rel_path {
            let left_path = left_root.join(rel_path);
            let right_path = right_root.join(rel_path);
            let left_meta = probe_entry(&left_path);
            let right_meta = probe_entry(&right_path);
            node.kind_left = left_meta.as_ref().map(|m| m.kind);
            node.size_left = left_meta.as_ref().and_then(|m| m.size);
            node.mtime_left = left_meta.as_ref().and_then(|m| m.mtime);
            node.kind_right = right_meta.as_ref().map(|m| m.kind);
            node.size_right = right_meta.as_ref().and_then(|m| m.size);
            node.mtime_right = right_meta.as_ref().and_then(|m| m.mtime);
            node.status = classify_pair(
                left_meta.as_ref().map(|m| (m.kind, m.size)),
                right_meta.as_ref().map(|m| (m.kind, m.size)),
                &left_path,
                &right_path,
            );
            if matches!(
                node.status,
                CompareStatus::LeftOnly | CompareStatus::RightOnly
            ) && (node.kind_left == Some(EntryKind::Dir)
                || node.kind_right == Some(EntryKind::Dir))
            {
                let cancel = Arc::new(AtomicBool::new(false));
                let mut visited = 0;
                let mut truncated = false;
                let options = ScanOptions {
                    show_hidden,
                    ..ScanOptions::default()
                };
                if let Ok(children) = walk_pair(
                    &left_path,
                    &right_path,
                    rel_path,
                    None,
                    None,
                    options,
                    &cancel,
                    &mut visited,
                    &mut truncated,
                    &mut |_| {},
                ) {
                    node.children = children;
                }
            }
            return true;
        }
        if rel_path.starts_with(&node.rel_path)
            && refresh_in_slice(
                &mut node.children,
                left_root,
                right_root,
                rel_path,
                show_hidden,
            )
        {
            let left_path = left_root.join(&node.rel_path);
            let right_path = right_root.join(&node.rel_path);
            let left_meta = probe_entry(&left_path);
            let right_meta = probe_entry(&right_path);
            node.kind_left = left_meta.as_ref().map(|m| m.kind);
            node.size_left = left_meta.as_ref().and_then(|m| m.size);
            node.mtime_left = left_meta.as_ref().and_then(|m| m.mtime);
            node.kind_right = right_meta.as_ref().map(|m| m.kind);
            node.size_right = right_meta.as_ref().and_then(|m| m.size);
            node.mtime_right = right_meta.as_ref().and_then(|m| m.mtime);
            node.recompute_rollup();
            return true;
        }
    }
    false
}

/// Errors that can abort a folder comparison before producing a tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanError {
    IdenticalRoots,
    Cancelled,
    Io(String),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IdenticalRoots => write!(f, "Cannot compare a folder with itself."),
            Self::Cancelled => write!(f, "Comparison cancelled."),
            Self::Io(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ScanError {}

/// Options controlling [`scan_folders`].
#[derive(Clone, Copy, Debug)]
pub struct ScanOptions {
    pub show_hidden: bool,
    pub max_entries: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            show_hidden: false,
            max_entries: DEFAULT_MAX_SCAN_ENTRIES,
        }
    }
}

/// Scan `left_root` and `right_root` recursively and return a merged
/// [`CompareTree`]. Both roots are canonicalized; identical roots are refused.
/// Nested roots are allowed with the inner root excluded from the outer walk.
pub fn scan_folders(
    left_root: &Path,
    right_root: &Path,
    options: ScanOptions,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(usize),
) -> Result<CompareTree, ScanError> {
    let left_canon = fs::canonicalize(left_root).map_err(|e| ScanError::Io(e.to_string()))?;
    let right_canon = fs::canonicalize(right_root).map_err(|e| ScanError::Io(e.to_string()))?;
    if left_canon == right_canon {
        return Err(ScanError::IdenticalRoots);
    }

    let exclude_from_left = right_canon
        .starts_with(&left_canon)
        .then_some(right_canon.as_path());
    let exclude_from_right = left_canon
        .starts_with(&right_canon)
        .then_some(left_canon.as_path());

    let mut visited = 0usize;
    let mut truncated = false;

    let nodes = walk_pair(
        &left_canon,
        &right_canon,
        Path::new(""),
        exclude_from_left,
        exclude_from_right,
        options,
        cancel,
        &mut visited,
        &mut truncated,
        &mut on_progress,
    )?;

    let mut tree = CompareTree {
        left_root: left_canon,
        right_root: right_canon,
        nodes,
        counts: CompareCounts::default(),
        truncated,
        show_hidden: options.show_hidden,
    };
    tree.recompute_counts();
    Ok(tree)
}

/// Metadata observed for one filesystem entry in a comparison.
#[derive(Clone, Copy, Debug)]
pub struct EntryMeta {
    pub kind: EntryKind,
    pub size: Option<u64>,
    pub mtime: Option<SystemTime>,
}

/// Stat `path` without following directory symlinks, returning `None` if it
/// does not exist.
pub fn probe_entry(path: &Path) -> Option<EntryMeta> {
    let sym = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => {
            return Some(EntryMeta {
                kind: EntryKind::Other,
                size: None,
                mtime: None,
            });
        }
    };
    let ft = sym.file_type();
    if ft.is_symlink() {
        match fs::metadata(path) {
            Ok(target) if target.is_dir() => Some(EntryMeta {
                kind: EntryKind::SymlinkDir,
                size: None,
                mtime: sym.modified().ok(),
            }),
            Ok(target) if target.is_file() => Some(EntryMeta {
                kind: EntryKind::SymlinkFile,
                size: Some(target.len()),
                mtime: target.modified().ok(),
            }),
            Ok(_) => Some(EntryMeta {
                kind: EntryKind::Other,
                size: None,
                mtime: sym.modified().ok(),
            }),
            Err(_) => Some(EntryMeta {
                kind: EntryKind::BrokenSymlink,
                size: None,
                mtime: sym.modified().ok(),
            }),
        }
    } else if ft.is_dir() {
        Some(EntryMeta {
            kind: EntryKind::Dir,
            size: None,
            mtime: sym.modified().ok(),
        })
    } else if ft.is_file() {
        Some(EntryMeta {
            kind: EntryKind::File,
            size: Some(sym.len()),
            mtime: sym.modified().ok(),
        })
    } else {
        Some(EntryMeta {
            kind: EntryKind::Other,
            size: None,
            mtime: sym.modified().ok(),
        })
    }
}

fn read_dir_entries(
    dir: &Path,
    show_hidden: bool,
    excluded_root: Option<&Path>,
) -> BTreeMap<String, EntryMeta> {
    let mut map = BTreeMap::new();
    let Ok(read) = fs::read_dir(dir) else {
        return map;
    };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if let Some(excluded) = excluded_root
            && path == excluded
        {
            continue;
        }
        if let Some(meta) = probe_entry(&path) {
            map.insert(name, meta);
        }
    }
    map
}

#[allow(clippy::too_many_arguments)]
fn walk_pair(
    left_dir: &Path,
    right_dir: &Path,
    rel_dir: &Path,
    exclude_from_left: Option<&Path>,
    exclude_from_right: Option<&Path>,
    options: ScanOptions,
    cancel: &Arc<AtomicBool>,
    visited: &mut usize,
    truncated: &mut bool,
    on_progress: &mut impl FnMut(usize),
) -> Result<Vec<CompareNode>, ScanError> {
    if cancel.load(AtomicOrdering::Relaxed) {
        return Err(ScanError::Cancelled);
    }

    let left_entries = if left_dir.is_dir() {
        read_dir_entries(left_dir, options.show_hidden, exclude_from_left)
    } else {
        BTreeMap::new()
    };
    let right_entries = if right_dir.is_dir() {
        read_dir_entries(right_dir, options.show_hidden, exclude_from_right)
    } else {
        BTreeMap::new()
    };

    let mut names: Vec<String> = left_entries
        .keys()
        .chain(right_entries.keys())
        .cloned()
        .collect();
    names.sort();
    names.dedup();

    let mut nodes = Vec::new();
    for name in names {
        if cancel.load(AtomicOrdering::Relaxed) {
            return Err(ScanError::Cancelled);
        }
        if *visited >= options.max_entries {
            *truncated = true;
            break;
        }
        *visited += 1;
        if (*visited).is_multiple_of(64) {
            on_progress(*visited);
        }

        let left_meta = left_entries.get(&name);
        let right_meta = right_entries.get(&name);
        let rel_path = if rel_dir.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            rel_dir.join(&name)
        };
        let left_path = left_dir.join(&name);
        let right_path = right_dir.join(&name);

        let kind_left = left_meta.map(|m| m.kind);
        let kind_right = right_meta.map(|m| m.kind);
        let mut children = Vec::new();

        let status = match (kind_left, kind_right) {
            (Some(EntryKind::Dir), Some(EntryKind::Dir)) => {
                children = walk_pair(
                    &left_path,
                    &right_path,
                    &rel_path,
                    exclude_from_left,
                    exclude_from_right,
                    options,
                    cancel,
                    visited,
                    truncated,
                    on_progress,
                )?;
                if children.iter().any(|c| c.status.is_diff()) {
                    CompareStatus::Different
                } else {
                    CompareStatus::Identical
                }
            }
            (Some(EntryKind::Dir), None) => {
                children = walk_pair(
                    &left_path,
                    &right_path,
                    &rel_path,
                    exclude_from_left,
                    exclude_from_right,
                    options,
                    cancel,
                    visited,
                    truncated,
                    on_progress,
                )?;
                CompareStatus::LeftOnly
            }
            (None, Some(EntryKind::Dir)) => {
                children = walk_pair(
                    &left_path,
                    &right_path,
                    &rel_path,
                    exclude_from_left,
                    exclude_from_right,
                    options,
                    cancel,
                    visited,
                    truncated,
                    on_progress,
                )?;
                CompareStatus::RightOnly
            }
            _ => classify_pair(
                left_meta.map(|m| (m.kind, m.size)),
                right_meta.map(|m| (m.kind, m.size)),
                &left_path,
                &right_path,
            ),
        };

        nodes.push(CompareNode {
            name,
            rel_path,
            kind_left,
            kind_right,
            size_left: left_meta.and_then(|m| m.size),
            size_right: right_meta.and_then(|m| m.size),
            mtime_left: left_meta.and_then(|m| m.mtime),
            mtime_right: right_meta.and_then(|m| m.mtime),
            status,
            children,
        });
    }

    sort_nodes(&mut nodes);
    Ok(nodes)
}

/// Sort nodes directories-first, then case-insensitively with exact-name
/// tie-breaking, matching `core::explorer::list_directory`.
fn sort_nodes(nodes: &mut [CompareNode]) {
    nodes.sort_by(|a, b| match (a.is_dir(), b.is_dir()) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => a
            .name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name)),
    });
}

fn classify_pair(
    left: Option<(EntryKind, Option<u64>)>,
    right: Option<(EntryKind, Option<u64>)>,
    left_path: &Path,
    right_path: &Path,
) -> CompareStatus {
    match (left, right) {
        (Some((EntryKind::BrokenSymlink, _)), _) | (_, Some((EntryKind::BrokenSymlink, _))) => {
            CompareStatus::Unreadable
        }
        (Some(_), None) => CompareStatus::LeftOnly,
        (None, Some(_)) => CompareStatus::RightOnly,
        (None, None) => CompareStatus::Unreadable,
        (Some((kl, sl)), Some((kr, sr))) => {
            if kl == EntryKind::Dir && kr == EntryKind::Dir {
                return CompareStatus::Identical;
            }
            if kl.is_file_like() && kr.is_file_like() {
                let exceeds_limit = sl.is_some_and(|s| s > MAX_OPEN_BYTES)
                    || sr.is_some_and(|s| s > MAX_OPEN_BYTES);
                if sl != sr {
                    return if exceeds_limit {
                        CompareStatus::TooLarge
                    } else {
                        CompareStatus::Different
                    };
                }
                let status = compare_files_streamed(left_path, right_path);
                if status == CompareStatus::Different && exceeds_limit {
                    return CompareStatus::TooLarge;
                }
                return status;
            }
            CompareStatus::TypeDiffers
        }
    }
}

fn compare_files_streamed(left_path: &Path, right_path: &Path) -> CompareStatus {
    let Ok(mut left_file) = File::open(left_path) else {
        return CompareStatus::Unreadable;
    };
    let Ok(mut right_file) = File::open(right_path) else {
        return CompareStatus::Unreadable;
    };
    let mut left_buf = vec![0u8; COMPARE_CHUNK_BYTES];
    let mut right_buf = vec![0u8; COMPARE_CHUNK_BYTES];
    loop {
        let Ok(n_left) = left_file.read(&mut left_buf) else {
            return CompareStatus::Unreadable;
        };
        let Ok(n_right) = right_file.read(&mut right_buf) else {
            return CompareStatus::Unreadable;
        };
        if n_left != n_right || left_buf[..n_left] != right_buf[..n_right] {
            return CompareStatus::Different;
        }
        if n_left == 0 {
            return CompareStatus::Identical;
        }
    }
}

/// On-demand classification when opening a file pair as UTF-8 text. Returns a
/// refined status if either side is oversized, binary (NUL / invalid UTF-8), or
/// unreadable.
pub fn classify_opened_pair(left_path: &Path, right_path: &Path) -> Result<(), CompareStatus> {
    for path in [left_path, right_path] {
        match fsutil::read_utf8_limited(path, MAX_OPEN_BYTES) {
            Ok(_) => {}
            Err(fsutil::ReadError::TooLarge { .. }) => return Err(CompareStatus::TooLarge),
            Err(fsutil::ReadError::NulByte) | Err(fsutil::ReadError::NotUtf8) => {
                return Err(CompareStatus::BinaryDiffers);
            }
            Err(_) => return Err(CompareStatus::Unreadable),
        }
    }
    Ok(())
}

/// Lightweight metadata-only check returning `false` as soon as either tree
/// has an added, removed, re-typed, resized, or mtime-changed entry compared
/// against `tree`. Reads no file contents.
pub fn folder_snapshot_matches(tree: &CompareTree, options: ScanOptions) -> bool {
    if !tree.left_root.is_dir() || !tree.right_root.is_dir() {
        return false;
    }
    let exclude_from_left = tree
        .right_root
        .starts_with(&tree.left_root)
        .then_some(tree.right_root.as_path());
    let exclude_from_right = tree
        .left_root
        .starts_with(&tree.right_root)
        .then_some(tree.left_root.as_path());
    let mut visited = 0usize;
    snapshot_dir_matches(
        &tree.left_root,
        &tree.right_root,
        &tree.nodes,
        exclude_from_left,
        exclude_from_right,
        options,
        &mut visited,
    )
}

fn snapshot_dir_matches(
    left_dir: &Path,
    right_dir: &Path,
    expected: &[CompareNode],
    exclude_from_left: Option<&Path>,
    exclude_from_right: Option<&Path>,
    options: ScanOptions,
    visited: &mut usize,
) -> bool {
    let left_entries = if left_dir.is_dir() {
        read_dir_entries(left_dir, options.show_hidden, exclude_from_left)
    } else {
        BTreeMap::new()
    };
    let right_entries = if right_dir.is_dir() {
        read_dir_entries(right_dir, options.show_hidden, exclude_from_right)
    } else {
        BTreeMap::new()
    };

    let mut names: Vec<String> = left_entries
        .keys()
        .chain(right_entries.keys())
        .cloned()
        .collect();
    names.sort();
    names.dedup();

    if names.len() != expected.len() {
        return *visited >= options.max_entries;
    }

    let mut by_name = BTreeMap::<&str, &CompareNode>::new();
    for node in expected {
        by_name.insert(node.name.as_str(), node);
    }

    for name in names {
        if *visited >= options.max_entries {
            return true;
        }
        *visited += 1;
        let Some(node) = by_name.get(name.as_str()).copied() else {
            return false;
        };
        let lm = left_entries.get(&name);
        let rm = right_entries.get(&name);
        if lm.map(|m| m.kind) != node.kind_left
            || rm.map(|m| m.kind) != node.kind_right
            || lm.and_then(|m| m.size) != node.size_left
            || rm.and_then(|m| m.size) != node.size_right
            || lm.and_then(|m| m.mtime) != node.mtime_left
            || rm.and_then(|m| m.mtime) != node.mtime_right
        {
            return false;
        }
        if matches!(
            (node.kind_left, node.kind_right),
            (Some(EntryKind::Dir), Some(EntryKind::Dir))
                | (Some(EntryKind::Dir), None)
                | (None, Some(EntryKind::Dir))
        ) && !snapshot_dir_matches(
            &left_dir.join(&name),
            &right_dir.join(&name),
            &node.children,
            exclude_from_left,
            exclude_from_right,
            options,
            visited,
        ) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::UNIX_EPOCH;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "based-folder-compare-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn find_node<'a>(nodes: &'a [CompareNode], rel: &str) -> Option<&'a CompareNode> {
        let target = Path::new(rel);
        for node in nodes {
            if node.rel_path == target {
                return Some(node);
            }
            if let Some(found) = find_node(&node.children, rel) {
                return Some(found);
            }
        }
        None
    }

    #[test]
    fn refuses_identical_roots() {
        let dir = temp_dir("identical-roots");
        let cancel = Arc::new(AtomicBool::new(false));
        let err = scan_folders(&dir, &dir, ScanOptions::default(), &cancel, |_| {}).unwrap_err();
        assert_eq!(err, ScanError::IdenticalRoots);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn classifies_statuses_rollup_and_hidden_filter() {
        let base = temp_dir("statuses");
        let left = base.join("left");
        let right = base.join("right");
        fs::create_dir_all(left.join("sub")).unwrap();
        fs::create_dir_all(right.join("sub")).unwrap();
        fs::create_dir_all(left.join("same_dir")).unwrap();
        fs::create_dir_all(right.join("same_dir")).unwrap();

        fs::write(left.join("same.txt"), "hello").unwrap();
        fs::write(right.join("same.txt"), "hello").unwrap();

        fs::write(left.join("same_dir/a.txt"), "x").unwrap();
        fs::write(right.join("same_dir/a.txt"), "x").unwrap();

        fs::write(left.join("diff_size.txt"), "short").unwrap();
        fs::write(right.join("diff_size.txt"), "longer text").unwrap();

        fs::write(left.join("diff_same_size.txt"), "abc").unwrap();
        fs::write(right.join("diff_same_size.txt"), "abd").unwrap();

        fs::write(left.join("only_left.txt"), "l").unwrap();
        fs::write(right.join("only_right.txt"), "r").unwrap();

        // File vs directory type mismatch.
        fs::write(left.join("mismatch"), "file").unwrap();
        fs::create_dir_all(right.join("mismatch")).unwrap();

        // Difference inside subfolder triggers roll-up.
        fs::write(left.join("sub/nested.txt"), "one").unwrap();
        fs::write(right.join("sub/nested.txt"), "two").unwrap();

        // Hidden file.
        fs::write(left.join(".hidden"), "secret").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let tree = scan_folders(&left, &right, ScanOptions::default(), &cancel, |_| {}).unwrap();

        assert!(!tree.truncated);
        assert!(find_node(&tree.nodes, ".hidden").is_none());
        assert_eq!(
            find_node(&tree.nodes, "same.txt").unwrap().status,
            CompareStatus::Identical
        );
        assert_eq!(
            find_node(&tree.nodes, "same_dir").unwrap().status,
            CompareStatus::Identical
        );
        assert_eq!(
            find_node(&tree.nodes, "diff_size.txt").unwrap().status,
            CompareStatus::Different
        );
        assert_eq!(
            find_node(&tree.nodes, "diff_same_size.txt").unwrap().status,
            CompareStatus::Different
        );
        assert_eq!(
            find_node(&tree.nodes, "only_left.txt").unwrap().status,
            CompareStatus::LeftOnly
        );
        assert_eq!(
            find_node(&tree.nodes, "only_right.txt").unwrap().status,
            CompareStatus::RightOnly
        );
        assert_eq!(
            find_node(&tree.nodes, "mismatch").unwrap().status,
            CompareStatus::TypeDiffers
        );
        assert_eq!(
            find_node(&tree.nodes, "sub").unwrap().status,
            CompareStatus::Different
        );
        assert_eq!(tree.counts.identical, 2);
        assert_eq!(tree.counts.different, 3);
        assert_eq!(tree.counts.left_only, 1);
        assert_eq!(tree.counts.right_only, 1);
        assert_eq!(tree.counts.type_differs, 1);

        // Hidden files appear when show_hidden is true.
        let tree_hidden = scan_folders(
            &left,
            &right,
            ScanOptions {
                show_hidden: true,
                ..ScanOptions::default()
            },
            &cancel,
            |_| {},
        )
        .unwrap();
        assert_eq!(
            find_node(&tree_hidden.nodes, ".hidden").unwrap().status,
            CompareStatus::LeftOnly
        );

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn symlink_rules_and_cycle_prevention() {
        let base = temp_dir("symlinks");
        let left = base.join("left");
        let right = base.join("right");
        fs::create_dir_all(&left).unwrap();
        fs::create_dir_all(&right).unwrap();

        // Symlink loop pointing to root itself must not recurse.
        symlink(&left, left.join("loop")).unwrap();

        // Broken symlink -> Unreadable.
        symlink(base.join("does-not-exist"), left.join("broken")).unwrap();

        // Symlink-to-dir vs real dir -> TypeDiffers.
        let ext_dir = base.join("ext_dir");
        fs::create_dir_all(&ext_dir).unwrap();
        symlink(&ext_dir, left.join("dir_link")).unwrap();
        fs::create_dir_all(right.join("dir_link")).unwrap();

        // Symlink-to-regular-file vs regular file -> byte comparison.
        let ext_file = base.join("ext.txt");
        fs::write(&ext_file, "same content").unwrap();
        symlink(&ext_file, left.join("file_link.txt")).unwrap();
        fs::write(right.join("file_link.txt"), "same content").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let tree = scan_folders(&left, &right, ScanOptions::default(), &cancel, |_| {}).unwrap();

        assert_eq!(
            find_node(&tree.nodes, "loop").unwrap().status,
            CompareStatus::LeftOnly
        );
        assert_eq!(
            find_node(&tree.nodes, "broken").unwrap().status,
            CompareStatus::Unreadable
        );
        assert_eq!(
            find_node(&tree.nodes, "dir_link").unwrap().status,
            CompareStatus::TypeDiffers
        );
        assert_eq!(
            find_node(&tree.nodes, "file_link.txt").unwrap().status,
            CompareStatus::Identical
        );

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn nested_roots_exclude_inner_root() {
        let outer = temp_dir("nested");
        let inner = outer.join("inner");
        fs::create_dir_all(&inner).unwrap();
        fs::write(outer.join("top.txt"), "outer").unwrap();
        fs::write(inner.join("top.txt"), "inner").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let tree = scan_folders(&outer, &inner, ScanOptions::default(), &cancel, |_| {}).unwrap();
        assert!(find_node(&tree.nodes, "inner").is_none());
        assert_eq!(
            find_node(&tree.nodes, "top.txt").unwrap().status,
            CompareStatus::Different
        );

        let _ = fs::remove_dir_all(outer);
    }

    #[test]
    fn respects_cancellation_and_truncation() {
        let base = temp_dir("cancel-trunc");
        let left = base.join("left");
        let right = base.join("right");
        fs::create_dir_all(&left).unwrap();
        fs::create_dir_all(&right).unwrap();
        for i in 0..5 {
            fs::write(left.join(format!("f{i}.txt")), "x").unwrap();
        }

        let cancelled = Arc::new(AtomicBool::new(true));
        assert_eq!(
            scan_folders(&left, &right, ScanOptions::default(), &cancelled, |_| {}).unwrap_err(),
            ScanError::Cancelled
        );

        let cancel = Arc::new(AtomicBool::new(false));
        let tree = scan_folders(
            &left,
            &right,
            ScanOptions {
                show_hidden: false,
                max_entries: 2,
            },
            &cancel,
            |_| {},
        )
        .unwrap();
        assert!(tree.truncated);
        assert_eq!(tree.nodes.len(), 2);

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn refresh_pair_and_swap_sides_update_rollups_and_counts() {
        let base = temp_dir("refresh-swap");
        let left = base.join("left");
        let right = base.join("right");
        fs::create_dir_all(left.join("sub")).unwrap();
        fs::create_dir_all(right.join("sub")).unwrap();
        fs::write(left.join("sub/note.txt"), "hello").unwrap();
        fs::write(right.join("sub/note.txt"), "world").unwrap();
        fs::write(left.join("only_l.txt"), "l").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut tree =
            scan_folders(&left, &right, ScanOptions::default(), &cancel, |_| {}).unwrap();
        assert_eq!(
            find_node(&tree.nodes, "sub").unwrap().status,
            CompareStatus::Different
        );
        assert_eq!(tree.counts.left_only, 1);
        assert_eq!(tree.counts.right_only, 0);

        // Make the nested file match and refresh just that pair.
        fs::write(right.join("sub/note.txt"), "hello").unwrap();
        assert!(tree.refresh_pair(Path::new("sub/note.txt")));
        assert_eq!(
            find_node(&tree.nodes, "sub/note.txt").unwrap().status,
            CompareStatus::Identical
        );
        assert_eq!(
            find_node(&tree.nodes, "sub").unwrap().status,
            CompareStatus::Identical
        );
        assert_eq!(tree.counts.different, 0);
        assert_eq!(tree.counts.identical, 1);

        // Swap sides flips roots, metadata, LeftOnly <-> RightOnly, and counts.
        let prev_left_root = tree.left_root.clone();
        let prev_right_root = tree.right_root.clone();
        tree.swap_sides();
        assert_eq!(tree.left_root, prev_right_root);
        assert_eq!(tree.right_root, prev_left_root);
        assert_eq!(
            find_node(&tree.nodes, "only_l.txt").unwrap().status,
            CompareStatus::RightOnly
        );
        assert_eq!(tree.counts.left_only, 0);
        assert_eq!(tree.counts.right_only, 1);

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn refresh_pair_rewalks_one_sided_folder_children() {
        let base = temp_dir("refresh-one-sided-dir");
        let left = base.join("left");
        let right = base.join("right");
        let only_dir = left.join("only_dir");
        fs::create_dir_all(&only_dir).unwrap();
        fs::create_dir_all(&right).unwrap();
        fs::write(only_dir.join("a.txt"), "a").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut tree =
            scan_folders(&left, &right, ScanOptions::default(), &cancel, |_| {}).unwrap();
        let node = find_node(&tree.nodes, "only_dir").unwrap();
        assert_eq!(node.status, CompareStatus::LeftOnly);
        assert_eq!(node.children.len(), 1);

        // Add a new child and remove the old one, then refresh just the folder node.
        fs::remove_file(only_dir.join("a.txt")).unwrap();
        fs::write(only_dir.join("b.txt"), "b").unwrap();
        fs::write(only_dir.join(".hidden"), "h").unwrap();
        assert!(tree.refresh_pair(Path::new("only_dir")));

        let node = find_node(&tree.nodes, "only_dir").unwrap();
        assert_eq!(node.status, CompareStatus::LeftOnly);
        let names: Vec<_> = node.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["b.txt"]);

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn classify_opened_pair_flags_binary_and_too_large() {
        let base = temp_dir("opened-pair");
        let text = base.join("a.txt");
        let bin = base.join("b.bin");
        let huge = base.join("huge.txt");
        fs::write(&text, "plain text").unwrap();
        fs::write(&bin, [0u8, 1, 2, 3]).unwrap();
        let f = File::create(&huge).unwrap();
        f.set_len(MAX_OPEN_BYTES + 1).unwrap();

        assert_eq!(classify_opened_pair(&text, &text), Ok(()));
        assert_eq!(
            classify_opened_pair(&text, &bin),
            Err(CompareStatus::BinaryDiffers)
        );
        assert_eq!(
            classify_opened_pair(&text, &huge),
            Err(CompareStatus::TooLarge)
        );

        let huge_same = base.join("huge_same.txt");
        let f2 = File::create(&huge_same).unwrap();
        f2.set_len(MAX_OPEN_BYTES + 1).unwrap();
        let huge_diff = base.join("huge_diff.txt");
        fs::write(&huge_diff, "X").unwrap();
        let f3 = fs::OpenOptions::new().write(true).open(&huge_diff).unwrap();
        f3.set_len(MAX_OPEN_BYTES + 1).unwrap();
        let huge_meta = Some((EntryKind::File, Some(MAX_OPEN_BYTES + 1)));
        let text_meta = Some((EntryKind::File, Some(10)));
        assert_eq!(
            classify_pair(huge_meta, text_meta, &huge, &text),
            CompareStatus::TooLarge
        );
        assert_eq!(
            classify_pair(huge_meta, huge_meta, &huge, &huge_same),
            CompareStatus::Identical
        );
        assert_eq!(
            classify_pair(huge_meta, huge_meta, &huge, &huge_diff),
            CompareStatus::TooLarge
        );

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn one_sided_folders_include_children_and_detect_snapshot_changes() {
        let root = temp_dir("one-sided-dir");
        let left = root.join("a");
        let right = root.join("b");
        fs::create_dir_all(left.join("extra_folder")).unwrap();
        fs::create_dir_all(right.join("other_folder")).unwrap();
        fs::write(left.join("extra_folder/another_file.txt"), "hello\n").unwrap();
        fs::write(right.join("other_folder/right_file.txt"), "world\n").unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let mut tree =
            scan_folders(&left, &right, ScanOptions::default(), &cancel, |_| {}).unwrap();

        let extra = find_node(&tree.nodes, "extra_folder").unwrap();
        assert_eq!(extra.status, CompareStatus::LeftOnly);
        assert_eq!(extra.children.len(), 1);
        assert_eq!(extra.children[0].name, "another_file.txt");
        assert_eq!(extra.children[0].status, CompareStatus::LeftOnly);

        let other = find_node(&tree.nodes, "other_folder").unwrap();
        assert_eq!(other.status, CompareStatus::RightOnly);
        assert_eq!(other.children.len(), 1);
        assert_eq!(other.children[0].name, "right_file.txt");
        assert_eq!(other.children[0].status, CompareStatus::RightOnly);

        assert!(folder_snapshot_matches(&tree, ScanOptions::default()));
        fs::write(left.join("extra_folder/second.txt"), "new\n").unwrap();
        assert!(!folder_snapshot_matches(&tree, ScanOptions::default()));

        tree.swap_sides();
        assert_eq!(
            find_node(&tree.nodes, "extra_folder/another_file.txt")
                .unwrap()
                .status,
            CompareStatus::RightOnly
        );
        assert_eq!(
            find_node(&tree.nodes, "other_folder/right_file.txt")
                .unwrap()
                .status,
            CompareStatus::LeftOnly
        );

        let _ = fs::remove_dir_all(root);
    }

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
    fn folder_snapshot_matches_detects_add_remove_and_content_change() {
        let base = temp_dir("snapshot");
        let left = base.join("left");
        let right = base.join("right");
        fs::create_dir_all(left.join("sub")).unwrap();
        fs::create_dir_all(right.join("sub")).unwrap();
        fs::write(left.join("a.txt"), "hello").unwrap();
        fs::write(right.join("a.txt"), "hello").unwrap();
        fs::write(left.join("sub/b.txt"), "nested").unwrap();
        fs::write(right.join("sub/b.txt"), "nested").unwrap();

        let opts = ScanOptions::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let tree = scan_folders(&left, &right, opts, &cancel, |_| {}).unwrap();
        assert!(folder_snapshot_matches(&tree, opts));

        // Adding a file invalidates the snapshot.
        let extra = right.join("extra.txt");
        fs::write(&extra, "new").unwrap();
        assert!(!folder_snapshot_matches(&tree, opts));
        fs::remove_file(&extra).unwrap();
        assert!(folder_snapshot_matches(&tree, opts));

        // Resizing a nested file invalidates the snapshot.
        fs::write(left.join("sub/b.txt"), "nested and longer").unwrap();
        assert!(!folder_snapshot_matches(&tree, opts));

        // Refreshing via fresh scan matches again.
        let tree2 = scan_folders(&left, &right, opts, &cancel, |_| {}).unwrap();
        assert!(folder_snapshot_matches(&tree2, opts));

        // Removing a file invalidates the snapshot.
        fs::remove_file(right.join("a.txt")).unwrap();
        assert!(!folder_snapshot_matches(&tree2, opts));

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn flatten_and_sort_flat_nodes_handles_one_sided_dirs_and_missing_values() {
        let base = temp_dir("flatten-sort");
        let left = base.join("left");
        let right = base.join("right");
        fs::create_dir_all(left.join("shared/sub")).unwrap();
        fs::create_dir_all(right.join("shared/sub")).unwrap();
        fs::create_dir_all(left.join("only_left/nested")).unwrap();
        fs::create_dir_all(right.join("empty_right")).unwrap();
        fs::create_dir_all(left.join("diff_type")).unwrap();
        fs::write(right.join("diff_type"), "file").unwrap();

        fs::write(left.join("root.txt"), "aa").unwrap();
        fs::write(right.join("root.txt"), "aa").unwrap();
        fs::write(left.join("shared/sub/diff.txt"), "longer text").unwrap();
        fs::write(right.join("shared/sub/diff.txt"), "short").unwrap();
        fs::write(left.join("only_left/nested/item.txt"), "x").unwrap();

        let opts = ScanOptions::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let tree = scan_folders(&left, &right, opts, &cancel, |_| {}).unwrap();

        let mut flat = Vec::new();
        flatten_compare_nodes(&tree.nodes, &mut flat);

        let rels: Vec<String> = flat
            .iter()
            .map(|n| n.rel_path.to_string_lossy().into_owned())
            .collect();
        // Shared folders omitted; one-sided non-empty folder flattened; empty one-sided folder
        // and TypeDiffers (dir vs file) kept.
        assert_eq!(rels.len(), 5);
        assert!(rels.contains(&"root.txt".to_string()));
        assert!(rels.contains(&"shared/sub/diff.txt".to_string()));
        assert!(rels.contains(&"only_left/nested/item.txt".to_string()));
        assert!(rels.contains(&"empty_right".to_string()));
        assert!(rels.contains(&"diff_type".to_string()));

        assert_eq!(node_location(Path::new("root.txt")), ".");
        assert_eq!(
            node_location(Path::new("shared/sub/diff.txt")),
            "shared/sub"
        );

        // Status ascending puts Different, LeftOnly, RightOnly, TypeDiffers, Identical.
        sort_flat_nodes(
            &mut flat,
            CompareSortColumn::Status,
            SortDirection::Ascending,
        );
        let statuses: Vec<CompareStatus> = flat.iter().map(|n| n.status).collect();
        assert_eq!(
            statuses,
            vec![
                CompareStatus::Different,
                CompareStatus::LeftOnly,
                CompareStatus::RightOnly,
                CompareStatus::TypeDiffers,
                CompareStatus::Identical,
            ]
        );

        // RightSize sorts present values before missing (None) in both directions.
        sort_flat_nodes(
            &mut flat,
            CompareSortColumn::RightSize,
            SortDirection::Descending,
        );
        assert_eq!(flat[0].rel_path, Path::new("shared/sub/diff.txt"));
        assert_eq!(flat[1].rel_path, Path::new("diff_type"));
        assert_eq!(flat[2].rel_path, Path::new("root.txt"));
        assert!(flat[3].size_right.is_none());
        assert!(flat[4].size_right.is_none());

        sort_flat_nodes(
            &mut flat,
            CompareSortColumn::RightSize,
            SortDirection::Ascending,
        );
        assert_eq!(flat[0].rel_path, Path::new("root.txt"));
        assert_eq!(flat[1].rel_path, Path::new("diff_type"));
        assert_eq!(flat[2].rel_path, Path::new("shared/sub/diff.txt"));
        assert!(flat[3].size_right.is_none());
        assert!(flat[4].size_right.is_none());

        let _ = fs::remove_dir_all(base);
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

    #[test]
    fn entry_summary_and_folder_count_formatting() {
        let file = build_entry_summary(EntryKind::File, Some(2048), false, None);
        assert_eq!(file.kind, EntrySummaryKind::File);
        assert_eq!(file.label, "File");
        assert!(file.detail_lines.iter().any(|l| l.contains("2.0 KiB")));
        assert!(file.detail_lines.iter().any(|l| l == "Type: Regular file"));
        assert!(!file.detail_lines.iter().any(|l| l.starts_with("Modified:")));
        assert!(!file.detail_lines.iter().any(|l| l.contains("16 MiB")));

        let large =
            build_entry_summary(EntryKind::SymlinkFile, Some(MAX_OPEN_BYTES + 1), true, None)
                .with_symlink_target("/tmp/real.bin");
        assert_eq!(large.kind, EntrySummaryKind::File);
        assert_eq!(
            large.detail_lines,
            vec![
                "Size: 16.0 MiB".to_string(),
                "Type: Symbolic link to file".to_string(),
                "Target: /tmp/real.bin".to_string(),
                String::new(),
                "Too large to display (16 MiB limit)".to_string(),
            ]
        );

        let binary = build_entry_summary(EntryKind::File, Some(512), false, None)
            .with_extra_note("Binary or non-UTF-8 file");
        assert_eq!(
            binary.detail_lines,
            vec![
                "Size: 512 B".to_string(),
                "Type: Regular file".to_string(),
                String::new(),
                "Binary or non-UTF-8 file".to_string(),
            ]
        );

        let counting = build_entry_summary(EntryKind::Dir, None, false, None);
        assert_eq!(counting.kind, EntrySummaryKind::Folder);
        assert_eq!(counting.label, "Folder");
        assert_eq!(counting.detail_lines, vec!["Counting…".to_string()]);

        assert_eq!(
            format_folder_count(&FolderCount {
                folders: 1,
                files: 1,
                truncated: false,
                unreadable: false,
            }),
            "1 folder, 1 file"
        );
        assert_eq!(
            format_folder_count(&FolderCount {
                folders: 0,
                files: 2,
                truncated: false,
                unreadable: false,
            }),
            "0 folders, 2 files"
        );
        assert_eq!(
            format_folder_count(&FolderCount {
                folders: 100,
                files: 49_900,
                truncated: true,
                unreadable: false,
            }),
            "50,000+ entries"
        );
        assert_eq!(
            format_folder_count(&FolderCount {
                unreadable: true,
                ..FolderCount::default()
            }),
            "Contents unavailable"
        );

        let broken = build_entry_summary(EntryKind::BrokenSymlink, None, false, None);
        assert_eq!(broken.kind, EntrySummaryKind::BrokenLink);
        assert_eq!(broken.label, "Broken link");

        let other = build_entry_summary(EntryKind::SymlinkDir, None, false, None);
        assert_eq!(other.kind, EntrySummaryKind::Other);
        assert_eq!(other.label, "Other");
    }

    #[test]
    fn count_folder_contents_includes_hidden_skips_dir_symlinks_and_truncates() {
        let base = temp_dir("folder-count");
        let root = base.join("root");
        let sub = root.join("sub");
        let ext = base.join("ext");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&ext).unwrap();
        fs::write(root.join("a.txt"), "a").unwrap();
        fs::write(root.join(".hidden"), "h").unwrap();
        fs::write(sub.join("b.txt"), "b").unwrap();
        fs::write(ext.join("outside.txt"), "x").unwrap();
        symlink(root.join("a.txt"), root.join("file_link")).unwrap();
        symlink(&ext, root.join("dir_link")).unwrap();
        symlink(base.join("missing"), root.join("broken_link")).unwrap();

        let cancel = AtomicBool::new(false);
        let count = count_folder_contents(&root, 100, &cancel).unwrap();
        assert_eq!(count.folders, 1);
        assert_eq!(count.files, 4); // a.txt, .hidden, sub/b.txt, file_link
        assert!(!count.truncated);
        assert!(!count.unreadable);

        let truncated = count_folder_contents(&root, 2, &cancel).unwrap();
        assert!(truncated.truncated);
        assert_eq!(truncated.total(), 2);

        let cancelled = AtomicBool::new(true);
        assert!(count_folder_contents(&root, 100, &cancelled).is_none());

        let missing = count_folder_contents(&base.join("does-not-exist"), 100, &cancel).unwrap();
        assert!(missing.unreadable);

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn side_action_matrix_and_labels() {
        let make = |kl, kr, status| CompareNode {
            name: "x".to_string(),
            rel_path: PathBuf::from("x"),
            kind_left: kl,
            kind_right: kr,
            size_left: None,
            size_right: None,
            mtime_left: None,
            mtime_right: None,
            status,
            children: Vec::new(),
        };

        assert_eq!(
            row_side_actions(&make(Some(EntryKind::File), None, CompareStatus::LeftOnly)),
            RowSideActions {
                left: Some(SideAction::DeleteFile),
                right: Some(SideAction::CopyToRight),
            }
        );
        assert_eq!(
            row_side_actions(&make(Some(EntryKind::Dir), None, CompareStatus::LeftOnly)),
            RowSideActions {
                left: Some(SideAction::DeleteFolder),
                right: Some(SideAction::CopyToRight),
            }
        );
        assert_eq!(
            row_side_actions(&make(None, Some(EntryKind::File), CompareStatus::RightOnly)),
            RowSideActions {
                left: Some(SideAction::CopyToLeft),
                right: Some(SideAction::DeleteFile),
            }
        );
        assert_eq!(
            row_side_actions(&make(None, Some(EntryKind::Dir), CompareStatus::RightOnly)),
            RowSideActions {
                left: Some(SideAction::CopyToLeft),
                right: Some(SideAction::DeleteFolder),
            }
        );
        assert_eq!(
            row_side_actions(&make(
                Some(EntryKind::File),
                Some(EntryKind::File),
                CompareStatus::TooLarge
            )),
            RowSideActions {
                left: Some(SideAction::OverwriteLeft),
                right: Some(SideAction::OverwriteRight),
            }
        );
        assert_eq!(
            row_side_actions(&make(
                Some(EntryKind::File),
                Some(EntryKind::Dir),
                CompareStatus::TypeDiffers
            )),
            RowSideActions {
                left: Some(SideAction::OverwriteLeft),
                right: Some(SideAction::OverwriteRight),
            }
        );
        assert_eq!(
            row_side_actions(&make(
                Some(EntryKind::Dir),
                Some(EntryKind::SymlinkDir),
                CompareStatus::TypeDiffers
            )),
            RowSideActions {
                left: None,
                right: None,
            }
        );
        assert_eq!(SideAction::CopyToRight.label(), "Copy to Right");
        assert_eq!(SideAction::CopyToLeft.label(), "Copy to Left");
        assert_eq!(SideAction::OverwriteRight.label(), "Overwrite Right Side");
        assert_eq!(SideAction::OverwriteLeft.label(), "Overwrite Left Side");
        assert_eq!(SideAction::DeleteFile.label(), "Delete File");
        assert_eq!(SideAction::DeleteFolder.label(), "Delete Folder");
    }
}
