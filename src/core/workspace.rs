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
    #[cfg(test)]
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

    /// Synchronize the canonical path recorded for `id` after an external
    /// document replacement (open, reload, Save As, rename, or reset to untitled).
    pub fn sync_path(&mut self, id: TabId, new_path: Option<PathBuf>) {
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
        ws.sync_path(1, None);
        assert_eq!(ws.tab_for_path(&c), None);
    }
}
