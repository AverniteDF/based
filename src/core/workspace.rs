//! GTK-free tab workspace model tracking open tab membership, active selection
//! and canonical document-path uniqueness.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Stable identifier for an open tab.
pub type TabId = u64;

/// Metadata record for an open tab inside [`TabWorkspace`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabEntry {
    pub id: TabId,
    pub path: Option<PathBuf>,
    pub pair: Option<(PathBuf, PathBuf)>,
}

/// Normalize two canonical paths into an unordered pair key `{min, max}`.
pub fn canonical_pair_key(a: &Path, b: &Path) -> (PathBuf, PathBuf) {
    if a <= b {
        (a.to_path_buf(), b.to_path_buf())
    } else {
        (b.to_path_buf(), a.to_path_buf())
    }
}

/// Outcome of deciding how to handle opening a canonical document path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenPathDecision {
    /// The canonical path is already open in the active tab; reload it.
    ReloadActive(TabId),
    /// The canonical path is already open in another tab; focus that tab.
    FocusExisting(TabId),
    /// No tab currently owns the canonical path; open it in a new (or empty untitled) tab.
    OpenNew,
}

/// Tracks open tab IDs, active selection, and the invariant that a canonical
/// document path is open in at most one tab.
#[derive(Clone, Debug, Default)]
pub struct TabWorkspace {
    entries: Vec<TabEntry>,
    active: Option<TabId>,
    by_path: BTreeMap<PathBuf, TabId>,
    by_pair: BTreeMap<(PathBuf, PathBuf), TabId>,
}

impl TabWorkspace {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a newly created tab.
    pub fn insert(&mut self, id: TabId, path: Option<PathBuf>) {
        if let Some(ref p) = path {
            self.by_path.insert(p.clone(), id);
        }
        self.entries.push(TabEntry {
            id,
            path,
            pair: None,
        });
    }

    /// Reserve a new tab entry owning canonical `path`. If another tab already
    /// owns `path`, leaves the workspace unchanged and returns `Err(owner_id)`.
    pub fn try_insert_with_path(&mut self, id: TabId, path: PathBuf) -> Result<(), TabId> {
        if let Some(&owner) = self.by_path.get(&path) {
            return Err(owner);
        }
        self.by_path.insert(path.clone(), id);
        self.entries.push(TabEntry {
            id,
            path: Some(path),
            pair: None,
        });
        Ok(())
    }

    /// Reserve a new compare tab entry owning the unordered canonical pair
    /// `{left, right}`. If another tab already owns that pair, leaves the
    /// workspace unchanged and returns `Err(owner_id)`.
    pub fn try_insert_with_pair(
        &mut self,
        id: TabId,
        left: PathBuf,
        right: PathBuf,
    ) -> Result<(), TabId> {
        let key = canonical_pair_key(&left, &right);
        if let Some(&owner) = self.by_pair.get(&key) {
            return Err(owner);
        }
        self.by_pair.insert(key.clone(), id);
        self.entries.push(TabEntry {
            id,
            path: None,
            pair: Some(key),
        });
        Ok(())
    }

    /// Remove a closed tab, clearing its canonical path and pair ownership and
    /// clearing `active` if it was the active tab.
    pub fn remove(&mut self, id: TabId) -> Option<TabEntry> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        let entry = self.entries.remove(index);
        if let Some(ref p) = entry.path
            && self.by_path.get(p) == Some(&id)
        {
            self.by_path.remove(p);
        }
        if let Some(ref pair) = entry.pair
            && self.by_pair.get(pair) == Some(&id)
        {
            self.by_pair.remove(pair);
        }
        if self.active == Some(id) {
            self.active = None;
        }
        Some(entry)
    }

    /// Update the active tab ID.
    pub fn set_active(&mut self, id: Option<TabId>) {
        self.active = id;
    }

    /// Currently active tab ID, if any.
    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }

    /// Return the tab ID that currently owns `canonical`, if any.
    pub fn tab_for_path(&self, canonical: &Path) -> Option<TabId> {
        self.by_path.get(canonical).copied()
    }

    /// Return the compare tab ID that currently owns the unordered canonical
    /// pair `{a, b}`, if any.
    pub fn tab_for_pair(&self, a: &Path, b: &Path) -> Option<TabId> {
        let key = canonical_pair_key(a, b);
        self.by_pair.get(&key).copied()
    }

    /// Update the unordered canonical compare pair owned by `id`. If another
    /// tab already owns that pair, leaves the workspace unchanged and returns
    /// `Err(owner_id)`.
    pub fn set_pair(
        &mut self,
        id: TabId,
        new_pair: Option<(PathBuf, PathBuf)>,
    ) -> Result<(), TabId> {
        let normalized = new_pair.map(|(a, b)| canonical_pair_key(&a, &b));
        if let Some(ref key) = normalized
            && let Some(&owner) = self.by_pair.get(key)
            && owner != id
        {
            return Err(owner);
        }
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return Ok(());
        };
        if let Some(old) = entry.pair.take()
            && self.by_pair.get(&old) == Some(&id)
        {
            self.by_pair.remove(&old);
        }
        if let Some(ref key) = normalized {
            self.by_pair.insert(key.clone(), id);
        }
        entry.pair = normalized;
        Ok(())
    }

    /// Decide what opening `canonical` should do given the currently active tab.
    pub fn open_path_decision(&self, canonical: &Path) -> OpenPathDecision {
        match self.tab_for_path(canonical) {
            Some(existing) if self.active == Some(existing) => {
                OpenPathDecision::ReloadActive(existing)
            }
            Some(existing) => OpenPathDecision::FocusExisting(existing),
            None => OpenPathDecision::OpenNew,
        }
    }

    /// Update the canonical path recorded for `id`. If another tab already owns
    /// `new_path`, leaves the workspace unchanged and returns `Err(owner_id)`.
    pub fn set_path(&mut self, id: TabId, new_path: Option<PathBuf>) -> Result<(), TabId> {
        if let Some(ref path) = new_path
            && let Some(&owner) = self.by_path.get(path)
            && owner != id
        {
            return Err(owner);
        }
        self.sync_path(id, new_path);
        Ok(())
    }

    /// Atomically update the canonical paths for multiple tabs (such as when
    /// moving or renaming a directory). If any destination path is already
    /// owned by a tab outside this batch, or if two entries in the batch claim
    /// the same destination path, leaves the workspace unchanged and returns
    /// `Err(owner_id)`.
    pub fn set_paths(&mut self, updates: &[(TabId, Option<PathBuf>)]) -> Result<(), TabId> {
        let mut batch_ids = std::collections::BTreeSet::new();
        for &(id, _) in updates {
            batch_ids.insert(id);
        }
        let mut claimed = BTreeMap::<&Path, TabId>::new();
        for (id, new_path) in updates {
            let Some(path) = new_path.as_deref() else {
                continue;
            };
            if let Some(&first) = claimed.get(path) {
                return Err(first);
            }
            if let Some(&owner) = self.by_path.get(path)
                && !batch_ids.contains(&owner)
            {
                return Err(owner);
            }
            claimed.insert(path, *id);
        }
        // Remove all old paths owned by updated tabs before inserting new ones
        // so valid in-batch transfers (e.g. a->b and b->c) cannot collide.
        for &(id, _) in updates {
            let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
                continue;
            };
            if let Some(old) = entry.path.take()
                && self.by_path.get(&old) == Some(&id)
            {
                self.by_path.remove(&old);
            }
        }
        for (id, new_path) in updates {
            let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == *id) else {
                continue;
            };
            if let Some(path) = new_path {
                self.by_path.insert(path.clone(), *id);
            }
            entry.path = new_path.clone();
        }
        Ok(())
    }

    /// Synchronize the canonical path recorded for `id` after validation.
    fn sync_path(&mut self, id: TabId, new_path: Option<PathBuf>) {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return;
        };
        if let Some(old) = entry.path.take()
            && self.by_path.get(&old) == Some(&id)
        {
            self.by_path.remove(&old);
        }
        if let Some(ref path) = new_path {
            self.by_path.insert(path.clone(), id);
        }
        entry.path = new_path;
    }

    /// Number of open tabs.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True if no tabs are open.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Input flags describing a tab's current document, mode, and process state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabModeState {
    pub has_path: bool,
    pub is_scratchpad: bool,
    pub diff_active: bool,
    pub compare_active: bool,
    pub compare_review_active: bool,
    pub is_process: bool,
    pub process_running: bool,
    pub process_log_active: bool,
    pub markdown_eligible: bool,
    pub markdown_active: bool,
    pub read_only: bool,
    pub locked_read_only: bool,
}

/// Pure, GTK-free snapshot of the window actions enabled for a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabCapabilities {
    pub can_save: bool,
    pub can_save_as: bool,
    pub can_rename: bool,
    pub can_reload: bool,
    pub markdown_enabled: bool,
    pub markdown_active: bool,
    pub in_editor: bool,
    pub read_only_toggle_enabled: bool,
    pub edit_actions_enabled: bool,
    pub in_text_view: bool,
    pub search_editable: bool,
}

impl TabCapabilities {
    /// Derive all action enablement flags from `state` in one place.
    pub fn from_state(state: TabModeState) -> Self {
        let not_diff = !state.diff_active && !state.compare_active;
        let in_editor = !state.diff_active
            && !state.compare_active
            && !state.markdown_active
            && !state.process_log_active;
        let in_text_view = !state.diff_active && !state.compare_active && !state.markdown_active;
        Self {
            can_save: !state.is_process && !state.compare_active,
            can_save_as: not_diff && !state.process_running && !state.process_log_active,
            can_rename: not_diff && !state.is_scratchpad && !state.is_process,
            can_reload: not_diff && state.has_path && !state.is_scratchpad && !state.is_process,
            markdown_enabled: !state.compare_active && state.markdown_eligible,
            markdown_active: !state.compare_active
                && state.markdown_eligible
                && state.markdown_active,
            in_editor,
            read_only_toggle_enabled: in_editor && !state.locked_read_only,
            edit_actions_enabled: in_editor && !state.read_only,
            in_text_view,
            search_editable: in_text_view && !state.process_log_active && !state.read_only,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_membership_and_active_tab() {
        let mut ws = TabWorkspace::new();
        assert!(ws.is_empty());
        assert_eq!(ws.active_id(), None);

        ws.insert(1, None);
        ws.insert(2, Some(PathBuf::from("/notes/a.md")));
        assert_eq!(ws.len(), 2);

        ws.set_active(Some(2));
        assert_eq!(ws.active_id(), Some(2));

        // Removing a non-active tab leaves active intact.
        assert!(ws.remove(1).is_some());
        assert_eq!(ws.active_id(), Some(2));
        assert_eq!(ws.len(), 1);

        // Removing the active tab clears active and path ownership.
        assert!(ws.remove(2).is_some());
        assert_eq!(ws.active_id(), None);
        assert_eq!(ws.tab_for_path(Path::new("/notes/a.md")), None);
        assert!(ws.is_empty());
    }

    #[test]
    fn enforces_unique_canonical_path_and_open_decisions() {
        let mut ws = TabWorkspace::new();
        let a = PathBuf::from("/notes/a.md");
        let b = PathBuf::from("/notes/b.md");
        ws.insert(1, Some(a.clone()));
        ws.insert(2, Some(b.clone()));
        ws.set_active(Some(1));

        assert_eq!(ws.open_path_decision(&a), OpenPathDecision::ReloadActive(1));
        assert_eq!(
            ws.open_path_decision(&b),
            OpenPathDecision::FocusExisting(2)
        );
        assert_eq!(
            ws.open_path_decision(Path::new("/notes/c.md")),
            OpenPathDecision::OpenNew
        );

        // Cannot steal a path owned by another tab.
        assert_eq!(ws.set_path(2, Some(a.clone())), Err(1));
        assert_eq!(ws.tab_for_path(&a), Some(1));
        assert_eq!(ws.tab_for_path(&b), Some(2));

        // Re-assigning the same path to its own tab is a no-op success.
        assert_eq!(ws.set_path(1, Some(a.clone())), Ok(()));

        // Renaming frees the old path and claims the new one.
        let c = PathBuf::from("/notes/c.md");
        assert_eq!(ws.set_path(1, Some(c.clone())), Ok(()));
        assert_eq!(ws.tab_for_path(&a), None);
        assert_eq!(ws.tab_for_path(&c), Some(1));

        // Resetting to untitled clears path ownership.
        assert_eq!(ws.set_path(1, None), Ok(()));
        assert_eq!(ws.tab_for_path(&c), None);
    }

    #[test]
    fn batch_set_paths_is_atomic_and_handles_conflicts_and_transfers() {
        let mut ws = TabWorkspace::new();
        let a1 = PathBuf::from("/dir_a/one.md");
        let a2 = PathBuf::from("/dir_a/two.md");
        let b1 = PathBuf::from("/dir_b/one.md");
        let b2 = PathBuf::from("/dir_b/two.md");
        let outside = PathBuf::from("/other/keep.md");
        ws.insert(1, Some(a1.clone()));
        ws.insert(2, Some(a2.clone()));
        ws.insert(3, Some(outside.clone()));

        // Conflict with a tab outside the batch leaves every entry untouched.
        assert_eq!(
            ws.set_paths(&[(1, Some(b1.clone())), (2, Some(outside.clone()))]),
            Err(3)
        );
        assert_eq!(ws.tab_for_path(&a1), Some(1));
        assert_eq!(ws.tab_for_path(&a2), Some(2));
        assert_eq!(ws.tab_for_path(&b1), None);
        assert_eq!(ws.tab_for_path(&outside), Some(3));

        // Duplicate destination inside the batch leaves every entry untouched.
        assert_eq!(
            ws.set_paths(&[(1, Some(b1.clone())), (2, Some(b1.clone()))]),
            Err(1)
        );
        assert_eq!(ws.tab_for_path(&a1), Some(1));
        assert_eq!(ws.tab_for_path(&a2), Some(2));
        assert_eq!(ws.tab_for_path(&b1), None);

        // Normal multi-entry directory rename updates all tabs cleanly.
        assert_eq!(
            ws.set_paths(&[(1, Some(b1.clone())), (2, Some(b2.clone()))]),
            Ok(())
        );
        assert_eq!(ws.tab_for_path(&a1), None);
        assert_eq!(ws.tab_for_path(&a2), None);
        assert_eq!(ws.tab_for_path(&b1), Some(1));
        assert_eq!(ws.tab_for_path(&b2), Some(2));

        // In-batch transfer/swap succeeds without spurious self-conflict.
        assert_eq!(
            ws.set_paths(&[(1, Some(b2.clone())), (2, Some(b1.clone()))]),
            Ok(())
        );
        assert_eq!(ws.tab_for_path(&b1), Some(2));
        assert_eq!(ws.tab_for_path(&b2), Some(1));
    }

    #[test]
    fn capabilities_reflect_tab_modes() {
        let file = TabModeState {
            has_path: true,
            markdown_eligible: true,
            ..TabModeState::default()
        };
        let caps = TabCapabilities::from_state(file);
        assert!(caps.can_save);
        assert!(caps.can_save_as);
        assert!(caps.can_rename);
        assert!(caps.can_reload);
        assert!(caps.markdown_enabled);
        assert!(!caps.markdown_active);
        assert!(caps.in_editor);
        assert!(caps.read_only_toggle_enabled);
        assert!(caps.edit_actions_enabled);
        assert!(caps.in_text_view);
        assert!(caps.search_editable);

        let diff = TabCapabilities::from_state(TabModeState {
            diff_active: true,
            ..file
        });
        assert!(diff.can_save);
        assert!(!diff.can_save_as);
        assert!(!diff.can_rename);
        assert!(!diff.can_reload);
        assert!(!diff.in_editor);
        assert!(!diff.edit_actions_enabled);
        assert!(!diff.in_text_view);
        assert!(!diff.search_editable);

        let scratchpad = TabCapabilities::from_state(TabModeState {
            is_scratchpad: true,
            ..file
        });
        assert!(scratchpad.can_save);
        assert!(scratchpad.can_save_as);
        assert!(!scratchpad.can_rename);
        assert!(!scratchpad.can_reload);

        let running_process = TabCapabilities::from_state(TabModeState {
            is_process: true,
            process_running: true,
            read_only: true,
            locked_read_only: true,
            ..TabModeState::default()
        });
        assert!(!running_process.can_save);
        assert!(!running_process.can_save_as);
        assert!(!running_process.can_rename);
        assert!(!running_process.can_reload);
        assert!(!running_process.read_only_toggle_enabled);
        assert!(!running_process.edit_actions_enabled);
        assert!(!running_process.search_editable);

        let process_log = TabCapabilities::from_state(TabModeState {
            is_process: true,
            process_log_active: true,
            read_only: true,
            locked_read_only: true,
            ..TabModeState::default()
        });
        assert!(!process_log.can_save_as);
        assert!(!process_log.in_editor);
        assert!(process_log.in_text_view);
        assert!(!process_log.search_editable);

        let markdown = TabCapabilities::from_state(TabModeState {
            markdown_active: true,
            ..file
        });
        assert!(markdown.markdown_enabled);
        assert!(markdown.markdown_active);
        assert!(!markdown.in_editor);
        assert!(!markdown.in_text_view);
        assert!(!markdown.search_editable);

        let compare = TabCapabilities::from_state(TabModeState {
            compare_active: true,
            compare_review_active: true,
            ..file
        });
        assert!(!compare.can_save);
        assert!(!compare.can_save_as);
        assert!(!compare.can_rename);
        assert!(!compare.can_reload);
        assert!(!compare.markdown_enabled);
        assert!(!compare.markdown_active);
        assert!(!compare.in_editor);
        assert!(!compare.read_only_toggle_enabled);
        assert!(!compare.edit_actions_enabled);
        assert!(!compare.in_text_view);
        assert!(!compare.search_editable);
    }

    #[test]
    fn enforces_unique_unordered_compare_pairs_without_blocking_document_paths() {
        let mut ws = TabWorkspace::new();
        let a = PathBuf::from("/notes/a.md");
        let b = PathBuf::from("/notes/b.md");
        ws.insert(1, Some(a.clone()));
        ws.insert(2, None);

        assert_eq!(ws.set_pair(2, Some((b.clone(), a.clone()))), Ok(()));
        assert_eq!(ws.tab_for_pair(&a, &b), Some(2));
        assert_eq!(ws.tab_for_pair(&b, &a), Some(2));
        // Document path ownership remains completely independent.
        assert_eq!(ws.tab_for_path(&a), Some(1));
        assert_eq!(ws.tab_for_path(&b), None);

        // Another tab cannot claim the reversed pair.
        assert_eq!(ws.set_pair(1, Some((a.clone(), b.clone()))), Err(2));

        // Removing the compare tab frees the pair.
        ws.remove(2);
        assert_eq!(ws.tab_for_pair(&a, &b), None);
    }

    #[test]
    fn checked_insert_reservations_reject_duplicates_without_mutating_workspace() {
        let mut ws = TabWorkspace::new();
        let a = PathBuf::from("/notes/a.md");
        let b = PathBuf::from("/notes/b.md");

        assert_eq!(ws.try_insert_with_path(10, a.clone()), Ok(()));
        assert_eq!(ws.tab_for_path(&a), Some(10));
        assert_eq!(ws.len(), 1);

        // Duplicate path reservation fails without inserting an entry.
        assert_eq!(ws.try_insert_with_path(11, a.clone()), Err(10));
        assert_eq!(ws.tab_for_path(&a), Some(10));
        assert_eq!(ws.len(), 1);

        // Pair reservation is independent of single-file path ownership and
        // rejects reversed duplicates without mutating the workspace.
        assert_eq!(ws.try_insert_with_pair(12, a.clone(), b.clone()), Ok(()));
        assert_eq!(ws.tab_for_pair(&a, &b), Some(12));
        assert_eq!(ws.tab_for_pair(&b, &a), Some(12));
        assert_eq!(ws.len(), 2);

        assert_eq!(ws.try_insert_with_pair(13, b.clone(), a.clone()), Err(12));
        assert_eq!(ws.tab_for_pair(&a, &b), Some(12));
        assert_eq!(ws.len(), 2);

        // Removing frees ownership so a later reservation succeeds.
        assert!(ws.remove(10).is_some());
        assert_eq!(ws.try_insert_with_path(14, a.clone()), Ok(()));
        assert_eq!(ws.tab_for_path(&a), Some(14));

        assert!(ws.remove(12).is_some());
        assert_eq!(ws.try_insert_with_pair(15, b.clone(), a.clone()), Ok(()));
        assert_eq!(ws.tab_for_pair(&a, &b), Some(15));
    }
}
