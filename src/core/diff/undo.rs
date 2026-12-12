//! Exact inverse for a diff update, including any change in hunk grouping.

use std::mem::size_of;
use std::ops::Range;

use super::{DiffResult, Hunk, InlineSpan};

#[derive(Debug)]
pub(crate) struct DiffUndo {
    hunks: ListUndo<Hunk>,
    baseline_inline: ListUndo<InlineSpan>,
    live_inline: ListUndo<InlineSpan>,
    line_delta: isize,
}

impl DiffUndo {
    pub(crate) fn between(before: DiffResult, after: &DiffResult, line_delta: isize) -> Self {
        Self {
            hunks: ListUndo::between(before.hunks, &after.hunks, |old, new| {
                old.old_start.checked_add_signed(line_delta) == Some(new.old_start)
                    && old.old_len == new.old_len
                    && old.new_start == new.new_start
                    && old.new_len == new.new_len
            }),
            baseline_inline: ListUndo::between(
                before.baseline_inline,
                &after.baseline_inline,
                |old, new| {
                    old.line.checked_add_signed(line_delta) == Some(new.line)
                        && old.start == new.start
                        && old.end == new.end
                },
            ),
            live_inline: ListUndo::between(before.live_inline, &after.live_inline, |old, new| {
                old == new
            }),
            line_delta,
        }
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.hunks.heap_bytes() + self.baseline_inline.heap_bytes() + self.live_inline.heap_bytes()
    }

    pub(crate) fn restore(self, diff: &mut DiffResult) {
        let hunks = self.hunks.restore(&mut diff.hunks);
        let baseline_inline = self.baseline_inline.restore(&mut diff.baseline_inline);
        self.live_inline.restore(&mut diff.live_inline);
        if self.line_delta != 0 {
            for hunk in hunks {
                hunk.old_start = hunk.old_start.checked_add_signed(-self.line_delta).unwrap();
            }
            for span in baseline_inline {
                span.line = span.line.checked_add_signed(-self.line_delta).unwrap();
            }
        }
    }
}

/// Keep the old middle of a vector. The common prefix is untouched, and the
/// common suffix can be restored by shifting its baseline line coordinates.
/// If a re-diff changes the entire vector, the middle is the full old vector.
#[derive(Debug)]
struct ListUndo<T> {
    replace: Range<usize>,
    previous: Box<[T]>,
}

impl<T: Copy + Eq> ListUndo<T> {
    fn between(before: Vec<T>, after: &[T], same_suffix: impl Fn(&T, &T) -> bool) -> Self {
        let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        let suffix = before[prefix..]
            .iter()
            .rev()
            .zip(after[prefix..].iter().rev())
            .take_while(|(a, b)| same_suffix(a, b))
            .count();
        let previous = if prefix == 0 && suffix == 0 {
            before.into_boxed_slice()
        } else {
            before[prefix..before.len() - suffix].into()
        };
        Self {
            replace: prefix..after.len() - suffix,
            previous,
        }
    }

    fn restore(self, current: &mut Vec<T>) -> &mut [T] {
        let suffix_start = self.replace.start + self.previous.len();
        current.splice(self.replace, self.previous.into_vec());
        &mut current[suffix_start..]
    }

    fn heap_bytes(&self) -> usize {
        self.previous.len() * size_of::<T>()
    }
}
