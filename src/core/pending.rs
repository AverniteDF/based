//! Actions that wait for the live document to be saved before they run.
//!
//! The window never passes closures around for the "save first, then
//! continue" flow. It passes one of these values, which keeps the flow
//! explicit and lets the prompt rules be tested without GTK.
//!
//! `ExternalCheck` names what happens after the external-change check.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingAction {
    /// Write the first baseline for the saved document.
    CreateBaseline,
    /// Commit accepted hunks, leaving Diff Mode only if none remain pending.
    ConfirmBaseline,
    /// Continue closing once the live draft is saved or discarded.
    Close(CloseTarget),
}

impl PendingAction {
    /// For actions that write a baseline: the phrase that names the action in
    /// the save prompt. These actions need the document saved, so the prompt
    /// offers only Cancel and Save. `None` for actions that merely close a tab
    /// or window, which may also discard the unsaved changes.
    pub fn baseline_label(&self) -> Option<&'static str> {
        match self {
            PendingAction::CreateBaseline => Some("Creating a baseline"),
            PendingAction::ConfirmBaseline => Some("Confirming the baseline"),
            PendingAction::Close(_) => None,
        }
    }

    /// True when the user may choose to throw away unsaved changes and
    /// continue anyway.
    pub fn can_discard(&self) -> bool {
        self.baseline_label().is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseTarget {
    Tab(u64),
    Window,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseStep {
    AskToSave,
    FlushScratchpad,
    AskToDiscardReview,
    AskToStopProcess,
    Finish,
}

impl CloseStep {
    pub fn for_tab(
        dirty: bool,
        scratchpad: bool,
        accepted_review: bool,
        running_process: bool,
    ) -> Self {
        if running_process {
            return Self::AskToStopProcess;
        }
        match (dirty, scratchpad, accepted_review) {
            (true, true, _) => Self::FlushScratchpad,
            (true, false, _) => Self::AskToSave,
            (false, _, _) => Self::after_draft_resolved(accepted_review),
        }
    }

    pub fn after_draft_resolved(accepted_review: bool) -> Self {
        if accepted_review {
            Self::AskToDiscardReview
        } else {
            Self::Finish
        }
    }
}

/// What follows a check for external changes once it has settled with the
/// document up to date (reloaded, kept as is, or never changed on disk).
/// Cancelling the check's dialogs drops the follow-up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalCheck {
    /// Nothing follows. The check ran because the window or tab regained focus.
    Focus,
    /// Start a Diff Mode session.
    EnterDiff,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_actions_require_a_save() {
        for action in [
            PendingAction::CreateBaseline,
            PendingAction::ConfirmBaseline,
        ] {
            assert!(action.baseline_label().is_some());
            assert!(!action.can_discard());
        }
    }

    #[test]
    fn leaving_actions_may_discard() {
        for target in [CloseTarget::Tab(1), CloseTarget::Window] {
            let action = PendingAction::Close(target);
            assert!(action.baseline_label().is_none());
            assert!(action.can_discard());
        }
    }

    #[test]
    fn close_resolves_draft_before_review() {
        assert_eq!(
            CloseStep::for_tab(true, false, true, false),
            CloseStep::AskToSave
        );
        assert_eq!(
            CloseStep::for_tab(false, false, true, false),
            CloseStep::AskToDiscardReview
        );
        assert_eq!(
            CloseStep::for_tab(false, false, false, false),
            CloseStep::Finish
        );
        assert_eq!(
            CloseStep::for_tab(false, false, false, true),
            CloseStep::AskToStopProcess
        );
    }

    #[test]
    fn only_dirty_scratchpads_need_a_flush_on_close() {
        assert_eq!(
            CloseStep::for_tab(true, true, false, false),
            CloseStep::FlushScratchpad
        );
        assert_eq!(
            CloseStep::for_tab(false, true, false, false),
            CloseStep::Finish
        );
    }

    #[test]
    fn baseline_labels_are_distinct() {
        assert_ne!(
            PendingAction::CreateBaseline.baseline_label(),
            PendingAction::ConfirmBaseline.baseline_label()
        );
    }
}
