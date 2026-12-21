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
        self.entries.push(TabEntry { id, path });
    }

    /// Remove a closed tab, clearing its canonical path ownership and clearing
    /// `active` if it was the active tab.
    pub fn remove(&mut self, id: TabId) -> Option<TabEntry> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        let entry = self.entries.remove(index);
        if let Some(ref p) = entry.path
            && self.by_path.get(p) == Some(&id)
        {
            self.by_path.remove(p);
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
}
