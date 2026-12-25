//! GTK-free multi-selection state and batch copy planning for Folder Compare's
//! flat overview list.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use super::{CompareNode, can_copy_left, can_copy_right};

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
}
