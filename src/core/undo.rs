//! Bounded in-memory undo for accepted hunks.
//!
//! Entries are bounded by retained bytes. The newest entry is always kept.

use std::collections::VecDeque;

#[derive(Debug)]
pub struct UndoStack<T = String> {
    entries: VecDeque<T>,
    max_bytes: usize,
    bytes: usize,
    size: fn(&T) -> usize,
}

impl<T> UndoStack<T> {
    /// A stack limited to `max_bytes` of retained data.
    /// The newest entry is always kept, even when it alone exceeds the
    /// byte budget.
    pub fn new(max_bytes: usize, size: fn(&T) -> usize) -> Self {
        Self {
            entries: VecDeque::new(),
            max_bytes,
            bytes: 0,
            size,
        }
    }

    pub fn push(&mut self, entry: T) {
        let size = (self.size)(&entry);
        while self.bytes.saturating_add(size) > self.max_bytes {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= (self.size)(&old);
        }
        self.entries.push_back(entry);
        self.bytes = self.bytes.saturating_add(size);
    }

    pub fn peek(&self) -> Option<&T> {
        self.entries.back()
    }

    pub fn pop(&mut self) -> Option<T> {
        let entry = self.entries.pop_back()?;
        self.bytes -= (self.size)(&entry);
        Some(entry)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_is_lifo() {
        let mut stack = UndoStack::<String>::new(usize::MAX, |value| value.len());
        stack.push("one".into());
        stack.push("two".into());
        assert_eq!(stack.peek().map(String::as_str), Some("two"));
        assert_eq!(stack.pop().as_deref(), Some("two"));
        assert_eq!(stack.pop().as_deref(), Some("one"));
        assert_eq!(stack.pop(), None);
    }

    #[test]
    fn undo_is_bounded_by_total_bytes() {
        let mut stack = UndoStack::<String>::new(5, |value| value.len());
        stack.push("aa".into());
        stack.push("bb".into());
        stack.push("ccc".into());
        assert_eq!(stack.len(), 2);
        assert_eq!(stack.pop().as_deref(), Some("ccc"));
        assert_eq!(stack.pop().as_deref(), Some("bb"));
    }

    #[test]
    fn an_oversized_entry_is_kept_as_the_only_entry() {
        let mut stack = UndoStack::<String>::new(2, |value| value.len());
        stack.push("long".into());
        assert_eq!(stack.len(), 1);
        assert_eq!(stack.pop().as_deref(), Some("long"));
    }

    #[test]
    fn popping_frees_byte_budget_for_the_next_entry() {
        let mut stack = UndoStack::<String>::new(4, |value| value.len());
        stack.push("aa".into());
        stack.push("bb".into());
        assert_eq!(stack.pop().as_deref(), Some("bb"));
        stack.push("cc".into());
        assert_eq!(stack.len(), 2);
        assert_eq!(stack.pop().as_deref(), Some("cc"));
        assert_eq!(stack.pop().as_deref(), Some("aa"));
    }
}
