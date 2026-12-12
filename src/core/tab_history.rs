//! Session-only, bounded tab-visit history for Back and Forward navigation.
//!
//! Records visits to tabs by their monotonic `u64` tab IDs. Closed tabs can be
//! pruned directly via [`TabHistory::remove`], while temporarily ineligible
//! tabs (such as tabs currently in Diff Mode) remain in the history and are
//! skipped dynamically by navigation queries.

/// Default maximum number of recorded tab visits kept in memory.
pub const DEFAULT_LIMIT: usize = 100;

/// Bounded, branching history of visited tab IDs.
#[derive(Debug, Clone)]
pub struct TabHistory {
    entries: Vec<u64>,
    cursor: Option<usize>,
    limit: usize,
}

impl Default for TabHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl TabHistory {
    /// Create an empty history with [`DEFAULT_LIMIT`].
    pub fn new() -> Self {
        Self::with_limit(DEFAULT_LIMIT)
    }

    /// Create an empty history bounded to at least one entry.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            cursor: None,
            limit: limit.max(1),
        }
    }

    /// The tab ID at the current history position, if any.
    pub fn current(&self) -> Option<u64> {
        self.cursor
            .and_then(|index| self.entries.get(index).copied())
    }

    /// Reset the history to at most a single current tab.
    pub fn reset(&mut self, active_tab_id: Option<u64>) {
        self.entries.clear();
        if let Some(id) = active_tab_id {
            self.entries.push(id);
            self.cursor = Some(0);
        } else {
            self.cursor = None;
        }
    }

    /// Record an ordinary visit to `tab_id`.
    ///
    /// Visiting the tab already at the current position is a no-op. Visiting a
    /// different tab discards any forward history after the current position
    /// and enforces the entry limit by dropping the oldest entries.
    pub fn visit(&mut self, tab_id: u64) {
        if self.current() == Some(tab_id) {
            return;
        }
        if let Some(index) = self.cursor {
            self.entries.truncate(index + 1);
        }
        self.entries.push(tab_id);
        if self.entries.len() > self.limit {
            let excess = self.entries.len() - self.limit;
            self.entries.drain(0..excess);
        }
        self.cursor = Some(self.entries.len() - 1);
    }

    /// Remove all visits to a closed tab and collapse any adjacent duplicates
    /// exposed by the removal.
    pub fn remove(&mut self, tab_id: u64) {
        let Some(cur) = self.cursor else {
            return;
        };
        let mut compacted = Vec::with_capacity(self.entries.len());
        let mut next_cursor: Option<usize> = None;

        for (index, &id) in self.entries.iter().enumerate() {
            if id == tab_id {
                if index == cur && !compacted.is_empty() {
                    next_cursor = Some(compacted.len() - 1);
                }
                continue;
            }
            if compacted.last() == Some(&id) {
                if index == cur {
                    next_cursor = Some(compacted.len() - 1);
                }
                continue;
            }
            compacted.push(id);
            if index == cur {
                next_cursor = Some(compacted.len() - 1);
            }
        }

        if next_cursor.is_none() && !compacted.is_empty() {
            next_cursor = Some(0);
        }
        self.entries = compacted;
        self.cursor = next_cursor;
    }

    /// Inspect the next eligible back target without changing the cursor.
    pub fn peek_back(&self, current_tab_id: u64, is_eligible: impl Fn(u64) -> bool) -> Option<u64> {
        self.find_back_index(current_tab_id, is_eligible)
            .map(|index| self.entries[index])
    }

    /// Inspect the next eligible forward target without changing the cursor.
    pub fn peek_forward(
        &self,
        current_tab_id: u64,
        is_eligible: impl Fn(u64) -> bool,
    ) -> Option<u64> {
        self.find_forward_index(current_tab_id, is_eligible)
            .map(|index| self.entries[index])
    }

    /// Step backward to the nearest eligible tab different from `current_tab_id`.
    pub fn go_back(
        &mut self,
        current_tab_id: u64,
        is_eligible: impl Fn(u64) -> bool,
    ) -> Option<u64> {
        let index = self.find_back_index(current_tab_id, is_eligible)?;
        self.cursor = Some(index);
        Some(self.entries[index])
    }

    /// Step forward to the nearest eligible tab different from `current_tab_id`.
    pub fn go_forward(
        &mut self,
        current_tab_id: u64,
        is_eligible: impl Fn(u64) -> bool,
    ) -> Option<u64> {
        let index = self.find_forward_index(current_tab_id, is_eligible)?;
        self.cursor = Some(index);
        Some(self.entries[index])
    }

    fn find_back_index(
        &self,
        current_tab_id: u64,
        is_eligible: impl Fn(u64) -> bool,
    ) -> Option<usize> {
        let cur = self.cursor?;
        (0..cur).rev().find(|&index| {
            let id = self.entries[index];
            id != current_tab_id && is_eligible(id)
        })
    }

    fn find_forward_index(
        &self,
        current_tab_id: u64,
        is_eligible: impl Fn(u64) -> bool,
    ) -> Option<usize> {
        let cur = self.cursor?;
        ((cur + 1)..self.entries.len()).find(|&index| {
            let id = self.entries[index];
            id != current_tab_id && is_eligible(id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_and_forward_retrace_visits_without_adding_entries() {
        let mut history = TabHistory::new();
        history.visit(1);
        history.visit(2);
        history.visit(3);

        assert_eq!(history.peek_back(3, |_| true), Some(2));
        assert_eq!(history.peek_forward(3, |_| true), None);

        assert_eq!(history.go_back(3, |_| true), Some(2));
        assert_eq!(history.go_back(2, |_| true), Some(1));
        assert_eq!(history.go_back(1, |_| true), None);

        assert_eq!(history.go_forward(1, |_| true), Some(2));
        assert_eq!(history.go_forward(2, |_| true), Some(3));
        assert_eq!(history.go_forward(3, |_| true), None);
    }

    #[test]
    fn visiting_current_tab_does_not_duplicate() {
        let mut history = TabHistory::new();
        history.visit(1);
        history.visit(1);
        history.visit(2);
        history.visit(2);

        assert_eq!(history.go_back(2, |_| true), Some(1));
        assert_eq!(history.go_back(1, |_| true), None);
    }

    #[test]
    fn branching_after_back_clears_forward_history() {
        let mut history = TabHistory::new();
        history.visit(1);
        history.visit(2);
        history.visit(3);

        assert_eq!(history.go_back(3, |_| true), Some(2));
        history.visit(4);

        assert_eq!(history.peek_forward(4, |_| true), None);
        assert_eq!(history.go_back(4, |_| true), Some(2));
        assert_eq!(history.go_back(2, |_| true), Some(1));
        assert_eq!(history.go_forward(1, |_| true), Some(2));
        assert_eq!(history.go_forward(2, |_| true), Some(4));
    }

    #[test]
    fn history_is_bounded() {
        let mut history = TabHistory::with_limit(3);
        for id in 1..=5 {
            history.visit(id);
        }

        assert_eq!(history.go_back(5, |_| true), Some(4));
        assert_eq!(history.go_back(4, |_| true), Some(3));
        assert_eq!(history.go_back(3, |_| true), None);
    }

    #[test]
    fn removing_closed_tab_skips_it_and_collapses_adjacent_duplicates() {
        let mut history = TabHistory::new();
        history.visit(1);
        history.visit(2);
        history.visit(1);
        history.visit(3);

        history.remove(2);

        assert_eq!(history.go_back(3, |_| true), Some(1));
        assert_eq!(history.go_back(1, |_| true), None);
        assert_eq!(history.go_forward(1, |_| true), Some(3));
    }

    #[test]
    fn removing_active_tab_works_regardless_of_selection_order() {
        // Order A: tab 2 is closed while active (between 1 and 3), then tab 3 is selected.
        let mut order_a = TabHistory::new();
        order_a.visit(1);
        order_a.visit(2);
        order_a.visit(3);
        assert_eq!(order_a.go_back(3, |_| true), Some(2));
        order_a.remove(2);
        order_a.visit(3);

        // Order B: tab 3 is selected first, then tab 2 is detached.
        let mut order_b = TabHistory::new();
        order_b.visit(1);
        order_b.visit(2);
        order_b.visit(3);
        assert_eq!(order_b.go_back(3, |_| true), Some(2));
        order_b.visit(3);
        order_b.remove(2);

        assert_eq!(order_a.current(), Some(3));
        assert_eq!(order_b.current(), Some(3));
        assert_eq!(order_a.go_back(3, |_| true), Some(1));
        assert_eq!(order_b.go_back(3, |_| true), Some(1));
    }

    #[test]
    fn skips_temporarily_ineligible_tabs_without_forgetting_them() {
        let mut history = TabHistory::new();
        history.visit(1);
        history.visit(2);
        history.visit(3);

        // Tab 2 is temporarily in Diff Mode.
        let eligible = |id| id != 2;
        assert_eq!(history.peek_back(3, eligible), Some(1));
        assert_eq!(history.go_back(3, eligible), Some(1));
        assert_eq!(history.go_forward(1, eligible), Some(3));

        // Once tab 2 leaves Diff Mode, it is navigable again.
        assert_eq!(history.go_back(3, |_| true), Some(2));
    }

    #[test]
    fn skips_entries_matching_current_tab_even_when_eligible() {
        let mut history = TabHistory::new();
        history.visit(1);
        history.visit(2);
        history.visit(1);

        // If tab 2 is temporarily in Diff Mode, going back from tab 1 must not
        // "navigate" to tab 1 itself.
        let eligible = |id| id != 2;
        assert_eq!(history.peek_back(1, eligible), None);
        assert_eq!(history.go_back(1, eligible), None);
    }

    #[test]
    fn reset_clears_history_to_single_active_tab() {
        let mut history = TabHistory::new();
        history.visit(1);
        history.visit(2);
        history.reset(Some(2));

        assert_eq!(history.current(), Some(2));
        assert_eq!(history.go_back(2, |_| true), None);
        assert_eq!(history.go_forward(2, |_| true), None);
    }
}
