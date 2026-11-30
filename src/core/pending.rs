//! Actions that wait for the live document to be saved before they run.
//!
//! The window never passes closures around for the "save first, then
//! continue" flow. It passes one of these values, which keeps the flow
//! explicit and lets the prompt rules be tested without GTK.
//!
//! `ExternalCheck` names what happens after the external-change check.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingAction {
    /// Write the first baseline for the saved document.
    CreateBaseline,
    /// Commit accepted hunks, leaving Diff Mode only if none remain pending.
    ConfirmBaseline,
    /// Close a specific tab after its save prompt is resolved.
    CloseTab(u64),
    /// Continue closing the window (iterating remaining dirty/reviewing tabs).
    CloseWindow,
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
            PendingAction::CloseTab(_) | PendingAction::CloseWindow => None,
        }
    }

    /// True when the user may choose to throw away unsaved changes and
    /// continue anyway.
    pub fn can_discard(&self) -> bool {
        self.baseline_label().is_none()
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
        for action in [PendingAction::CloseTab(1), PendingAction::CloseWindow] {
            assert!(action.baseline_label().is_none());
            assert!(action.can_discard());
        }
    }

    #[test]
    fn baseline_labels_are_distinct() {
        assert_ne!(
            PendingAction::CreateBaseline.baseline_label(),
            PendingAction::ConfirmBaseline.baseline_label()
        );
    }
}
