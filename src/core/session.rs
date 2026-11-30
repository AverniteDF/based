//! Diff Mode session state, free of any toolkit types.
//!
//! A session holds the baseline (`S`), the live text (`D`), the current diff,
//! the focused hunk, inspection state and the undo stack. Accept and undo
//! update the baseline, re-diff and move the focus. Accepts stay in memory; the window writes the accepted
//! baseline to the snapshot store only when the user confirms.

use std::ops::Range;

use super::diff::{self, DiffResult, DiffUndo, Hunk, LineIndex};
use super::inline::{self, InlineChange};
use super::undo::UndoStack;

/// Bound retained review edits and diff data, independently of editor history.
const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub struct DiffSession {
    baseline: String,
    live: String,
    baseline_lines: LineIndex,
    live_lines: LineIndex,
    baseline_edit: Option<LineEdit>,
    diff: DiffResult,
    focus: Option<usize>,
    inspecting: bool,
    inspection_region: Option<Hunk>,
    inline_changes: Vec<InlineChange>,
    inline_revision: Option<u64>,
    inline_focus: Option<usize>,
    remembered_inline: Option<InlineChange>,
    undo: UndoStack<ReviewUndo>,
    accepted_hunks: usize,
    original_baseline: String,
    content_revision: u64,
}

#[derive(Debug)]
struct ReviewUndo {
    baseline: BaselineUndo,
    diff: DiffUndo,
    focus: Option<usize>,
    inspection_region: Option<Hunk>,
    accepted_hunks: usize,
    inline_focus: Option<usize>,
    edit: LineEdit,
}

#[derive(Debug)]
struct BaselineUndo {
    replace: Range<usize>,
    previous: Box<str>,
}

impl BaselineUndo {
    fn new(before: String, removed: Range<usize>, after_len: usize) -> Self {
        let inserted_len = after_len - (before.len() - removed.len());
        let replace = removed.start..removed.start + inserted_len;
        let previous = if removed == (0..before.len()) {
            before.into_boxed_str()
        } else {
            before[removed].into()
        };
        Self { replace, previous }
    }
}

/// Line-aligned splice from the previous revision. The unchanged prefix and
/// suffix keep their text and layout; the suffix may move by a line delta.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LineEdit {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
}

impl LineEdit {
    fn reversed(self) -> Self {
        Self {
            start: self.start,
            old_end: self.new_end,
            new_end: self.old_end,
        }
    }
}

impl ReviewUndo {
    fn bytes(&self) -> usize {
        size_of::<Self>() + self.baseline.previous.len() + self.diff.heap_bytes()
    }
}

impl DiffSession {
    /// Start a session. No hunk is focused yet.
    pub fn new(baseline: String, live: String) -> Self {
        let baseline_lines = LineIndex::new(&baseline);
        let live_lines = LineIndex::new(&live);
        let diff = diff::diff_indexed(&baseline, &live, &baseline_lines, &live_lines);
        Self {
            original_baseline: baseline.clone(),
            baseline,
            live,
            baseline_lines,
            live_lines,
            baseline_edit: None,
            diff,
            focus: None,
            inspecting: false,
            inspection_region: None,
            inline_changes: Vec::new(),
            inline_revision: None,
            inline_focus: None,
            remembered_inline: None,
            undo: UndoStack::new(MAX_UNDO_BYTES, ReviewUndo::bytes),
            accepted_hunks: 0,
            content_revision: 0,
        }
    }

    pub fn baseline(&self) -> &str {
        &self.baseline
    }

    pub fn live(&self) -> &str {
        &self.live
    }

    pub(crate) fn line_indexes(&self) -> [&LineIndex; 2] {
        [&self.live_lines, &self.baseline_lines]
    }

    pub(crate) fn baseline_edit(&self) -> Option<LineEdit> {
        self.baseline_edit
    }

    pub fn diff(&self) -> &DiffResult {
        &self.diff
    }

    /// Changes only when Accept/Undo changes the texts and recomputes the diff.
    pub fn content_revision(&self) -> u64 {
        self.content_revision
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }

    pub fn is_inspecting(&self) -> bool {
        self.inspecting
    }

    /// Pinned line region shown in inspection mode. Stays fixed while accepting
    /// changes inside the same original hunk so accepted lines remain visible
    /// as unhighlighted context until the region is drained.
    pub fn inspection_region(&self) -> Option<Hunk> {
        if !self.inspecting {
            return None;
        }
        self.inspection_region.or_else(|| {
            self.focus
                .and_then(|index| self.diff.hunks.get(index))
                .copied()
        })
    }

    /// Switch between the full diff and the focused hunk.
    pub fn toggle_inspection(&mut self) -> bool {
        if self.focus.is_none() {
            return false;
        }
        self.inspecting = !self.inspecting;
        if self.inspecting {
            self.refresh_inline();
            self.select_inline_for_hunk();
            if let Some(index) = self.inline_changes.iter().position(|change| {
                Some(change.hunk) == self.focus && Some(change) == self.remembered_inline.as_ref()
            }) {
                self.inline_focus = Some(index);
            }
            self.inspection_region = self
                .focus
                .and_then(|index| self.diff.hunks.get(index))
                .copied();
        } else {
            self.remembered_inline = self.selected_inline().cloned();
            self.inline_focus = None;
            self.inspection_region = None;
        }
        true
    }

    pub fn selected_inline(&self) -> Option<&InlineChange> {
        self.inline_focus
            .and_then(|index| self.inline_changes.get(index))
    }

    pub fn inline_focus(&self) -> Option<usize> {
        self.inline_focus
    }

    fn refresh_inline(&mut self) {
        if self.inline_revision != Some(self.content_revision) {
            self.inline_changes = inline::changes_indexed(
                &self.baseline,
                &self.live,
                &self.diff,
                &self.baseline_lines,
                &self.live_lines,
            );
            self.inline_revision = Some(self.content_revision);
        }
    }

    fn select_inline_for_hunk(&mut self) {
        self.inline_focus = self
            .inline_changes
            .iter()
            .position(|change| Some(change.hunk) == self.focus);
    }

    /// Accepted review units: whole hunks in full diff, individual changes in
    /// inspection, or pending hunks for Accept All. Reset by Confirm.
    pub fn accepted_hunks(&self) -> usize {
        self.accepted_hunks
    }

    /// Whether confirming must persist an updated baseline, independently of
    /// the progress counter and the bounded undo history.
    pub fn baseline_changed(&self) -> bool {
        self.baseline != self.original_baseline
    }

    /// Start a fresh accept/undo checkpoint after a successful disk write.
    /// The diff, focus and texts are unchanged.
    pub fn mark_committed(&mut self) {
        self.original_baseline.clone_from(&self.baseline);
        self.accepted_hunks = 0;
        self.undo = UndoStack::new(MAX_UNDO_BYTES, ReviewUndo::bytes);
    }

    pub fn can_undo(&self) -> bool {
        self.undo.peek().is_some()
    }

    /// Move between whole hunks in full diff or individual changes during
    /// inspection (no wrap). With nothing focused, select the first hunk.
    pub fn focus_relative(&mut self, direction: i32) -> bool {
        if self.inspecting {
            if self.inline_changes.is_empty() {
                return false;
            }
            let last = self.inline_changes.len() - 1;
            let current = self.inline_focus.unwrap_or(0);
            let index = (current as i64 + i64::from(direction)).clamp(0, last as i64) as usize;
            self.inline_focus = Some(index);
            let hunk_index = self.inline_changes[index].hunk;
            self.focus = Some(hunk_index);
            if let Some(&hunk) = self.diff.hunks.get(hunk_index)
                && !self
                    .inspection_region
                    .is_some_and(|region| region_contains(&region, &hunk))
            {
                self.inspection_region = Some(hunk);
            }
            return true;
        }
        let count = self.diff.hunks.len();
        if count == 0 {
            return false;
        }
        self.focus = Some(match self.focus {
            Some(current) => {
                (current as i64 + i64::from(direction)).clamp(0, count as i64 - 1) as usize
            }
            None => 0,
        });
        true
    }

    /// Accept the focused hunk, or only the selected change during inspection,
    /// as one undoable step. Re-diff and advance to the next pending unit.
    /// Returns `Ok(false)` (changing nothing) when no hunk is focused.
    pub fn accept_focused(&mut self) -> Result<bool, String> {
        if self.inspecting {
            return self.accept_inline();
        }
        let Some(index) = self.focus else {
            return Ok(false);
        };
        let Some(&hunk) = self.diff.hunks.get(index) else {
            return Ok(false);
        };
        let (old, new) = diff::hunk_bytes(&hunk, &self.baseline_lines, &self.live_lines)?;
        let expected_lines = self.baseline_lines.len() - hunk.old_len + hunk.new_len;
        let expected_end_byte = old.start + new.len();
        let after = diff::replace_bytes(&self.baseline, old.clone(), &self.live[new]);
        let edit = self.splice_baseline_lines(&after, old.clone());
        let clean_boundaries = self.baseline_lines.len() == expected_lines
            && self.baseline_lines.byte(hunk.old_start) == old.start
            && self.baseline_lines.byte(hunk.old_start + hunk.new_len) == expected_end_byte;
        let next_diff = if clean_boundaries {
            let mut next = self.diff.clone();
            diff::update_after_hunk_accept(
                &mut next,
                index,
                &after,
                &self.live,
                &self.baseline_lines,
                &self.live_lines,
            );
            next
        } else {
            diff::diff_indexed(&after, &self.live, &self.baseline_lines, &self.live_lines)
        };
        self.commit_baseline(after, old, edit, next_diff);
        self.accepted_hunks += 1;
        self.focus = if self.diff.hunks.is_empty() {
            self.inspecting = false;
            None
        } else {
            Some(index.min(self.diff.hunks.len() - 1))
        };
        Ok(true)
    }

    fn accept_inline(&mut self) -> Result<bool, String> {
        let Some(change) = self.selected_inline().cloned() else {
            return Ok(false);
        };
        let pinned = self
            .inspection_region
            .or_else(|| self.diff.hunks.get(change.hunk).copied());
        let region = pinned.map(|hunk| self.live_lines.bytes(hunk.new_start..hunk.new_end()));
        let old_baseline_len = self.baseline_lines.len();
        let after = inline::apply(&self.baseline, &self.live, &change)?;
        self.replace_baseline(after, change.old.clone());
        self.accepted_hunks += 1;
        if self.diff.is_empty() {
            self.inspecting = false;
            self.focus = None;
            self.inspection_region = None;
            self.inline_changes.clear();
            self.inline_revision = None;
            self.inline_focus = None;
        } else {
            self.refresh_inline();
            // Live-text coordinates never move during a review. Follow the
            // accepted change, not a volatile hunk or inline ordinal.
            let successor = self
                .inline_changes
                .iter()
                .position(|item| item.new.start >= change.new.end);
            // A re-diff may split or merge the inspected hunk, so use its
            // stable live-text span instead of an inline or hunk index.
            let successor_in_region = successor.filter(|&index| {
                region
                    .as_ref()
                    .is_some_and(|region| inside_live_region(&self.inline_changes[index], region))
            });
            let nearest_above = region.as_ref().and_then(|region| {
                self.inline_changes.iter().rposition(|item| {
                    inside_live_region(item, region) && item.new.end <= change.new.start
                })
            });
            let stayed_in_region = successor_in_region.is_some() || nearest_above.is_some();
            let index = successor_in_region
                .or(nearest_above)
                .or(successor)
                .unwrap_or(self.inline_changes.len() - 1);
            self.inline_focus = Some(index);
            let next_hunk_index = self.inline_changes[index].hunk;
            self.focus = Some(next_hunk_index);
            let next_hunk = self.diff.hunks[next_hunk_index];
            let line_delta = self.baseline_lines.len() as isize - old_baseline_len as isize;
            let kept = stayed_in_region
                .then_some(pinned)
                .flatten()
                .and_then(|region| {
                    let old_end = region.old_end().checked_add_signed(line_delta)?;
                    (old_end >= region.old_start && old_end <= self.baseline_lines.len()).then_some(
                        Hunk {
                            old_start: region.old_start,
                            old_len: old_end - region.old_start,
                            new_start: region.new_start,
                            new_len: region.new_len,
                        },
                    )
                })
                .filter(|region| region_contains(region, &next_hunk));
            self.inspection_region = Some(kept.unwrap_or(next_hunk));
        }
        Ok(true)
    }

    /// Accept every pending hunk as a single undoable step. Returns false
    /// (changing nothing) when nothing is pending.
    pub fn accept_all(&mut self) -> bool {
        let Some((first, rest)) = self.diff.hunks.split_first() else {
            return false;
        };
        let last = rest.last().unwrap_or(first);
        let old = self.baseline_lines.bytes(first.old_start..last.old_end());
        let new = self.live_lines.bytes(first.new_start..last.new_end());
        let removed = if self.baseline[..old.start] == self.live[..new.start]
            && self.baseline[old.end..] == self.live[new.end..]
        {
            old
        } else {
            0..self.baseline.len()
        };
        // The end state is exactly the live text, regardless of how the diff
        // was grouped. Checked common edges only shrink the undo payload.
        let after = self.live.clone();
        let pending = self.diff.hunks.len();
        let edit = LineEdit {
            start: 0,
            old_end: self.baseline_lines.len(),
            new_end: self.live_lines.len(),
        };
        self.baseline_lines = self.live_lines.clone();
        self.commit_baseline(after, removed, edit, DiffResult::default());
        self.accepted_hunks += pending;
        self.focus = None;
        self.inspecting = false;
        self.inspection_region = None;
        self.inline_changes.clear();
        self.inline_revision = None;
        self.inline_focus = None;
        true
    }

    /// Undo the last accept, restoring the previous baseline and focus.
    /// Returns false when there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        let restored_focus = previous.focus;
        let edit = previous.edit.reversed();
        self.baseline
            .replace_range(previous.baseline.replace, &previous.baseline.previous);
        let new_end = self
            .baseline_lines
            .splice(edit.start..edit.old_end, &self.baseline);
        debug_assert_eq!(new_end, edit.new_end);
        self.baseline_edit = Some(edit);
        previous.diff.restore(&mut self.diff);
        self.content_revision = self.content_revision.wrapping_add(1);
        self.accepted_hunks = previous.accepted_hunks;
        let count = self.diff.hunks.len();
        self.focus = restored_focus
            .filter(|_| count > 0)
            .map(|index| index.min(count - 1));
        if self.inspecting {
            self.refresh_inline();
            self.inline_focus = previous
                .inline_focus
                .filter(|index| *index < self.inline_changes.len());
            if self.inline_focus.is_none() {
                self.select_inline_for_hunk();
            }
            if let Some(change) = self.selected_inline() {
                self.focus = Some(change.hunk);
            }
            let focused_hunk = self
                .focus
                .and_then(|index| self.diff.hunks.get(index))
                .copied();
            self.inspection_region = previous
                .inspection_region
                .filter(|region| {
                    region.old_end() <= self.baseline_lines.len()
                        && region.new_end() <= self.live_lines.len()
                        && focused_hunk.is_none_or(|hunk| region_contains(region, &hunk))
                })
                .or(focused_hunk);
        } else {
            self.inspection_region = None;
        }
        true
    }

    /// Swap in a new baseline, remembering the old one (and the focus to
    /// restore) for undo, then re-diff.
    fn replace_baseline(&mut self, after: String, removed: Range<usize>) {
        let edit = self.splice_baseline_lines(&after, removed.clone());
        let next_diff =
            diff::diff_indexed(&after, &self.live, &self.baseline_lines, &self.live_lines);
        self.commit_baseline(after, removed, edit, next_diff);
    }

    fn splice_baseline_lines(&mut self, after: &str, removed: Range<usize>) -> LineEdit {
        // Include a line on either side of the byte edit: joining a lone CR
        // to a neighboring LF (or splitting CRLF) can change the line model.
        let start = self.baseline_lines.line_at(removed.start).saturating_sub(1);
        let old_end = (self.baseline_lines.line_at(removed.end) + 2).min(self.baseline_lines.len());
        let new_end = self.baseline_lines.splice(start..old_end, after);
        LineEdit {
            start,
            old_end,
            new_end,
        }
    }

    fn commit_baseline(
        &mut self,
        after: String,
        removed: Range<usize>,
        edit: LineEdit,
        next_diff: DiffResult,
    ) {
        self.baseline_edit = Some(edit);
        let before = std::mem::replace(&mut self.baseline, after);
        let previous_diff = std::mem::replace(&mut self.diff, next_diff);
        self.undo.push(ReviewUndo {
            baseline: BaselineUndo::new(before, removed, self.baseline.len()),
            diff: DiffUndo::between(
                previous_diff,
                &self.diff,
                edit.new_end as isize - edit.old_end as isize,
            ),
            focus: self.focus,
            inspection_region: self.inspection_region,
            accepted_hunks: self.accepted_hunks,
            inline_focus: self.inline_focus,
            edit,
        });
        self.content_revision = self.content_revision.wrapping_add(1);
    }
}

/// Whether a pending change belongs to the originally inspected live region.
/// An empty span cannot hold another change: a pure deletion hunk is one
/// atomic review unit.
fn inside_live_region(change: &InlineChange, region: &Range<usize>) -> bool {
    !region.is_empty() && change.new.start >= region.start && change.new.end <= region.end
}

fn region_contains(region: &Hunk, hunk: &Hunk) -> bool {
    hunk.old_start >= region.old_start
        && hunk.old_end() <= region.old_end()
        && hunk.new_start >= region.new_start
        && hunk.new_end() <= region.new_end()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_accepts_inserted_or_deleted_blocks_in_one_undo_step() {
        for (old, live, checkpoint) in [
            (
                "anchor\nlast old\n",
                "one\r\n\n🙂three\nanchor\nlast new\n",
                "one\r\n\n🙂three\nanchor\nlast old\n",
            ),
            (
                "one\r\n\n🙂three\nanchor\nlast old\n",
                "anchor\nlast new\n",
                "anchor\nlast old\n",
            ),
        ] {
            let mut session = DiffSession::new(old.into(), live.into());
            session.focus_relative(1);
            session.toggle_inspection();
            let block = session.selected_inline().unwrap().clone();
            assert_eq!(block.kind, inline::ChangeKind::Block);
            assert_eq!(session.inline_changes.len(), 2);
            session.focus_relative(1);
            assert_eq!(session.focus(), Some(1));
            session.focus_relative(-1);
            assert_eq!(session.selected_inline(), Some(&block));
            session.accept_focused().unwrap();
            assert_eq!(session.baseline(), checkpoint);
            assert_eq!(session.accepted_hunks(), 1);
            assert!(session.is_inspecting());
            assert_eq!(session.focus(), Some(0));
            assert!(session.undo());
            assert_eq!(session.baseline(), old);
            assert_eq!(session.selected_inline(), Some(&block));
            assert!(!session.can_undo());
            session.accept_focused().unwrap();
            session.mark_committed();
            assert_eq!(session.accepted_hunks(), 0);
            assert!(!session.can_undo());
            session.accept_focused().unwrap();
            assert_eq!(session.baseline(), live);
            assert!(!session.is_inspecting());
        }
    }

    #[test]
    fn inspection_accepts_one_word_change_and_restores_exact_selection() {
        let old = "The quick brown fox jumps.\r\n";
        let live = "The fast brown fox sleeps.\n";
        let mut session = DiffSession::new(old.into(), live.into());
        session.focus_relative(1);
        session.toggle_inspection();
        assert_eq!(session.inline_changes.len(), 3);
        assert_eq!(
            &old[session.selected_inline().unwrap().old.clone()],
            "quick"
        );
        session.focus_relative(1);
        let selected = session.selected_inline().unwrap().clone();
        assert_eq!(&old[selected.old.clone()], "jumps");
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.baseline(), "The quick brown fox sleeps.\r\n");
        assert_eq!(session.accepted_hunks(), 1);
        assert_eq!(
            session.selected_inline().unwrap().kind,
            inline::ChangeKind::Ending
        );
        assert!(session.undo());
        assert_eq!(session.baseline(), old);
        assert_eq!(session.selected_inline(), Some(&selected));
        assert_eq!(session.accepted_hunks(), 0);
        session.accept_focused().unwrap();
        session.mark_committed();
        assert!(session.is_inspecting());
        assert!(!session.can_undo());
        assert_eq!(session.accepted_hunks(), 0);
        session.accept_focused().unwrap();
        assert_eq!(session.baseline(), "The quick brown fox sleeps.\n");
        assert_eq!(session.inline_focus(), Some(0));
        session.accept_focused().unwrap();
        assert_eq!(session.baseline(), live);
        assert!(!session.is_inspecting());
        assert!(session.undo());
        assert!(!session.is_inspecting());
        assert_eq!(session.baseline(), "The quick brown fox sleeps.\n");
    }

    #[test]
    fn inspection_accept_drains_the_inspected_hunk_before_advancing() {
        let old = "a one\nb two\nanchor\nd three\ne four\n";
        let live = "a ONE\nb TWO\nanchor\nd THREE\ne FOUR\n";
        let mut session = DiffSession::new(old.into(), live.into());
        assert_eq!(session.diff().hunks.len(), 2);
        session.focus_relative(1);
        session.toggle_inspection();
        assert_eq!(session.inline_changes.len(), 4);

        // Select the bottom-most change in the first hunk. Its live-position
        // successor is in the next hunk, but this hunk still has a change.
        session.focus_relative(1);
        assert_eq!(&live[session.selected_inline().unwrap().new.clone()], "TWO");
        assert_eq!(session.accept_focused(), Ok(true));
        assert!(session.is_inspecting());
        assert_eq!(session.focus(), Some(0));
        assert_eq!(&live[session.selected_inline().unwrap().new.clone()], "ONE");

        // Once the hunk is drained, inspection advances to the next hunk.
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.focus(), Some(0));
        assert_eq!(
            &live[session.selected_inline().unwrap().new.clone()],
            "THREE"
        );

        // The last hunk has no successor, so its bottom-most accept stays on
        // the nearest remaining change above it.
        session.focus_relative(1);
        assert_eq!(
            &live[session.selected_inline().unwrap().new.clone()],
            "FOUR"
        );
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(
            &live[session.selected_inline().unwrap().new.clone()],
            "THREE"
        );
        assert_eq!(session.accept_focused(), Ok(true));
        assert!(!session.is_inspecting());
    }

    #[test]
    fn inspection_accept_keeps_whitespace_units_stable() {
        let old = "- Font size and per-window zoom (Ctrl+scroll, Ctrl+plus/minus), with the default size in the config file.\n";
        let live = "- Per-window zoom (Ctrl+scroll, Ctrl+plus/minus) relative to the persisted application-wide font size, with a reset-to-default action.\n";
        let mut session = DiffSession::new(old.into(), live.into());
        session.focus_relative(1);
        session.toggle_inspection();
        assert_eq!(&live[session.selected_inline().unwrap().new.clone()], "Per");

        session.accept_focused().unwrap();
        let second = session.selected_inline().unwrap().new.clone();
        assert_eq!(&live[second.clone()], " relative to");
        assert!(!live[second].ends_with(' '));

        session.accept_focused().unwrap();
        assert!(session.baseline().contains("relative to the "));
        assert!(!session.baseline().contains("to  the"));
    }

    #[test]
    fn inspection_treats_a_split_hunk_as_one_live_region() {
        let old = "a one\nb two\nc three\n";
        let live = "a ONE\nb TWO2\nc THREE\n";
        let mut session = DiffSession::new(old.into(), live.into());
        assert_eq!(session.diff().hunks.len(), 1);
        session.focus_relative(1);
        session.toggle_inspection();
        assert_eq!(session.inline_changes.len(), 3);

        // Accepting the middle line makes it equal and splits the hunk.
        session.focus_relative(1);
        let before_diff = session.diff().clone();
        let before_selection = session.selected_inline().cloned();
        assert_eq!(
            &live[session.selected_inline().unwrap().new.clone()],
            "TWO2"
        );
        assert_eq!(session.accept_focused(), Ok(true));

        // The successor is in the second half, still inside the original
        // hunk's live-text span, so it is followed normally, and the pinned
        // inspection region keeps all three lines visible.
        assert_eq!(session.diff().hunks.len(), 2);
        assert_eq!(session.focus(), Some(1));
        assert_eq!(
            session.inspection_region(),
            Some(Hunk {
                old_start: 0,
                old_len: 3,
                new_start: 0,
                new_len: 3,
            })
        );
        assert_eq!(
            &live[session.selected_inline().unwrap().new.clone()],
            "THREE"
        );
        assert!(session.undo());
        assert_eq!(session.baseline(), old);
        assert_eq!(session.diff(), &before_diff);
        assert_eq!(session.selected_inline(), before_selection.as_ref());
    }

    #[test]
    fn inspection_pins_region_when_trailing_line_is_accepted_first() {
        let old = "if let Some((provider, font_family)) = css {\n    provider.load_from_string(&stylesheet(font_family, current()));\nanchor\nother old\n";
        let live = "if let Some(provider) = css {\n    provider.load_from_string(&stylesheet(&appearance(), current()));\nanchor\nother new\n";
        let mut session = DiffSession::new(old.into(), live.into());
        assert_eq!(session.diff().hunks.len(), 2);
        session.focus_relative(1);
        session.toggle_inspection();
        let initial_region = session.inspection_region().unwrap();
        assert_eq!(initial_region.new_len, 2);

        // Select and accept the 3rd inline change (on line 2).
        session.focus_relative(1);
        session.focus_relative(1);
        assert_eq!(
            &live[session.selected_inline().unwrap().new.clone()],
            "&appearance()"
        );
        assert_eq!(session.accept_focused(), Ok(true));
        // The hunk shrank to 1 line, but the pinned inspection region keeps
        // both lines visible until the remaining changes on line 1 are drained.
        assert_eq!(session.diff().hunks[0].new_len, 1);
        assert_eq!(session.inspection_region(), Some(initial_region));

        // Undo restores the pinned region and selection.
        assert!(session.undo());
        assert_eq!(session.inspection_region(), Some(initial_region));
        assert_eq!(session.accept_focused(), Ok(true));

        // Draining the remaining changes on line 1 advances the pinned region
        // to the next hunk.
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.inspection_region(), Some(session.diff().hunks[0]));
        assert_eq!(session.inspection_region().unwrap().new_start, 3);
    }

    #[test]
    fn inline_navigation_crosses_hunks_without_wrapping() {
        let mut session = DiffSession::new(
            "one old two old\nanchor\nold\n".into(),
            "one new two new\nanchor\nnew\n".into(),
        );
        session.focus_relative(1);
        session.toggle_inspection();
        session.focus_relative(-1);
        assert_eq!(session.inline_focus(), Some(0));
        session.focus_relative(1);
        assert_eq!(session.focus(), Some(0));
        assert_eq!(session.inline_focus(), Some(1));
        session.focus_relative(1);
        assert_eq!(session.focus(), Some(1));
        assert_eq!(session.inline_focus(), Some(2));
        session.focus_relative(1);
        assert_eq!(session.inline_focus(), Some(2));
        session.toggle_inspection();
        session.toggle_inspection();
        assert_eq!(session.inline_focus(), Some(2));
        session.toggle_inspection();
        session.focus_relative(-1);
        assert_eq!(session.focus(), Some(0));
        session.accept_focused().unwrap();
        assert_eq!(session.baseline(), "one new two new\nanchor\nold\n");
    }

    #[test]
    fn accepting_random_inline_changes_converges_and_undo_is_exact() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = |max: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % max
        };
        for case in 0..500 {
            let mut text = || {
                let mut text = String::new();
                for _ in 0..next(12) {
                    for _ in 0..next(6) {
                        text.push_str(["a ", "b ", "é ", "🙂", " ", ","][next(6)]);
                    }
                    text.push_str(["\n", "\r\n", "\r", "\u{2029}"][next(4)]);
                }
                if next(2) == 0 {
                    text.pop();
                }
                text
            };
            let baseline = text();
            let live = text();
            let mut session = DiffSession::new(baseline, live.clone());
            if session.diff().is_empty() {
                continue;
            }
            session.focus_relative(1);
            session.toggle_inspection();
            let mut steps = 0;
            while session.is_inspecting() {
                assert!(steps < 500, "case {case} failed to converge");
                let index = next(session.inline_changes.len());
                session.inline_focus = Some(index);
                session.focus = Some(session.inline_changes[index].hunk);
                let before = session.baseline().to_string();
                let selected = session.selected_inline().cloned();
                let accepted = session.accepted_hunks();
                assert_eq!(session.accept_focused(), Ok(true));
                assert_eq!(
                    session.baseline_lines,
                    LineIndex::new(session.baseline()),
                    "case {case}, accept"
                );
                assert_ne!(session.baseline(), before);
                assert_eq!(session.accepted_hunks(), accepted + 1);
                if session.is_inspecting() && next(4) == 0 {
                    assert!(session.undo());
                    assert_eq!(session.baseline(), before);
                    assert_eq!(
                        session.baseline_lines,
                        LineIndex::new(session.baseline()),
                        "case {case}, undo"
                    );
                    assert_eq!(session.selected_inline(), selected.as_ref());
                    assert_eq!(session.accepted_hunks(), accepted);
                    session.accept_focused().unwrap();
                }
                steps += 1;
            }
            assert_eq!(session.baseline(), live, "case {case}");
        }
    }

    #[test]
    fn content_revision_changes_only_for_successful_text_operations() {
        let mut session = DiffSession::new("a\nb\nc\n".into(), "A\nb\nC\n".into());
        assert_eq!(session.content_revision(), 0);
        assert_eq!(session.accept_focused(), Ok(false));
        assert!(!session.undo());
        session.focus_relative(1);
        session.toggle_inspection();
        assert_eq!(session.content_revision(), 0);
        session.accept_focused().unwrap();
        assert_eq!(session.content_revision(), 1);
        assert!(session.undo());
        assert_eq!(session.content_revision(), 2);
        session.toggle_inspection();
        assert!(session.accept_all());
        assert_eq!(session.content_revision(), 3);
        session.mark_committed();
        assert!(!session.accept_all());
        assert!(!session.undo());
        assert_eq!(session.content_revision(), 3);
    }

    #[test]
    fn accept_focused_and_undo() {
        let mut session = DiffSession::new("one\ntwo\nthree\n".into(), "one\nTWO\nthree\n".into());
        assert_eq!(session.diff().hunks.len(), 1);
        assert_eq!(session.accepted_hunks(), 0);
        assert_eq!(session.focus(), None);
        assert_eq!(session.accept_focused(), Ok(false));

        assert!(session.focus_relative(-1));
        assert_eq!(session.focus(), Some(0));

        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.baseline(), "one\nTWO\nthree\n");
        assert!(session.diff().is_empty());
        assert_eq!(session.accepted_hunks(), 1);
        assert_eq!(session.focus(), None);
        assert!(session.can_undo());

        assert!(session.undo());
        assert_eq!(session.baseline(), "one\ntwo\nthree\n");
        assert_eq!(session.accepted_hunks(), 0);
        assert_eq!(session.focus(), Some(0));
        assert!(!session.can_undo());
    }

    #[test]
    fn inspection_follows_focus_and_stops_when_no_hunks_remain() {
        let mut session = DiffSession::new("a\nb\nc\n".into(), "A\nb\nC\n".into());
        assert!(!session.toggle_inspection());
        assert!(session.focus_relative(1));
        assert!(session.toggle_inspection());
        assert!(session.is_inspecting());

        // Accepting the last pending position falls back to the previous hunk.
        assert!(session.focus_relative(1));
        assert_eq!(session.focus(), Some(1));
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.focus(), Some(0));
        assert!(session.is_inspecting());
        assert!(session.undo());
        assert_eq!(session.focus(), Some(1));
        assert!(session.is_inspecting());

        assert_eq!(session.accept_focused(), Ok(true));
        session.mark_committed();
        assert!(session.is_inspecting());
        assert!(!session.can_undo());
        assert_eq!(session.accept_focused(), Ok(true));
        assert!(!session.is_inspecting());
        assert!(!session.toggle_inspection());
        assert!(session.undo());
        assert_eq!(session.focus(), Some(0));
        assert!(!session.is_inspecting());
    }

    #[test]
    fn accept_all_is_one_undo_step() {
        let old = "a\nb\nc\nd\ne\nz\n";
        let live = "a\nB\nc\nd\nE\nz\n";
        let mut session = DiffSession::new(old.into(), live.into());
        assert_eq!(session.diff().hunks.len(), 2);
        let before_diff = session.diff().clone();

        assert!(session.accept_all());
        assert_eq!(
            &*session.undo.peek().unwrap().baseline.previous,
            "b\nc\nd\ne\n"
        );
        assert_eq!(session.baseline(), live);
        assert!(session.diff().is_empty());
        assert_eq!(session.accepted_hunks(), 2);
        assert!(!session.accept_all());

        assert!(session.undo());
        assert_eq!(session.baseline(), old);
        assert_eq!(session.diff(), &before_diff);
        assert_eq!(session.accepted_hunks(), 0);
        assert!(!session.can_undo());
    }

    #[test]
    fn partial_commit_resets_progress_without_changing_diff_or_focus() {
        let mut session = DiffSession::new("a\nb\nc\nd\ne\n".into(), "A\nb\nC\nd\nE\n".into());
        session.focus_relative(1);
        session.accept_focused().unwrap();
        let baseline = session.baseline().to_owned();
        let hunks = session.diff().hunks.clone();
        let focus = session.focus();
        session.mark_committed();
        assert_eq!(session.baseline(), baseline);
        assert_eq!(session.diff().hunks, hunks);
        assert_eq!(session.focus(), focus);
        assert_eq!(session.accepted_hunks(), 0);
        assert!(!session.baseline_changed());
        assert!(!session.undo());

        session.accept_focused().unwrap();
        assert_eq!(session.accepted_hunks(), 1);
        assert!(session.baseline_changed());
        assert!(session.undo());
        assert_eq!(session.baseline(), baseline);
        assert!(!session.baseline_changed());
        assert_eq!(session.accepted_hunks(), 0);
        assert!(!session.undo());

        assert!(session.accept_all());
        assert_eq!(session.accepted_hunks(), 2);
        session.mark_committed();
        assert_eq!(session.baseline(), session.live());
        assert!(!session.baseline_changed());
        assert!(!session.can_undo());
    }

    #[test]
    fn focus_does_not_wrap() {
        let mut session = DiffSession::new("a\nb\nc\nd\ne\n".into(), "a\nB\nc\nd\nE\n".into());
        assert!(session.focus_relative(1));
        assert_eq!(session.focus(), Some(0));
        assert!(session.focus_relative(1));
        assert_eq!(session.focus(), Some(1));
        assert!(session.focus_relative(1));
        assert_eq!(session.focus(), Some(1));
        assert!(session.focus_relative(-1));
        assert_eq!(session.focus(), Some(0));
        assert!(session.focus_relative(-1));
        assert_eq!(session.focus(), Some(0));
    }

    #[test]
    fn focus_advances_to_next_hunk_after_accept() {
        let mut session = DiffSession::new("a\nb\nc\nd\ne\n".into(), "a\nB\nc\nd\nE\n".into());
        session.focus_relative(1);
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.diff().hunks.len(), 1);
        assert_eq!(session.focus(), Some(0));
        assert_eq!(session.accepted_hunks(), 1);
    }

    #[test]
    fn no_hunks_means_no_focus_movement() {
        let mut session = DiffSession::new("same\n".into(), "same\n".into());
        assert!(!session.focus_relative(1));
        assert_eq!(session.focus(), None);
    }

    #[test]
    fn empty_operations_change_nothing() {
        let mut session = DiffSession::new("same\n".into(), "same\n".into());
        assert_eq!(session.accept_focused(), Ok(false));
        assert!(!session.accept_all());
        assert!(!session.undo());
        assert_eq!(session.baseline(), "same\n");
        assert_eq!(session.accepted_hunks(), 0);
        assert!(!session.baseline_changed());
    }

    fn assert_diff_invariants(session: &DiffSession) {
        assert_eq!(session.baseline_lines, LineIndex::new(session.baseline()));
        let old = &session.baseline_lines;
        let new = &session.live_lines;
        let diff = session.diff();
        let mut prev_old = 0usize;
        let mut prev_new = 0usize;
        for hunk in &diff.hunks {
            assert!(hunk.old_len > 0 || hunk.new_len > 0);
            assert!(hunk.old_start >= prev_old);
            assert!(hunk.new_start >= prev_new);
            assert!(hunk.old_end() <= old.len());
            assert!(hunk.new_end() <= new.len());
            assert_eq!(
                &session.baseline()[old.bytes(prev_old..hunk.old_start)],
                &session.live()[new.bytes(prev_new..hunk.new_start)],
                "gap before {hunk:?} must be byte-identical"
            );
            prev_old = hunk.old_end();
            prev_new = hunk.new_end();
        }
        assert_eq!(
            &session.baseline()[old.bytes(prev_old..old.len())],
            &session.live()[new.bytes(prev_new..new.len())],
            "trailing gap must be byte-identical"
        );
        for (spans, text, index, is_old) in [
            (&diff.baseline_inline, session.baseline(), old, true),
            (&diff.live_inline, session.live(), new, false),
        ] {
            let mut prev: Option<(usize, usize)> = None;
            for span in spans {
                assert!(span.start < span.end);
                assert!(span.line < index.len());
                let chars = diff::line_content(index.line(text, span.line))
                    .chars()
                    .count();
                assert!(span.end <= chars, "span {span:?} exceeds line len {chars}");
                if let Some((prev_line, prev_end)) = prev {
                    assert!(
                        span.line > prev_line || (span.line == prev_line && span.start >= prev_end),
                        "spans out of order or overlapping: {prev:?} then {span:?}"
                    );
                }
                prev = Some((span.line, span.end));
                assert!(
                    diff.hunks.iter().any(|hunk| {
                        let range = if is_old {
                            hunk.old_start..hunk.old_end()
                        } else {
                            hunk.new_start..hunk.new_end()
                        };
                        range.contains(&span.line)
                    }),
                    "span {span:?} outside all hunks"
                );
            }
        }
    }

    #[test]
    fn repeated_lines_keep_accept_progress_and_undo_exact() {
        let mut seed = 0xc0ff_ee12_3456_789au64;
        let mut next = |max: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % max
        };
        for _ in 0..2000 {
            let mut text = || {
                let mut result = String::new();
                for _ in 0..next(24) {
                    result.push_str(["a\n", "b\n", "\n", "a\r\n"][next(4)]);
                }
                result
            };
            let baseline = text();
            let live = text();
            let mut session = DiffSession::new(baseline.clone(), live.clone());
            let mut steps = 0;
            while !session.diff().is_empty() {
                assert!(steps < 100, "review failed to converge");
                session.focus = Some(next(session.diff.hunks.len()));
                let before = session.baseline().to_owned();
                let before_diff = session.diff().clone();
                let focus = session.focus();
                let accepted = session.accepted_hunks();
                assert_eq!(session.accept_focused(), Ok(true));
                assert_diff_invariants(&session);
                let after = session.baseline().to_owned();
                let after_diff = session.diff().clone();
                assert_eq!(session.accepted_hunks(), accepted + 1);
                assert_eq!(session.baseline_changed(), session.baseline() != baseline);

                // Accept All counts the current pending hunks and is one undo.
                let remaining = session.diff.hunks.len();
                if remaining > 0 {
                    assert!(session.accept_all());
                    assert_diff_invariants(&session);
                    assert_eq!(session.accepted_hunks(), accepted + 1 + remaining);
                    assert_eq!(session.baseline(), live);
                    assert!(session.undo());
                    assert_diff_invariants(&session);
                    assert_eq!(session.accepted_hunks(), accepted + 1);
                    assert_eq!(session.baseline(), after);
                    assert_eq!(session.diff(), &after_diff);
                }

                assert!(session.undo());
                assert_diff_invariants(&session);
                assert_eq!(session.baseline(), before);
                assert_eq!(session.diff(), &before_diff);
                assert_eq!(session.focus(), focus);
                assert_eq!(session.accepted_hunks(), accepted);
                assert_eq!(session.baseline_changed(), before != baseline);
                assert_eq!(session.accept_focused(), Ok(true));
                assert_diff_invariants(&session);
                steps += 1;
            }
            assert_eq!(session.baseline(), live);
        }
    }

    #[test]
    fn whole_hunk_accept_coalesces_newly_blank_separated_neighbors() {
        // Accepting the middle replacement turns it into a blank line (\r\n),
        // leaving a pure deletion and a pure insertion separated only by blank
        // lines.
        let baseline = "old\n\nmid\n\n";
        let live = "\n\r\n\nnew\n";
        let mut session = DiffSession::new(baseline.into(), live.into());
        assert_eq!(session.diff().hunks.len(), 3, "{:?}", session.diff().hunks);
        let before_diff = session.diff().clone();

        session.focus = Some(1);
        assert_eq!(session.accept_focused(), Ok(true));
        assert_diff_invariants(&session);
        assert_eq!(session.diff().hunks.len(), 1, "{:?}", session.diff().hunks);
        assert_eq!(
            session.diff(),
            &diff::diff_texts(session.baseline(), session.live())
        );

        assert!(session.undo());
        assert_diff_invariants(&session);
        assert_eq!(session.diff(), &before_diff);
        assert_eq!(session.baseline(), baseline);

        // Re-accept and finish converging.
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.accept_focused(), Ok(true));
        assert_eq!(session.baseline(), live);
    }

    #[test]
    fn whole_hunk_accept_falls_back_when_line_boundaries_merge() {
        // Lone CR before a deleted line meets LF on the next line, and an
        // unterminated live tail merges with a following baseline line.
        for (baseline, live) in [
            ("keep\rdel\n\nend\n", "keep\r\nend\n"),
            ("a\nold\nkeep\n", "a\nnew"),
            ("top\rmid\n\ntail\n", "top\r\ntail\n"),
        ] {
            let mut session = DiffSession::new(baseline.into(), live.into());
            let mut steps = 0;
            while !session.diff().is_empty() {
                assert!(
                    steps < 20,
                    "failed to converge for {baseline:?} -> {live:?}"
                );
                let before = session.baseline().to_owned();
                let before_diff = session.diff().clone();
                session.focus = Some(0);
                assert_eq!(session.accept_focused(), Ok(true));
                assert_diff_invariants(&session);
                assert!(session.undo());
                assert_diff_invariants(&session);
                assert_eq!(session.baseline(), before);
                assert_eq!(session.diff(), &before_diff);
                assert_eq!(session.accept_focused(), Ok(true));
                assert_diff_invariants(&session);
                steps += 1;
            }
            assert_eq!(session.baseline(), live);
        }
    }

    #[test]
    fn whole_hunk_accept_converges_and_preserves_invariants_across_all_endings() {
        let mut seed = 0x51e7_cafe_1234_9876u64;
        let mut next = |max: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % max
        };
        for case in 0..500 {
            let mut text = || {
                let mut result = String::new();
                for _ in 0..next(16) {
                    for _ in 0..next(4) {
                        result.push_str(["a ", "b ", "é ", "🙂", ""][next(5)]);
                    }
                    result.push_str(["\n", "\r\n", "\r", "\u{2029}"][next(4)]);
                }
                if next(2) == 0 {
                    result.pop();
                }
                result
            };
            let baseline = text();
            let live = text();
            let mut session = DiffSession::new(baseline, live.clone());
            let mut steps = 0;
            while !session.diff().is_empty() {
                assert!(steps < 100, "case {case} failed to converge");
                session.focus = Some(next(session.diff.hunks.len()));
                let before = session.baseline().to_owned();
                let before_diff = session.diff().clone();
                assert_eq!(session.accept_focused(), Ok(true));
                assert_diff_invariants(&session);
                if next(3) == 0 {
                    assert!(session.undo());
                    assert_diff_invariants(&session);
                    assert_eq!(session.baseline(), before);
                    assert_eq!(session.diff(), &before_diff);
                    assert_eq!(session.accept_focused(), Ok(true));
                    assert_diff_invariants(&session);
                }
                steps += 1;
            }
            assert_eq!(session.baseline(), live, "case {case}");
        }
    }

    #[test]
    fn small_accepts_keep_hundreds_of_exact_undos_in_a_large_baseline() {
        use std::fmt::Write as _;

        let count = 240;
        let prefix = format!("{}\n", "x".repeat(384 * 1024));
        let mut baseline = prefix.clone();
        let mut live = prefix;
        for i in 0..count {
            writeln!(baseline, "old {i}\nanchor {i}").unwrap();
            writeln!(live, "new {i}\nextra {i}\nanchor {i}").unwrap();
        }
        let mut session = DiffSession::new(baseline.clone(), live.clone());
        session.focus_relative(1);
        let mut previous_diffs = Vec::new();
        for accepted in 1..=count {
            previous_diffs.push(session.diff().clone());
            assert_eq!(session.accept_focused(), Ok(true));
            assert_eq!(session.accepted_hunks(), accepted);
            assert!(session.undo.peek().unwrap().bytes() < 1024);
        }
        assert_eq!(session.baseline(), live);
        for (accepted, diff) in previous_diffs.into_iter().enumerate().rev() {
            assert!(session.undo());
            assert_eq!(session.accepted_hunks(), accepted);
            assert_eq!(session.diff(), &diff);
            assert_eq!(session.focus(), Some(0));
        }
        assert_eq!(session.baseline(), baseline);
        assert_eq!(session.baseline_lines, LineIndex::new(&baseline));
        assert!(!session.can_undo());
        assert!(!session.baseline_changed());
    }

    #[test]
    fn progress_survives_bounded_undo_history() {
        let baseline: String = (0..5).map(|i| format!("old {i}\nanchor {i}\n")).collect();
        let live = baseline.replace("old", "new");
        let mut session = DiffSession::new(baseline, live);
        session.undo = UndoStack::new(1, ReviewUndo::bytes);
        session.focus_relative(1);
        for count in 1..=5 {
            assert_eq!(session.accept_focused(), Ok(true));
            assert_eq!(session.accepted_hunks(), count);
        }
        assert!(session.undo());
        assert!(!session.undo());
        assert!(session.baseline_changed());
        assert_eq!(session.accepted_hunks(), 4);
        assert_eq!(session.focus(), Some(0));
    }
}
