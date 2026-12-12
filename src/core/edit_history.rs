//! Reversible editor edits, with a shared in-memory budget across open documents.

use std::collections::{HashMap, VecDeque};
use std::mem::size_of;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const HISTORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_GROUPS: usize = 4096;
const TYPING_PAUSE: Duration = Duration::from_millis(750);
const TYPING_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Selection {
    pub cursor: i32,
    pub anchor: i32,
}

impl Selection {
    fn caret(self) -> bool {
        self.cursor == self.anchor
    }
}

/// Offsets count Unicode scalar values, as GTK text iterators do. Each
/// offset is relative to the text immediately before this splice.
#[derive(Debug)]
pub struct Splice {
    pub offset: i32,
    pub removed: String,
    pub inserted: String,
}

impl Splice {
    pub fn text_bytes(&self) -> usize {
        self.removed.capacity() + self.inserted.capacity()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Undo,
    Redo,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Typing {
    Insert,
    Backspace,
    Delete,
}

#[derive(Debug)]
pub struct EditGroup {
    pub before: Selection,
    pub after: Selection,
    pub edits: Vec<Splice>,
}

impl EditGroup {
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + 3 * size_of::<usize>() // Rc reference counts and timeline entry
            + self.edits.capacity() * size_of::<Splice>()
            + self.edits.iter().map(Splice::text_bytes).sum::<usize>()
    }

    fn typing(&self) -> Option<Typing> {
        let [edit] = self.edits.as_slice() else {
            return None;
        };
        if !self.before.caret() || !self.after.caret() || edit.text_bytes() > TYPING_BYTES {
            return None;
        }
        let inserted = edit.inserted.chars().count() as i32;
        let removed = edit.removed.chars().count() as i32;
        match (removed, inserted) {
            (0, n)
                if n > 0
                    && edit.offset == self.before.cursor
                    && self.after.cursor == edit.offset + n =>
            {
                Some(Typing::Insert)
            }
            (n, 0) if n > 0 && self.after.cursor == edit.offset => {
                if self.before.cursor == edit.offset + n {
                    Some(Typing::Backspace)
                } else if self.before.cursor == edit.offset {
                    Some(Typing::Delete)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn is_typing_step(&self) -> bool {
        self.typing().is_some()
            && self.edits.iter().all(|edit| {
                let mut chars = edit.removed.chars().chain(edit.inserted.chars());
                chars
                    .next()
                    .is_some_and(|ch| !matches!(ch, '\n' | '\r' | '\u{2029}'))
                    && chars.next().is_none()
            })
    }

    fn merge(&mut self, next: &Self) -> bool {
        if self.after != next.before {
            return false;
        }
        let Some(kind) = self.typing().filter(|kind| Some(*kind) == next.typing()) else {
            return false;
        };
        let edit = &mut self.edits[0];
        let tail = &next.edits[0];
        match kind {
            Typing::Insert => edit.inserted.push_str(&tail.inserted),
            Typing::Delete => edit.removed.push_str(&tail.removed),
            Typing::Backspace => {
                edit.removed.insert_str(0, &tail.removed);
                edit.offset = tail.offset;
            }
        }
        self.after = next.after;
        true
    }
}

#[derive(Default)]
struct Timeline {
    groups: VecDeque<Rc<EditGroup>>,
    position: usize,
    bytes: usize,
    last_used: u64,
    typing_at: Option<Instant>,
}

impl Timeline {
    /// Trim the remote end of the undo chain, or the remote end of redo if
    /// the entire retained history is undone. Never leave a hole in either.
    fn prune(&mut self) {
        let removed = if self.position > 0 {
            self.position -= 1;
            self.groups.pop_front()
        } else {
            self.groups.pop_back()
        };
        if let Some(group) = removed {
            self.bytes -= group.bytes();
        }
    }
}

pub struct HistoryPool {
    documents: HashMap<u64, Timeline>,
    budget: usize,
    clock: u64,
}

impl Default for HistoryPool {
    fn default() -> Self {
        Self {
            documents: HashMap::new(),
            budget: HISTORY_BYTES,
            clock: 0,
        }
    }
}

impl HistoryPool {
    pub fn clear(&mut self, id: u64) {
        self.documents.remove(&id);
    }

    pub fn break_group(&mut self, id: u64) {
        if let Some(history) = self.documents.get_mut(&id) {
            history.typing_at = None;
        }
    }

    pub fn record(&mut self, id: u64, group: EditGroup, typing: bool, now: Instant) {
        if group.edits.is_empty() {
            return;
        }
        let group_bytes = group.bytes();
        if group_bytes > self.budget {
            self.clear(id);
            return;
        }
        self.clock += 1;
        let history = self.documents.entry(id).or_default();
        history.last_used = self.clock;
        while history.groups.len() > history.position {
            history.bytes -= history.groups.pop_back().unwrap().bytes();
        }
        let typing = typing && group.is_typing_step();
        let merge = typing
            && history
                .typing_at
                .is_some_and(|before| now.duration_since(before) <= TYPING_PAUSE);
        history.typing_at = typing.then_some(now);
        if merge && let Some(tail) = history.groups.back_mut().and_then(Rc::get_mut) {
            let previous = tail.bytes();
            if tail.merge(&group) {
                history.bytes = history.bytes - previous + tail.bytes();
                self.trim();
                return;
            }
        }
        history.bytes += group_bytes;
        history.groups.push_back(Rc::new(group));
        history.position += 1;
        if history.groups.len() > MAX_GROUPS {
            history.prune();
        }
        self.trim();
    }

    fn trim(&mut self) {
        let mut bytes = self
            .documents
            .values()
            .map(|history| history.bytes)
            .sum::<usize>();
        while bytes > self.budget {
            let Some(history) = self
                .documents
                .values_mut()
                .filter(|history| !history.groups.is_empty())
                .min_by_key(|history| history.last_used)
            else {
                break;
            };
            let target = history.bytes.saturating_sub(bytes - self.budget);
            let previous = history.bytes;
            while history.bytes > target {
                history.prune();
            }
            bytes -= previous - history.bytes;
            if history.groups.len() <= history.groups.capacity() / 4 {
                history.groups.shrink_to_fit();
            }
        }
    }

    pub fn availability(&self, id: u64) -> (bool, bool) {
        self.documents.get(&id).map_or((false, false), |history| {
            (
                history.position > 0,
                history.position < history.groups.len(),
            )
        })
    }

    pub fn step(&mut self, id: u64, direction: Direction) -> Option<Rc<EditGroup>> {
        let history = self.documents.get_mut(&id)?;
        let index = match direction {
            Direction::Undo => history.position.checked_sub(1)?,
            Direction::Redo => history.position,
        };
        let group = history.groups.get(index)?.clone();
        history.position = match direction {
            Direction::Undo => index,
            Direction::Redo => index + 1,
        };
        self.clock += 1;
        history.last_used = self.clock;
        history.typing_at = None;
        Some(group)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert(offset: i32, text: &str) -> EditGroup {
        let after = offset + text.chars().count() as i32;
        EditGroup {
            before: Selection {
                cursor: offset,
                anchor: offset,
            },
            after: Selection {
                cursor: after,
                anchor: after,
            },
            edits: vec![Splice {
                offset,
                removed: String::new(),
                inserted: text.into(),
            }],
        }
    }

    #[test]
    fn coalesces_adjacent_typing_but_honors_boundaries_and_the_redo_fork() {
        let mut pool = HistoryPool::default();
        let now = Instant::now();
        pool.record(1, insert(0, "é"), true, now);
        pool.record(1, insert(1, "猫"), true, now);
        pool.record(
            1,
            insert(2, "."),
            true,
            now + TYPING_PAUSE + Duration::from_millis(1),
        );
        assert_eq!(
            pool.step(1, Direction::Undo).unwrap().edits[0].inserted,
            "."
        );
        assert_eq!(
            pool.step(1, Direction::Undo).unwrap().edits[0].inserted,
            "é猫"
        );
        assert_eq!(pool.availability(1), (false, true));
        assert_eq!(
            pool.step(1, Direction::Redo).unwrap().edits[0].inserted,
            "é猫"
        );
        pool.record(1, insert(2, "!"), true, now);
        assert_eq!(pool.availability(1), (true, false));
        assert_eq!(
            pool.step(1, Direction::Undo).unwrap().edits[0].inserted,
            "!"
        );
    }

    #[test]
    fn shared_budget_prunes_inactive_history_without_creating_a_redo_gap() {
        let mut pool = HistoryPool {
            budget: 3 * insert(0, "a").bytes(),
            ..HistoryPool::default()
        };
        let now = Instant::now();
        pool.record(1, insert(0, "a"), false, now);
        pool.record(1, insert(1, "b"), false, now);
        pool.step(1, Direction::Undo).unwrap();
        pool.step(1, Direction::Undo).unwrap();
        pool.record(2, insert(0, "c"), false, now);
        pool.record(2, insert(1, "d"), false, now);
        assert_eq!(
            pool.step(1, Direction::Redo).unwrap().edits[0].inserted,
            "a"
        );
        assert!(pool.step(1, Direction::Redo).is_none());
        assert_eq!(
            pool.step(2, Direction::Undo).unwrap().edits[0].inserted,
            "d"
        );
        pool.clear(1);
        assert_eq!(pool.availability(1), (false, false));
        assert_eq!(pool.availability(2), (true, true));
    }

    #[test]
    fn typing_backspaces_are_replayed_from_the_leftmost_offset() {
        let mut pool = HistoryPool::default();
        let now = Instant::now();
        for (offset, removed) in [(2, "猫"), (1, "é")] {
            pool.record(
                1,
                EditGroup {
                    before: Selection {
                        cursor: offset + 1,
                        anchor: offset + 1,
                    },
                    after: Selection {
                        cursor: offset,
                        anchor: offset,
                    },
                    edits: vec![Splice {
                        offset,
                        removed: removed.into(),
                        inserted: String::new(),
                    }],
                },
                true,
                now,
            );
        }
        let group = pool.step(1, Direction::Undo).unwrap();
        assert_eq!(group.edits[0].offset, 1);
        assert_eq!(group.edits[0].removed, "é猫");
        assert_eq!(group.before.cursor, 3);
        assert_eq!(group.after.cursor, 1);
    }
}
