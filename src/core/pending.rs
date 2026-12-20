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

/// High-level phase of the singleton window's close transaction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowClosePhase {
    #[default]
    Idle,
    /// Sequentially resolving tabs and running background scripts before quit.
    Closing,
    /// Every tab and background script is settled; the window may close.
    Allowed,
}

/// Consolidated state for window and tab close transitions, replacing
/// independent boolean flags on `AppWindow`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CloseState {
    phase: WindowClosePhase,
    /// True while programmatically closing a tab without prompting.
    force_closing_tab: bool,
    /// True while selecting a tab solely to display its close prompt.
    selecting_for_close: bool,
}

impl CloseState {
    /// Start a sequential window close. Returns `true` only when transitioning
    /// from `Idle` to `Closing`.
    pub fn begin_window_close(&mut self) -> bool {
        if self.phase != WindowClosePhase::Idle {
            return false;
        }
        self.phase = WindowClosePhase::Closing;
        true
    }

    pub fn allow_window_close(&mut self) {
        self.phase = WindowClosePhase::Allowed;
    }

    /// Cancel an in-progress window close. Does not revoke `Allowed`.
    pub fn cancel_window_close(&mut self) {
        if self.phase == WindowClosePhase::Closing {
            self.phase = WindowClosePhase::Idle;
        }
    }

    pub fn is_closing_window(self) -> bool {
        self.phase == WindowClosePhase::Closing
    }

    pub fn is_close_allowed(self) -> bool {
        self.phase == WindowClosePhase::Allowed
    }

    pub fn should_keep_sole_tab(self) -> bool {
        self.phase == WindowClosePhase::Idle
    }

    pub fn should_skip_external_check_on_select(self) -> bool {
        self.selecting_for_close || self.phase == WindowClosePhase::Closing
    }

    pub fn is_force_closing_tab(self) -> bool {
        self.force_closing_tab
    }

    pub fn replace_force_closing_tab(&mut self, value: bool) -> bool {
        let prev = self.force_closing_tab;
        self.force_closing_tab = value;
        prev
    }

    pub fn replace_selecting_for_close(&mut self, value: bool) -> bool {
        let prev = self.selecting_for_close;
        self.selecting_for_close = value;
        prev
    }
}

/// Snapshot of a single tab's close-relevant state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabCloseObs {
    pub id: u64,
    pub dirty: bool,
    pub scratchpad: bool,
    pub accepted_review: bool,
    pub running_process: bool,
}

/// Next command the window shell should execute during a window close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCloseCommand {
    /// Flush a dirty scratchpad tab before advancing further.
    FlushScratchpad { tab_id: u64 },
    /// Select `tab_id` and run `step` against `CloseTarget::Window`.
    PromptTab { tab_id: u64, step: CloseStep },
    /// All tabs are settled, but at least one background script is running.
    AskStopBackgroundScripts,
    /// Everything is settled; persist the quitting session and close the window.
    FinishWindowClose,
}

/// Choose the next step of a sequential window close from tab observations and
/// whether any background script is still running.
pub fn next_window_close_command(
    tabs: &[TabCloseObs],
    has_running_bg_script: bool,
) -> WindowCloseCommand {
    for tab in tabs {
        match CloseStep::for_tab(
            tab.dirty,
            tab.scratchpad,
            tab.accepted_review,
            tab.running_process,
        ) {
            CloseStep::Finish => {}
            CloseStep::FlushScratchpad => {
                return WindowCloseCommand::FlushScratchpad { tab_id: tab.id };
            }
            step => {
                return WindowCloseCommand::PromptTab {
                    tab_id: tab.id,
                    step,
                };
            }
        }
    }
    if has_running_bg_script {
        WindowCloseCommand::AskStopBackgroundScripts
    } else {
        WindowCloseCommand::FinishWindowClose
    }
}

/// Pure outcome of inspecting a tab before saving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveRoute {
    /// Save the scratchpad checkpoint/journal.
    Scratchpad,
    /// Prompt for a destination path via Save As.
    SaveAs,
    /// Disk state is ready for an ordinary write (or overwrite confirmation).
    WriteCurrent,
}

/// Decide the top-level save route for a tab before inspecting disk changes.
pub fn save_route(is_scratchpad: bool, has_path: bool) -> SaveRoute {
    if is_scratchpad {
        SaveRoute::Scratchpad
    } else if !has_path {
        SaveRoute::SaveAs
    } else {
        SaveRoute::WriteCurrent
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

    #[test]
    fn close_state_transitions_and_guards() {
        let mut state = CloseState::default();
        assert!(state.should_keep_sole_tab());
        assert!(!state.is_closing_window());
        assert!(!state.is_close_allowed());
        assert!(!state.should_skip_external_check_on_select());

        assert!(state.begin_window_close());
        assert!(state.is_closing_window());
        assert!(!state.should_keep_sole_tab());
        assert!(state.should_skip_external_check_on_select());
        assert!(!state.begin_window_close());

        state.cancel_window_close();
        assert!(!state.is_closing_window());
        assert!(state.should_keep_sole_tab());

        assert!(state.begin_window_close());
        state.allow_window_close();
        assert!(state.is_close_allowed());
        assert!(!state.should_keep_sole_tab());
        state.cancel_window_close();
        assert!(state.is_close_allowed());

        let prev = state.replace_selecting_for_close(true);
        assert!(!prev);
        assert!(state.should_skip_external_check_on_select());
        assert!(state.replace_selecting_for_close(false));

        let prev = state.replace_force_closing_tab(true);
        assert!(!prev);
        assert!(state.is_force_closing_tab());
        assert!(state.replace_force_closing_tab(false));
    }

    #[test]
    fn next_window_close_command_sequences_tabs_before_background_scripts() {
        let clean = TabCloseObs {
            id: 1,
            dirty: false,
            scratchpad: false,
            accepted_review: false,
            running_process: false,
        };
        let dirty_pad = TabCloseObs {
            id: 2,
            dirty: true,
            scratchpad: true,
            accepted_review: false,
            running_process: false,
        };
        let dirty_and_review = TabCloseObs {
            id: 3,
            dirty: true,
            scratchpad: false,
            accepted_review: true,
            running_process: false,
        };
        let running = TabCloseObs {
            id: 4,
            dirty: false,
            scratchpad: false,
            accepted_review: false,
            running_process: true,
        };

        assert_eq!(
            next_window_close_command(&[clean], false),
            WindowCloseCommand::FinishWindowClose
        );
        assert_eq!(
            next_window_close_command(&[clean], true),
            WindowCloseCommand::AskStopBackgroundScripts
        );
        assert_eq!(
            next_window_close_command(&[clean, dirty_pad, dirty_and_review], true),
            WindowCloseCommand::FlushScratchpad { tab_id: 2 }
        );
        assert_eq!(
            next_window_close_command(&[clean, dirty_and_review, running], true),
            WindowCloseCommand::PromptTab {
                tab_id: 3,
                step: CloseStep::AskToSave
            }
        );
        assert_eq!(
            next_window_close_command(&[clean, running], true),
            WindowCloseCommand::PromptTab {
                tab_id: 4,
                step: CloseStep::AskToStopProcess
            }
        );
    }

    #[test]
    fn save_route_prefers_scratchpad_then_save_as_then_current_path() {
        assert_eq!(save_route(true, false), SaveRoute::Scratchpad);
        assert_eq!(save_route(true, true), SaveRoute::Scratchpad);
        assert_eq!(save_route(false, false), SaveRoute::SaveAs);
        assert_eq!(save_route(false, true), SaveRoute::WriteCurrent);
    }
}
