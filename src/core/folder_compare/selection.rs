//! GTK-free multi-selection state and batch copy planning for Folder Compare's
//! flat overview list.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{
    CompareNode, CompareSortColumn, CompareStatus, EntryKind, can_copy_left, can_copy_right,
    node_location,
};

/// Canonical selection, focus, and range-anchor state keyed by relative path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderCompareSelection {
    focused: Option<PathBuf>,
    anchor: Option<PathBuf>,
    selected: BTreeSet<PathBuf>,
}

impl FolderCompareSelection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn focused(&self) -> Option<&Path> {
        self.focused.as_deref()
    }

    #[cfg(test)]
    pub fn anchor(&self) -> Option<&Path> {
        self.anchor.as_deref()
    }

    pub fn selected(&self) -> &BTreeSet<PathBuf> {
        &self.selected
    }

    pub fn is_selected(&self, path: &Path) -> bool {
        self.selected.contains(path)
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    /// True when two or more rows are selected.
    #[cfg(test)]
    pub fn is_multi(&self) -> bool {
        self.selected.len() >= 2
    }

    /// Whether returning from a file/summary view should select the next
    /// `Different` file (true for 0 or 1 selected row; false for multi-select).
    pub fn should_select_next_diff(&self) -> bool {
        self.selected.len() <= 1
    }

    /// Plain primary click: select only `path`, move focus and anchor to it.
    pub fn select_only(&mut self, path: PathBuf) {
        self.selected.clear();
        self.selected.insert(path.clone());
        self.focused = Some(path.clone());
        self.anchor = Some(path);
    }

    /// Move focus to `path` without changing `selected` or `anchor`.
    pub fn set_focused(&mut self, path: Option<PathBuf>) {
        self.focused = path;
    }

    /// `Ctrl`-click: toggle `path`, move focus and anchor to it.
    pub fn ctrl_toggle(&mut self, path: PathBuf) {
        if !self.selected.remove(&path) {
            self.selected.insert(path.clone());
        }
        self.focused = Some(path.clone());
        self.anchor = Some(path);
    }

    /// `Shift`-click (or `Ctrl+Shift`-click when `additive` is true): select
    /// the inclusive range from the anchor to `target` in `visible`. The anchor
    /// remains at its previous row (or is initialized to `target` if unset).
    pub fn shift_range(&mut self, visible: &[PathBuf], target: &Path, additive: bool) {
        let Some(target_idx) = visible.iter().position(|p| p == target) else {
            return;
        };
        let anchor_idx = self
            .anchor
            .as_deref()
            .and_then(|a| visible.iter().position(|p| p == a))
            .unwrap_or(target_idx);
        let (start, end) = if anchor_idx <= target_idx {
            (anchor_idx, target_idx)
        } else {
            (target_idx, anchor_idx)
        };
        if !additive {
            self.selected.clear();
        }
        for path in &visible[start..=end] {
            self.selected.insert(path.clone());
        }
        if self.anchor.is_none() {
            self.anchor = Some(visible[anchor_idx].clone());
        }
        self.focused = Some(visible[target_idx].clone());
    }

    /// Plain `Up`/`Down` moves focus and selects only the newly focused row.
    /// `Shift+Up`/`Shift+Down` (`extend = true`) extends selection from anchor.
    pub fn move_focus(&mut self, visible: &[PathBuf], delta: isize, extend: bool) -> Option<usize> {
        if visible.is_empty() {
            return None;
        }
        let cur_idx = self
            .focused
            .as_deref()
            .and_then(|f| visible.iter().position(|p| p == f));
        let next_idx = match cur_idx {
            Some(i) => {
                let raw = i as isize + delta;
                raw.clamp(0, visible.len() as isize - 1) as usize
            }
            None => {
                if delta >= 0 {
                    0
                } else {
                    visible.len() - 1
                }
            }
        };
        let target = visible[next_idx].clone();
        if extend {
            self.shift_range(visible, &target, false);
        } else {
            self.select_only(target);
        }
        Some(next_idx)
    }

    /// `Space`: toggle the focused row without moving focus or anchor.
    pub fn toggle_focused(&mut self) {
        let Some(focused) = self.focused.clone() else {
            return;
        };
        if !self.selected.remove(&focused) {
            self.selected.insert(focused);
        }
    }

    /// `Ctrl+A`: select all rows currently visible under active filters.
    pub fn select_all_visible(&mut self, visible: &[PathBuf]) {
        self.selected.clear();
        for path in visible {
            self.selected.insert(path.clone());
        }
        if self.focused.is_none()
            && let Some(first) = visible.first()
        {
            self.focused = Some(first.clone());
        }
        if self.anchor.is_none()
            && let Some(focus) = self.focused.clone()
        {
            self.anchor = Some(focus);
        }
    }

    /// `Escape`: clear selection while keeping focus where it is.
    pub fn clear(&mut self) {
        self.selected.clear();
    }

    /// Replace selection with `paths`, placing focus and range anchor on
    /// `focus` when present in `paths` (or the first selected path otherwise).
    pub fn select_group(&mut self, paths: Vec<PathBuf>, focus: PathBuf) {
        if paths.is_empty() {
            return;
        }
        self.selected.clear();
        for path in paths {
            self.selected.insert(path);
        }
        if self.selected.contains(&focus) {
            self.focused = Some(focus.clone());
            self.anchor = Some(focus);
        } else if let Some(first) = self.selected.iter().next().cloned() {
            self.focused = Some(first.clone());
            self.anchor = Some(first);
        }
    }

    /// Right-clicking a row outside the selection selects only that row and
    /// moves focus/anchor to it. Right-clicking inside preserves selection.
    pub fn handle_secondary_click(&mut self, target: &Path) {
        if !self.selected.contains(target) {
            self.select_only(target.to_path_buf());
        }
    }

    /// Reconcile stored path identities against the ordered list of currently
    /// visible rows. Paths no longer visible (removed by refresh or hidden by
    /// filters) are dropped permanently.
    pub fn reconcile_visible(&mut self, visible: &[PathBuf]) {
        let vis_set: HashSet<&Path> = visible.iter().map(PathBuf::as_path).collect();
        self.selected.retain(|p| vis_set.contains(p.as_path()));
        if self
            .focused
            .as_deref()
            .is_some_and(|f| !vis_set.contains(f))
        {
            self.focused = None;
        }
        if self.anchor.as_deref().is_some_and(|a| !vis_set.contains(a)) {
            self.anchor = None;
        }
    }
}

/// True if `a` and `b` are equal or one is a path-component ancestor of the
/// other. Uses `Path::starts_with` so component boundaries are respected
/// (`foo` does not overlap `foobar`).
pub fn paths_overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Filter and deduplicate selected rows into a non-overlapping, direction-
/// eligible batch candidate list:
/// 1. Keep only rows in `selected` eligible for `to_right` (`can_copy_right` /
///    `can_copy_left`).
/// 2. Exclude candidates overlapping any path in `reserved`.
/// 3. Collapse same-direction containment: if an eligible selected folder
///    operation contains another eligible selected operation, keep only the
///    outer folder operation. If the outer row is ineligible, its eligible
///    descendants remain.
pub fn plan_batch_candidates<'a>(
    rows: &'a [CompareNode],
    selected: &BTreeSet<PathBuf>,
    to_right: bool,
    reserved: &HashSet<PathBuf>,
) -> Vec<&'a CompareNode> {
    let eligible: Vec<&'a CompareNode> = rows
        .iter()
        .filter(|node| {
            selected.contains(&node.rel_path)
                && if to_right {
                    can_copy_right(node)
                } else {
                    can_copy_left(node)
                }
                && !reserved
                    .iter()
                    .any(|res| paths_overlap(&node.rel_path, res))
        })
        .collect();

    let dir_ancestors: Vec<&Path> = eligible
        .iter()
        .filter(|node| node.is_dir())
        .map(|node| node.rel_path.as_path())
        .collect();

    let mut seen: HashSet<&Path> = HashSet::new();
    let mut out = Vec::new();
    for node in eligible {
        let rel = node.rel_path.as_path();
        if !seen.insert(rel) {
            continue;
        }
        let contained_by_outer = dir_ancestors
            .iter()
            .any(|anc| *anc != rel && rel.starts_with(anc));
        if !contained_by_outer {
            out.push(node);
        }
    }
    out
}

/// Format the batch copy/overwrite menu label for multiple operations.
pub fn batch_menu_label(to_right: bool, total: usize, overwrites: usize) -> String {
    let side = if to_right { "Right" } else { "Left" };
    if overwrites == 0 {
        format!("Copy {total} to {side}")
    } else if overwrites == total {
        format!("Overwrite {total} on the {side}…")
    } else {
        format!("Copy {total} to {side}…")
    }
}

/// Criterion used by Folder Compare's `Select Group` context-menu actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareGroupCriterion {
    Name,
    Type,
    Location,
    Status,
    LeftSize,
    LeftModified,
    RightSize,
    RightModified,
}

impl CompareGroupCriterion {
    /// Map a clicked table column to its corresponding group criterion.
    pub fn from_column(column: CompareSortColumn) -> Self {
        match column {
            CompareSortColumn::Name => Self::Name,
            CompareSortColumn::Location => Self::Location,
            CompareSortColumn::Status => Self::Status,
            CompareSortColumn::LeftSize => Self::LeftSize,
            CompareSortColumn::LeftModified => Self::LeftModified,
            CompareSortColumn::RightSize => Self::RightSize,
            CompareSortColumn::RightModified => Self::RightModified,
        }
    }
}

/// Group criteria in menu order (for the keyboard `Select Group` submenu).
pub const COMPARE_GROUP_CRITERIA_IN_ORDER: [CompareGroupCriterion; 8] = [
    CompareGroupCriterion::Name,
    CompareGroupCriterion::Type,
    CompareGroupCriterion::Location,
    CompareGroupCriterion::Status,
    CompareGroupCriterion::LeftSize,
    CompareGroupCriterion::LeftModified,
    CompareGroupCriterion::RightSize,
    CompareGroupCriterion::RightModified,
];

/// Display name for a criterion inside the keyboard `Select Group` submenu.
pub fn group_criterion_label(criterion: CompareGroupCriterion) -> &'static str {
    match criterion {
        CompareGroupCriterion::Name => "Name",
        CompareGroupCriterion::Type => "Type",
        CompareGroupCriterion::Location => "Location",
        CompareGroupCriterion::Status => "Status",
        CompareGroupCriterion::LeftSize => "Left Size",
        CompareGroupCriterion::LeftModified => "Left Date",
        CompareGroupCriterion::RightSize => "Right Size",
        CompareGroupCriterion::RightModified => "Right Date",
    }
}

/// Logical entry type used by [`CompareGroupCriterion::Type`]: case-insensitive
/// file extension for file-like entries, or entry kind for non-file entries.
/// `TypeDiffers` pairs and extensionless files have no groupable type key.
#[derive(Clone, Debug, PartialEq, Eq)]
enum EntryTypeKey {
    Extension(String),
    Folder,
    SymlinkDir,
    BrokenSymlink,
    Other,
}

fn entry_type_key(node: &CompareNode) -> Option<EntryTypeKey> {
    if node.status == CompareStatus::TypeDiffers {
        return None;
    }
    let kind = node.kind_left.or(node.kind_right)?;
    match kind {
        EntryKind::File | EntryKind::SymlinkFile => {
            let ext = Path::new(&node.name)
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| !e.is_empty())?;
            Some(EntryTypeKey::Extension(ext.to_ascii_lowercase()))
        }
        EntryKind::Dir => Some(EntryTypeKey::Folder),
        EntryKind::SymlinkDir => Some(EntryTypeKey::SymlinkDir),
        EntryKind::BrokenSymlink => Some(EntryTypeKey::BrokenSymlink),
        EntryKind::Other => Some(EntryTypeKey::Other),
    }
}

/// Candidate group selection derived from one criterion of a target row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupSelectionCandidate {
    pub criterion: CompareGroupCriterion,
    pub paths: Vec<PathBuf>,
}

impl GroupSelectionCandidate {
    /// Label for a pointer-triggered flat context-menu item.
    pub fn flat_menu_label(&self) -> String {
        format!("Select Group ({})", self.paths.len())
    }

    /// Label for an entry inside the keyboard-triggered `Select Group` submenu.
    pub fn submenu_item_label(&self) -> String {
        format!(
            "{} ({})",
            group_criterion_label(self.criterion),
            self.paths.len()
        )
    }
}

/// Find all rows in `rows` whose value for `criterion` matches `target`.
///
/// Returns `None` when `target` has no groupable value for `criterion`
/// (missing size or timestamp, extensionless file or type mismatch for `Type`),
/// when fewer than two rows match (unique value), or when the matching rows
/// are already identical to `current_selection`.
pub fn matching_group_paths(
    rows: &[CompareNode],
    target: &CompareNode,
    criterion: CompareGroupCriterion,
    current_selection: &BTreeSet<PathBuf>,
    date_key: impl Fn(SystemTime) -> Option<(i32, i32, i32)>,
) -> Option<GroupSelectionCandidate> {
    let paths: Vec<PathBuf> = match criterion {
        CompareGroupCriterion::Name => {
            let target_is_dir = target.is_dir();
            rows.iter()
                .filter(|n| n.is_dir() == target_is_dir && n.name == target.name)
                .map(|n| n.rel_path.clone())
                .collect()
        }
        CompareGroupCriterion::Type => {
            let target_type = entry_type_key(target)?;
            rows.iter()
                .filter(|n| entry_type_key(n).as_ref() == Some(&target_type))
                .map(|n| n.rel_path.clone())
                .collect()
        }
        CompareGroupCriterion::Location => {
            let target_loc = node_location(&target.rel_path);
            rows.iter()
                .filter(|n| node_location(&n.rel_path) == target_loc)
                .map(|n| n.rel_path.clone())
                .collect()
        }
        CompareGroupCriterion::Status => rows
            .iter()
            .filter(|n| n.status == target.status)
            .map(|n| n.rel_path.clone())
            .collect(),
        CompareGroupCriterion::LeftSize => {
            let target_size = target.size_left?;
            rows.iter()
                .filter(|n| n.size_left == Some(target_size))
                .map(|n| n.rel_path.clone())
                .collect()
        }
        CompareGroupCriterion::RightSize => {
            let target_size = target.size_right?;
            rows.iter()
                .filter(|n| n.size_right == Some(target_size))
                .map(|n| n.rel_path.clone())
                .collect()
        }
        CompareGroupCriterion::LeftModified => {
            let target_date = target.mtime_left.and_then(&date_key)?;
            rows.iter()
                .filter(|n| n.mtime_left.and_then(&date_key) == Some(target_date))
                .map(|n| n.rel_path.clone())
                .collect()
        }
        CompareGroupCriterion::RightModified => {
            let target_date = target.mtime_right.and_then(&date_key)?;
            rows.iter()
                .filter(|n| n.mtime_right.and_then(&date_key) == Some(target_date))
                .map(|n| n.rel_path.clone())
                .collect()
        }
    };

    if paths.len() < 2 {
        return None;
    }
    if current_selection.len() == paths.len() && paths.iter().all(|p| current_selection.contains(p))
    {
        return None;
    }
    Some(GroupSelectionCandidate { criterion, paths })
}

/// Collect all qualifying group candidates for `target` across every criterion
/// in menu order (used for the keyboard `Select Group` submenu).
pub fn matching_groups_for_row(
    rows: &[CompareNode],
    target: &CompareNode,
    current_selection: &BTreeSet<PathBuf>,
    date_key: impl Fn(SystemTime) -> Option<(i32, i32, i32)>,
) -> Vec<GroupSelectionCandidate> {
    COMPARE_GROUP_CRITERIA_IN_ORDER
        .into_iter()
        .filter_map(|crit| matching_group_paths(rows, target, crit, current_selection, &date_key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::folder_compare::{CompareStatus, EntryKind};

    fn pb(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn vis(items: &[&str]) -> Vec<PathBuf> {
        items.iter().map(|s| pb(s)).collect()
    }

    fn node(
        rel: &str,
        left: Option<EntryKind>,
        right: Option<EntryKind>,
        status: CompareStatus,
    ) -> CompareNode {
        CompareNode {
            name: Path::new(rel)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            rel_path: pb(rel),
            kind_left: left,
            kind_right: right,
            size_left: None,
            size_right: None,
            mtime_left: None,
            mtime_right: None,
            status,
            children: Vec::new(),
        }
    }

    #[test]
    fn selection_plain_ctrl_shift_space_clear_all() {
        let rows = vis(&["a", "b", "c", "d"]);
        let mut sel = FolderCompareSelection::new();

        sel.select_only(pb("b"));
        assert_eq!(sel.focused(), Some(Path::new("b")));
        assert_eq!(sel.anchor(), Some(Path::new("b")));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("b")]));
        assert!(!sel.is_multi());

        // Ctrl-toggle adds d and moves focus + anchor.
        sel.ctrl_toggle(pb("d"));
        assert!(sel.is_multi());
        assert_eq!(sel.focused(), Some(Path::new("d")));
        assert_eq!(sel.anchor(), Some(Path::new("d")));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("b"), pb("d")]));

        // Shift-range from anchor d to b replaces selection, keeps anchor at d.
        sel.shift_range(&rows, Path::new("b"), false);
        assert_eq!(sel.anchor(), Some(Path::new("d")));
        assert_eq!(sel.focused(), Some(Path::new("b")));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("b"), pb("c"), pb("d")]));

        // Ctrl+Shift-range adds a..b without clearing c, d.
        sel.ctrl_toggle(pb("a"));
        sel.shift_range(&rows, Path::new("b"), true);
        assert_eq!(
            sel.selected(),
            &BTreeSet::from([pb("a"), pb("b"), pb("c"), pb("d")])
        );

        // Space toggles focused row without moving focus/anchor.
        sel.toggle_focused();
        assert_eq!(sel.focused(), Some(Path::new("b")));
        assert!(!sel.is_selected(Path::new("b")));

        // Clear removes selection but keeps focus.
        sel.clear();
        assert!(sel.is_empty());
        assert_eq!(sel.focused(), Some(Path::new("b")));

        // Ctrl+A selects all visible.
        sel.select_all_visible(&rows);
        assert_eq!(sel.len(), 4);
    }

    #[test]
    fn move_focus_plain_and_shift() {
        let rows = vis(&["a", "b", "c", "d"]);
        let mut sel = FolderCompareSelection::new();
        sel.select_only(pb("b"));

        let idx = sel.move_focus(&rows, 1, true);
        assert_eq!(idx, Some(2));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("b"), pb("c")]));
        assert_eq!(sel.anchor(), Some(Path::new("b")));

        let idx = sel.move_focus(&rows, -1, false);
        assert_eq!(idx, Some(1));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("b")]));
        assert_eq!(sel.anchor(), Some(Path::new("b")));
    }

    #[test]
    fn reconcile_preserves_order_and_drops_hidden() {
        let mut sel = FolderCompareSelection::new();
        sel.select_all_visible(&vis(&["a", "b", "c"]));
        sel.set_focused(Some(pb("b")));

        // Reorder keeps everything.
        sel.reconcile_visible(&vis(&["c", "a", "b"]));
        assert_eq!(sel.len(), 3);
        assert_eq!(sel.focused(), Some(Path::new("b")));

        // Filter hides b: dropped permanently.
        sel.reconcile_visible(&vis(&["c", "a"]));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("a"), pb("c")]));
        assert_eq!(sel.focused(), None);

        // Re-showing b does not restore it.
        sel.reconcile_visible(&vis(&["a", "b", "c"]));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("a"), pb("c")]));
    }

    #[test]
    fn secondary_click_behavior() {
        let mut sel = FolderCompareSelection::new();
        sel.select_all_visible(&vis(&["a", "b", "c"]));
        // Inside selection: preserves.
        sel.handle_secondary_click(Path::new("b"));
        assert_eq!(sel.len(), 3);
        // Outside selection: replaces with clicked row.
        sel.handle_secondary_click(Path::new("z"));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("z")]));
        assert_eq!(sel.focused(), Some(Path::new("z")));
    }

    #[test]
    fn paths_overlap_uses_components() {
        assert!(paths_overlap(Path::new("dir"), Path::new("dir")));
        assert!(paths_overlap(Path::new("dir"), Path::new("dir/sub")));
        assert!(paths_overlap(Path::new("dir/sub"), Path::new("dir")));
        assert!(!paths_overlap(Path::new("dir"), Path::new("dir2")));
        assert!(!paths_overlap(Path::new("a/b"), Path::new("a/bc")));
    }

    #[test]
    fn plan_batch_filters_eligibility_containment_and_reserved() {
        let rows = vec![
            node("dir", Some(EntryKind::Dir), None, CompareStatus::LeftOnly),
            node(
                "dir/child.txt",
                Some(EntryKind::File),
                None,
                CompareStatus::LeftOnly,
            ),
            node(
                "right_only.txt",
                None,
                Some(EntryKind::File),
                CompareStatus::RightOnly,
            ),
            node(
                "same.txt",
                Some(EntryKind::File),
                Some(EntryKind::File),
                CompareStatus::Identical,
            ),
            node(
                "busy_dir/item.txt",
                Some(EntryKind::File),
                None,
                CompareStatus::LeftOnly,
            ),
            node(
                "busy_dir2/item.txt",
                Some(EntryKind::File),
                None,
                CompareStatus::LeftOnly,
            ),
        ];
        let selected: BTreeSet<PathBuf> = rows.iter().map(|r| r.rel_path.clone()).collect();
        let reserved: HashSet<PathBuf> = HashSet::from([pb("busy_dir")]);

        let to_right = plan_batch_candidates(&rows, &selected, true, &reserved);
        let right_paths: Vec<&Path> = to_right.iter().map(|n| n.rel_path.as_path()).collect();
        // dir contains dir/child.txt; busy_dir overlaps busy_dir/item.txt;
        // busy_dir2/item.txt does NOT overlap busy_dir; right_only and same are ineligible.
        assert_eq!(
            right_paths,
            vec![Path::new("dir"), Path::new("busy_dir2/item.txt")]
        );

        let to_left = plan_batch_candidates(&rows, &selected, false, &reserved);
        let left_paths: Vec<&Path> = to_left.iter().map(|n| n.rel_path.as_path()).collect();
        assert_eq!(left_paths, vec![Path::new("right_only.txt")]);
    }

    #[test]
    fn batch_menu_labels_match_spec() {
        assert_eq!(batch_menu_label(true, 2, 0), "Copy 2 to Right");
        assert_eq!(batch_menu_label(false, 3, 3), "Overwrite 3 on the Left…");
        assert_eq!(batch_menu_label(true, 3, 1), "Copy 3 to Right…");
    }

    #[test]
    fn select_group_replaces_selection_and_sets_focus_and_anchor() {
        let mut sel = FolderCompareSelection::new();
        sel.select_only(pb("other"));

        sel.select_group(vec![pb("a"), pb("b"), pb("c")], pb("b"));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("a"), pb("b"), pb("c")]));
        assert_eq!(sel.focused(), Some(Path::new("b")));
        assert_eq!(sel.anchor(), Some(Path::new("b")));

        // Focus not in group falls back to first selected path.
        sel.select_group(vec![pb("d"), pb("e")], pb("missing"));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("d"), pb("e")]));
        assert_eq!(sel.focused(), Some(Path::new("d")));
        assert_eq!(sel.anchor(), Some(Path::new("d")));

        // Empty group leaves existing selection untouched.
        sel.select_group(Vec::new(), pb("x"));
        assert_eq!(sel.selected(), &BTreeSet::from([pb("d"), pb("e")]));
    }

    #[test]
    fn matching_group_paths_covers_all_columns_and_guards() {
        use std::time::{Duration, UNIX_EPOCH};

        let day1_am = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let day1_pm = UNIX_EPOCH + Duration::from_secs(1_700_000_000 + 3_600);
        let day2 = UNIX_EPOCH + Duration::from_secs(1_700_000_000 + 86_400);
        let fake_date = |t: SystemTime| {
            let secs = t.duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some((2026, 12, (secs / 86_400) as i32))
        };

        let make = |rel: &str,
                    kl: Option<EntryKind>,
                    kr: Option<EntryKind>,
                    sl: Option<u64>,
                    sr: Option<u64>,
                    ml: Option<SystemTime>,
                    mr: Option<SystemTime>,
                    status: CompareStatus| CompareNode {
            name: Path::new(rel)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            rel_path: pb(rel),
            kind_left: kl,
            kind_right: kr,
            size_left: sl,
            size_right: sr,
            mtime_left: ml,
            mtime_right: mr,
            status,
            children: Vec::new(),
        };

        let rows = vec![
            make(
                "sub/mod.rs",
                Some(EntryKind::File),
                Some(EntryKind::File),
                Some(100),
                Some(200),
                Some(day1_am),
                Some(day2),
                CompareStatus::Different,
            ),
            make(
                "other/mod.rs",
                Some(EntryKind::File),
                None,
                Some(100),
                None,
                Some(day1_pm),
                None,
                CompareStatus::LeftOnly,
            ),
            make(
                "sub/LIB.RS",
                Some(EntryKind::SymlinkFile),
                None,
                Some(555),
                None,
                Some(day2),
                None,
                CompareStatus::LeftOnly,
            ),
            // Extensionless file should not produce a Type group.
            make(
                "root/Makefile",
                Some(EntryKind::File),
                None,
                Some(777),
                None,
                Some(day2),
                None,
                CompareStatus::LeftOnly,
            ),
            // Empty directory named "mod.rs" should not match file "mod.rs",
            // and should group by Type with other empty folders.
            make(
                "dir/mod.rs",
                Some(EntryKind::Dir),
                None,
                None,
                None,
                Some(day2),
                None,
                CompareStatus::LeftOnly,
            ),
            make(
                "dir/empty_two",
                Some(EntryKind::Dir),
                None,
                None,
                None,
                Some(day2),
                None,
                CompareStatus::LeftOnly,
            ),
            // TypeDiffers and BinaryDiffers share a red triangle symbol but
            // must stay distinct statuses.
            make(
                "err/type_item",
                Some(EntryKind::File),
                Some(EntryKind::Dir),
                Some(10),
                None,
                Some(day2),
                Some(day2),
                CompareStatus::TypeDiffers,
            ),
            make(
                "err/bin_item",
                Some(EntryKind::File),
                Some(EntryKind::File),
                Some(10),
                Some(200),
                Some(day2),
                Some(day2),
                CompareStatus::BinaryDiffers,
            ),
        ];

        let empty_sel = BTreeSet::new();

        // Name: matches both file "mod.rs" rows, not the directory "mod.rs".
        let name_group = matching_group_paths(
            &rows,
            &rows[0],
            CompareGroupCriterion::Name,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(name_group.paths, vec![pb("sub/mod.rs"), pb("other/mod.rs")]);
        assert_eq!(name_group.flat_menu_label(), "Select Group (2)");
        assert_eq!(name_group.submenu_item_label(), "Name (2)");

        // Unique name returns None.
        assert!(
            matching_group_paths(
                &rows,
                &rows[2],
                CompareGroupCriterion::Name,
                &empty_sel,
                fake_date
            )
            .is_none()
        );

        // Type: matches file-like entries case-insensitively by extension (.rs / .RS),
        // excluding empty dir "mod.rs"; matches empty folders together; skips
        // extensionless files and TypeDiffers.
        let type_rs = matching_group_paths(
            &rows,
            &rows[0],
            CompareGroupCriterion::Type,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(
            type_rs.paths,
            vec![pb("sub/mod.rs"), pb("other/mod.rs"), pb("sub/LIB.RS")]
        );
        assert_eq!(type_rs.submenu_item_label(), "Type (3)");

        let type_dir = matching_group_paths(
            &rows,
            &rows[4],
            CompareGroupCriterion::Type,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(type_dir.paths, vec![pb("dir/mod.rs"), pb("dir/empty_two")]);
        assert_eq!(type_dir.submenu_item_label(), "Type (2)");

        assert!(
            matching_group_paths(
                &rows,
                &rows[3],
                CompareGroupCriterion::Type,
                &empty_sel,
                fake_date
            )
            .is_none()
        );
        assert!(
            matching_group_paths(
                &rows,
                &rows[6],
                CompareGroupCriterion::Type,
                &empty_sel,
                fake_date
            )
            .is_none()
        );

        // Location: matches both rows inside "sub".
        let loc_group = matching_group_paths(
            &rows,
            &rows[0],
            CompareGroupCriterion::Location,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(loc_group.paths, vec![pb("sub/mod.rs"), pb("sub/LIB.RS")]);
        assert_eq!(loc_group.flat_menu_label(), "Select Group (2)");
        assert_eq!(loc_group.submenu_item_label(), "Location (2)");

        // Status: TypeDiffers does NOT match BinaryDiffers.
        assert!(
            matching_group_paths(
                &rows,
                &rows[6],
                CompareGroupCriterion::Status,
                &empty_sel,
                fake_date
            )
            .is_none()
        );
        // Status: LeftOnly matches 5 rows.
        let status_group = matching_group_paths(
            &rows,
            &rows[1],
            CompareGroupCriterion::Status,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(status_group.paths.len(), 5);
        assert_eq!(status_group.flat_menu_label(), "Select Group (5)");
        assert_eq!(status_group.submenu_item_label(), "Status (5)");

        // LeftSize: exact byte match (100), None ignored.
        let lsize = matching_group_paths(
            &rows,
            &rows[0],
            CompareGroupCriterion::LeftSize,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(lsize.paths, vec![pb("sub/mod.rs"), pb("other/mod.rs")]);
        assert_eq!(lsize.submenu_item_label(), "Left Size (2)");
        assert!(
            matching_group_paths(
                &rows,
                &rows[4],
                CompareGroupCriterion::LeftSize,
                &empty_sel,
                fake_date
            )
            .is_none()
        );

        // RightSize: None ignored (LeftOnly rows with missing right size must not group).
        assert!(
            matching_group_paths(
                &rows,
                &rows[1],
                CompareGroupCriterion::RightSize,
                &empty_sel,
                fake_date
            )
            .is_none()
        );
        let rsize = matching_group_paths(
            &rows,
            &rows[0],
            CompareGroupCriterion::RightSize,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(rsize.paths, vec![pb("sub/mod.rs"), pb("err/bin_item")]);
        assert_eq!(rsize.submenu_item_label(), "Right Size (2)");

        // LeftModified: same calendar day (day1_am + day1_pm) matches.
        let ldate = matching_group_paths(
            &rows,
            &rows[0],
            CompareGroupCriterion::LeftModified,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(ldate.paths, vec![pb("sub/mod.rs"), pb("other/mod.rs")]);
        assert_eq!(ldate.flat_menu_label(), "Select Group (2)");
        assert_eq!(ldate.submenu_item_label(), "Left Date (2)");

        // RightModified: missing timestamp ignored; day2 matches rows 0, 6, 7.
        assert!(
            matching_group_paths(
                &rows,
                &rows[1],
                CompareGroupCriterion::RightModified,
                &empty_sel,
                fake_date
            )
            .is_none()
        );
        let rdate = matching_group_paths(
            &rows,
            &rows[0],
            CompareGroupCriterion::RightModified,
            &empty_sel,
            fake_date,
        )
        .unwrap();
        assert_eq!(
            rdate.paths,
            vec![pb("sub/mod.rs"), pb("err/type_item"), pb("err/bin_item")]
        );
        assert_eq!(rdate.submenu_item_label(), "Right Date (3)");

        // Suppresses candidate when exact group is already selected.
        let already = BTreeSet::from([pb("sub/mod.rs"), pb("sub/LIB.RS")]);
        assert!(
            matching_group_paths(
                &rows,
                &rows[0],
                CompareGroupCriterion::Location,
                &already,
                fake_date
            )
            .is_none()
        );

        // Keyboard submenu helper lists qualifying criteria in menu order,
        // including Type and omitting unique or already-selected criteria.
        let all = matching_groups_for_row(&rows, &rows[0], &already, fake_date);
        let criteria: Vec<CompareGroupCriterion> = all.iter().map(|c| c.criterion).collect();
        assert_eq!(
            criteria,
            vec![
                CompareGroupCriterion::Name,
                CompareGroupCriterion::Type,
                CompareGroupCriterion::LeftSize,
                CompareGroupCriterion::LeftModified,
                CompareGroupCriterion::RightSize,
                CompareGroupCriterion::RightModified,
            ]
        );
    }
}
