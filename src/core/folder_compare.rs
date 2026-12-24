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
use crate::core::fsutil;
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
    if let Some(parent) = dst.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    copy_entry_recursive(&src, &dst)
}

static REPLACE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Stream `src_root/rel_path` to a sibling temporary file and atomically
/// rename it over `dst_root/rel_path`.
///
/// Refuses directories, broken symlinks, special files, and path traversal.
/// A failure while opening, writing, syncing, or renaming the temporary file
/// never touches or corrupts an existing destination.
pub fn replace_side_file(src_root: &Path, dst_root: &Path, rel_path: &Path) -> io::Result<()> {
    validate_rel_path(rel_path)?;
    let src = src_root.join(rel_path);
    let dst = dst_root.join(rel_path);

    let src_sym_meta = fs::symlink_metadata(&src)?;
    if src_sym_meta.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Only regular files can be replaced.",
        ));
    }
    let src_meta = fs::metadata(&src)?;
    if !src_meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Only regular files can be replaced.",
        ));
    }

    let existing_permissions = match fs::symlink_metadata(&dst) {
        Ok(meta) if meta.file_type().is_dir() => {
            return Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                "Cannot replace a folder with a file.",
            ));
        }
        Ok(_) => fs::metadata(&dst).ok().map(|meta| meta.permissions()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };

    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let mut src_file = File::open(&src)?;

    let mut opened = None;
    let mut last_error = None;
    for attempt in 0..4 {
        let nonce = REPLACE_TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp_path = parent.join(format!(".based-{}-{stamp}-{nonce}.tmp", std::process::id()));

        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        if let Some(permissions) = &existing_permissions {
            use std::os::unix::fs::PermissionsExt;
            options.mode(permissions.mode() & 0o777);
        }
        match options.open(&temp_path) {
            Ok(file) => {
                opened = Some((temp_path, file));
                break;
            }
            Err(err) => {
                let retry = matches!(
                    err.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::Interrupted
                ) && attempt < 3;
                last_error = Some(err);
                if retry {
                    continue;
                }
                break;
            }
        }
    }

    let Some((temp_path, mut temp_file)) = opened else {
        return Err(last_error.unwrap_or_else(|| io::Error::other("Could not create temp file.")));
    };

    let copy_result = io::copy(&mut src_file, &mut temp_file).and_then(|_| temp_file.sync_all());
    if let Err(err) = copy_result {
        drop(temp_file);
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }

    if let Some(permissions) = &existing_permissions {
        let _ = temp_file.set_permissions(permissions.clone());
    }
    drop(temp_file);

    match fs::rename(&temp_path, &dst) {
        Ok(()) => {
            fsutil::sync_parent_dir(parent);
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&temp_path);
            Err(err)
        }
    }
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

#[derive(Clone, Debug)]
struct EntryMeta {
    kind: EntryKind,
    size: Option<u64>,
    mtime: Option<SystemTime>,
}

fn probe_entry(path: &Path) -> Option<EntryMeta> {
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
    fn replace_side_file_replaces_existing_and_validates_inputs() {
        let base = temp_dir("replace_side_file");
        let left = base.join("left");
        let right = base.join("right");
        fs::create_dir_all(left.join("sub")).unwrap();
        fs::create_dir_all(right.join("sub")).unwrap();

        // Replaces an existing file with new contents.
        fs::write(left.join("a.txt"), "new content").unwrap();
        fs::write(right.join("a.txt"), "old content").unwrap();
        replace_side_file(&left, &right, Path::new("a.txt")).unwrap();
        assert_eq!(
            fs::read_to_string(right.join("a.txt")).unwrap(),
            "new content"
        );

        // Streams a file larger than MAX_OPEN_BYTES (16 MiB).
        let big_size = MAX_OPEN_BYTES + 4096;
        let big_data = vec![b'x'; big_size as usize];
        fs::write(left.join("big.bin"), &big_data).unwrap();
        fs::write(right.join("big.bin"), b"small").unwrap();
        replace_side_file(&left, &right, Path::new("big.bin")).unwrap();
        assert_eq!(fs::metadata(right.join("big.bin")).unwrap().len(), big_size);

        // Refuses path traversal and empty paths.
        assert!(replace_side_file(&left, &right, Path::new("")).is_err());
        assert!(replace_side_file(&left, &right, Path::new("../outside")).is_err());
        assert!(replace_side_file(&left, &right, Path::new("/etc/passwd")).is_err());

        // Refuses source directories and leaves existing destination untouched.
        fs::write(right.join("sub"), "keep me").ok();
        let dir_err = replace_side_file(&left, &right, Path::new("sub")).unwrap_err();
        assert_eq!(dir_err.kind(), io::ErrorKind::InvalidInput);

        // Refuses replacing a destination directory with a file.
        fs::write(left.join("clash"), "file").unwrap();
        fs::create_dir_all(right.join("clash")).unwrap();
        let clash_err = replace_side_file(&left, &right, Path::new("clash")).unwrap_err();
        assert_eq!(clash_err.kind(), io::ErrorKind::IsADirectory);
        assert!(right.join("clash").is_dir());

        // Missing source leaves destination untouched.
        fs::write(right.join("only_dst.txt"), "original").unwrap();
        assert!(replace_side_file(&left, &right, Path::new("only_dst.txt")).is_err());
        assert_eq!(
            fs::read_to_string(right.join("only_dst.txt")).unwrap(),
            "original"
        );

        let _ = fs::remove_dir_all(base);
    }
}
