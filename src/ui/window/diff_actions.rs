//! Diff Mode wiring of the main window: starting a session, lazy per-tab
//! `DiffPage` instantiation, applying session results to the baseline store and
//! the UI, the Diff Mode keys, Create Baseline, inspection and Confirm.
//!
//! The session logic itself is `core::session`; presentation is `diff_page`.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::core::pending::{CloseTarget, ExternalCheck, PendingAction};
use crate::core::review_target::ReviewTarget;
use crate::core::session::DiffSession;
use crate::ui::dialogs::{self, Response};
use crate::ui::diff_page::DiffPage;
use crate::ui::diff_toolbar::DiffToolbarState;
use crate::ui::toast::ToastKind;

use super::tab::DocumentTab;
use super::{AppWindow, NO_CHANGES_LABEL, add_action, connect_button};

/// What should happen after the user confirms discarding accepted changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AfterDiscardReview {
    ReturnToEditor,
    ReturnToFolderCompare,
    SwapSides,
    Close(CloseTarget),
}

fn discard_review_body(target: AfterDiscardReview) -> String {
    let action = match target {
        AfterDiscardReview::ReturnToEditor => "return to editing",
        AfterDiscardReview::ReturnToFolderCompare => "close this review",
        AfterDiscardReview::SwapSides => "swap sides",
        AfterDiscardReview::Close(CloseTarget::Tab(_)) => "close this tab",
        AfterDiscardReview::Close(CloseTarget::Window) => "continue quitting",
    };
    format!("Accepted changes aren't confirmed yet. Discard them and {action}?")
}

fn discard_review_button(target: AfterDiscardReview) -> &'static str {
    match target {
        AfterDiscardReview::ReturnToEditor => "Discard and End Review",
        AfterDiscardReview::ReturnToFolderCompare => "Discard and Close Review",
        AfterDiscardReview::SwapSides => "Discard and Swap",
        AfterDiscardReview::Close(CloseTarget::Tab(_)) => "Discard and Close",
        AfterDiscardReview::Close(CloseTarget::Window) => "Discard and Quit",
    }
}

impl AppWindow {
    /// Connect the window-level Diff Mode header button, keys and action.
    /// Per-tab `DiffPage` toolbar buttons are connected lazily in
    /// `ensure_diff_page`.
    pub(super) fn connect_diff_actions(this: &Rc<Self>, diff_button: &gtk::Button) {
        connect_button(diff_button, this, |this| this.on_diff_button_clicked());
        add_action(&this.window, this, "enter-diff", |this| this.enter_diff());

        // Capture the review keys before read-only text views can consume them.
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-diff-keys"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let weak = Rc::downgrade(this);
            keys.connect_key_pressed(move |_, keyval, _, modifiers| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let Some(tab) = this.try_active_tab() else {
                    return glib::Propagation::Proceed;
                };
                // The sidebar, dialogs and popovers own their keyboard navigation.
                if (!tab.diff_active() && !tab.compare_active())
                    || this.window.visible_dialog().is_some()
                    || gtk::prelude::GtkWindowExt::focus(&this.window).is_some_and(|focus| {
                        this.explorer.is_sidebar_widget(&focus)
                            || focus.ancestor(gtk::Popover::static_type()).is_some()
                    })
                {
                    return glib::Propagation::Proceed;
                }

                // Review keys are plain shortcuts. Leave modified combinations
                // to the focused pane and the application accelerators. Caps
                // Lock and Num Lock are not significant modifiers.
                if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) {
                    return glib::Propagation::Proceed;
                }

                if tab.compare_active() {
                    if keyval == gdk::Key::F5 {
                        this.compare_refresh_for(&tab);
                        return glib::Propagation::Stop;
                    }
                    if tab
                        .compare
                        .borrow()
                        .as_ref()
                        .is_some_and(|c| c.summary_active())
                    {
                        if keyval == gdk::Key::Escape {
                            this.compare_close_review_for(&tab);
                            return glib::Propagation::Stop;
                        }
                        return glib::Propagation::Proceed;
                    }
                    if !tab.compare_review_active() {
                        return glib::Propagation::Proceed;
                    }
                    match keyval {
                        gdk::Key::Up => this.compare_focus_relative_for(&tab, -1),
                        gdk::Key::Down => this.compare_focus_relative_for(&tab, 1),
                        gdk::Key::Right => this.compare_accept_focused_for(&tab),
                        gdk::Key::Left => this.compare_undo_accept_for(&tab),
                        gdk::Key::Return | gdk::Key::KP_Enter => {
                            if !this.compare_toggle_inspection_for(&tab) {
                                return glib::Propagation::Proceed;
                            }
                        }
                        gdk::Key::Escape => {
                            if tab.is_inspecting() {
                                this.compare_toggle_inspection_for(&tab);
                            } else if tab
                                .compare
                                .borrow()
                                .as_ref()
                                .is_some_and(|c| c.folder_page.borrow().is_some())
                            {
                                this.confirm_discard_review_for(
                                    &tab,
                                    AfterDiscardReview::ReturnToFolderCompare,
                                );
                            } else {
                                this.tab_view.close_page(tab.page());
                            }
                        }
                        _ => return glib::Propagation::Proceed,
                    }
                    return glib::Propagation::Stop;
                }

                match keyval {
                    gdk::Key::Up => this.focus_relative_for(&tab, -1),
                    gdk::Key::Down => this.focus_relative_for(&tab, 1),
                    gdk::Key::Right => this.accept_focused_for(&tab),
                    gdk::Key::Left => this.undo_accept_for(&tab),
                    gdk::Key::Return | gdk::Key::KP_Enter => {
                        if !this.toggle_inspection_for(&tab) {
                            return glib::Propagation::Proceed;
                        }
                    }
                    gdk::Key::Escape => {
                        if tab.is_inspecting() {
                            this.toggle_inspection_for(&tab);
                        } else {
                            this.confirm_discard_review_for(
                                &tab,
                                AfterDiscardReview::ReturnToEditor,
                            );
                        }
                    }
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            });
        }
        this.window.add_controller(keys);
    }

    /// Lazily create and wire `tab`'s `DiffPage` on first Diff Mode entry.
    pub(super) fn ensure_diff_page(self: &Rc<Self>, tab: &Rc<DocumentTab>) -> Rc<DiffPage> {
        if let Some(diff) = tab.diff_page() {
            return diff;
        }
        let diff = DiffPage::new(self.behavior.borrow().clone().tab_width);
        tab.stack.add_named(&diff.root, Some("diff"));

        let connect_tab_btn =
            |button: &gtk::Button, action: fn(&Rc<AppWindow>, &Rc<DocumentTab>)| {
                let weak = Rc::downgrade(self);
                let weak_tab = Rc::downgrade(tab);
                button.connect_clicked(move |_| {
                    if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                        action(&this, &tab);
                    }
                });
            };

        connect_tab_btn(&diff.exit_button, |this, tab| {
            this.on_diff_exit_clicked_for(tab)
        });
        connect_tab_btn(&diff.inspect_button, |this, tab| {
            this.toggle_inspection_for(tab);
        });
        connect_tab_btn(&diff.accept_button, |this, tab| {
            this.accept_focused_for(tab)
        });
        connect_tab_btn(&diff.accept_all_button, |this, tab| {
            this.accept_all_for(tab)
        });
        connect_tab_btn(&diff.undo_button, |this, tab| this.undo_accept_for(tab));
        connect_tab_btn(&diff.previous_button, |this, tab| {
            this.focus_relative_for(tab, -1)
        });
        connect_tab_btn(&diff.next_button, |this, tab| {
            this.focus_relative_for(tab, 1)
        });

        Self::connect_diff_copy_signals(self, tab, &diff);
        *tab.diff.borrow_mut() = Some(diff.clone());
        diff
    }

    pub(super) fn enter_diff(self: &Rc<Self>) {
        let tab = self.active_tab();
        if tab.compare_active() {
            self.compare_refresh_for(&tab);
            return;
        }
        if tab.diff_active() {
            return;
        }
        // An untitled document has no path to key a baseline on. The header
        // button reads "Save As" and opens the file chooser; F5 does nothing.
        if tab.doc.borrow().path().is_none() {
            return;
        }

        // Saving is deferred until Confirm, so unsaved edits can be reviewed.
        self.check_external_for(&tab, ExternalCheck::EnterDiff);
    }

    /// Show `text` on the header button for one second, then let
    /// `update_diff_button` restore the label that fits the current state. A
    /// generation counter stops an older timer from ending a newer flash.
    fn flash_button_label(self: &Rc<Self>, text: &str) {
        let generation = self.flash.begin();
        self.diff_button.set_label(text);

        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(1), move || {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if this.flash.end(generation) {
                this.update_diff_button();
            }
        });
    }

    /// The header button saves an untitled document, creates a baseline when
    /// the file has none, and otherwise enters Diff Mode.
    fn on_diff_button_clicked(self: &Rc<Self>) {
        let tab = self.active_tab();
        if tab.doc.borrow().path().is_none() {
            self.save_as_then_for(&tab, None);
            return;
        }
        if tab.baseline_exists(&self.store)
            || self.diff_button.label().as_deref() == Some(super::REVIEW_LABEL)
        {
            self.enter_diff();
        } else {
            self.create_baseline_for(&tab);
        }
    }

    /// Create the first baseline from the saved document. A dirty document
    /// gets the usual Cancel / Save prompt. The user stays in the editor.
    pub(super) fn create_baseline_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        self.require_saved_for(tab, PendingAction::CreateBaseline);
    }

    pub(super) fn write_baseline_for(&self, tab: &DocumentTab) {
        let text = tab.doc.borrow().text().to_string();
        if self.store_baseline_for(tab, "Could not create baseline", &text)
            && self.is_active_tab(tab)
        {
            self.update_diff_button();
        }
    }

    /// Open the diff view for `tab`. The live side is the current editor text,
    /// saved or not. If the baseline already matches the live text, flash
    /// "No Changes" instead of entering Diff Mode.
    pub(super) fn start_diff_session_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let Some(path) = tab.canonical_path() else {
            return;
        };
        let live = tab.current_text();

        match self.store.read_for_canonical(&path) {
            Ok(None) => {
                if self.is_active_tab(tab) {
                    self.update_diff_button();
                }
                self.toast(ToastKind::Info, "Create a baseline first");
            }
            Ok(Some(baseline)) => {
                if baseline == live {
                    if self.is_active_tab(tab) {
                        self.flash_button_label(NO_CHANGES_LABEL);
                    }
                    return;
                }
                let diff = self.ensure_diff_page(tab);
                *tab.diff_state.borrow_mut() = Some(DiffSession::new(baseline, live));
                diff.set_document_path(Some(&path));
                diff.begin_review();
                tab.stack.set_visible_child_name("diff");
                self.render_diff_for(tab);
                diff.reset_scroll();
                tab.update_tab_page();
                tab.sync_mode_menu();
                self.reconcile_tab_chrome(tab);
            }
            Err(err) => {
                self.show_error("Could not read baseline", &err.to_string());
            }
        }
    }

    /// Re-render both panes for `tab`. The focused hunk, if any, is scrolled into view.
    fn render_diff_for(&self, tab: &DocumentTab) {
        let Some(diff) = tab.diff_page() else {
            return;
        };
        let state = tab.diff_state.borrow();
        let Some(session) = state.as_ref() else {
            return;
        };
        self.update_diff_timestamps_for(tab);
        diff.render(session);
        if self.is_active_tab(tab) {
            diff.active_left_view().grab_focus();
        }
    }

    /// Refresh the absolute times in both pane headers for `tab`.
    pub(super) fn update_diff_timestamps_for(&self, tab: &DocumentTab) {
        let Some(diff) = tab.diff_page() else {
            return;
        };
        let edited = tab.status_state.last_edit_wall();
        let left = edited.or_else(|| tab.doc.borrow().disk_mtime());
        diff.set_document_time(left, edited.is_some());

        let right = tab
            .canonical_path()
            .and_then(|path| self.store.mtime_for_canonical(&path));
        diff.set_baseline_time(right);
    }

    fn toggle_inspection_for(&self, tab: &DocumentTab) -> bool {
        self.change_session_for(tab, DiffSession::toggle_inspection)
    }

    /// Confirm discarding accepted changes before leaving Diff Mode, closing a
    /// tab, or quitting. A session with no accepted baseline change runs the
    /// target immediately.
    pub(super) fn confirm_discard_review_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        target: AfterDiscardReview,
    ) {
        if !tab.has_accepted_diff() {
            self.after_discard_review_for(tab, target);
            return;
        }

        let body = discard_review_body(target);
        let this = self.clone();
        let tab = tab.clone();
        dialogs::ask(
            &self.window,
            "Discard accepted changes?",
            &body,
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("discard", discard_review_button(target)),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response == "discard" {
                    this.after_discard_review_for(&tab, target);
                } else if let AfterDiscardReview::Close(target) = target {
                    this.cancel_close_for(target);
                }
            },
        );
    }

    fn after_discard_review_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        target: AfterDiscardReview,
    ) {
        match target {
            AfterDiscardReview::ReturnToEditor => self.close_diff_view_for(tab),
            AfterDiscardReview::ReturnToFolderCompare => self.compare_close_review_for(tab),
            AfterDiscardReview::SwapSides => self.compare_swap_sides_confirmed_for(tab),
            AfterDiscardReview::Close(target) => self.finish_close_for(tab, target),
        }
    }

    /// Persist `text` as the baseline for `tab`.
    fn store_baseline_for(&self, tab: &DocumentTab, heading: &str, text: &str) -> bool {
        let Some(path) = tab.canonical_path() else {
            self.show_error(heading, "The document has no saved path.");
            return false;
        };
        let target = ReviewTarget::Baseline { live_path: path };
        match target.commit(&self.store, text, None) {
            Ok(_) => {
                tab.invalidate_baseline_cache();
                true
            }
            Err(err) => {
                self.show_error(heading, &err.to_string());
                false
            }
        }
    }

    /// Commit `tab`'s accepted baseline to disk.
    fn commit_accepted_baseline_for(&self, tab: &DocumentTab) -> bool {
        let baseline = {
            let state = tab.diff_state.borrow();
            let Some(session) = state.as_ref() else {
                return true;
            };
            if !session.baseline_changed() {
                return true;
            }
            session.baseline().to_owned()
        };
        self.store_baseline_for(tab, "Could not write baseline", &baseline)
    }

    /// Run `change` on `tab`'s Diff Mode session and re-render both panes when
    /// it reports that the session changed.
    fn change_session_for(
        &self,
        tab: &DocumentTab,
        change: impl FnOnce(&mut DiffSession) -> bool,
    ) -> bool {
        let changed = tab.diff_state.borrow_mut().as_mut().is_some_and(change);
        if changed {
            self.render_diff_for(tab);
            self.update_title_for(tab);
        }
        changed
    }

    pub(super) fn accept_focused_for(&self, tab: &DocumentTab) {
        let mut error = None;
        self.change_session_for(tab, |session| match session.accept_focused() {
            Ok(changed) => changed,
            Err(err) => {
                error = Some(err);
                false
            }
        });
        if let Some(err) = error {
            self.show_error("Could not accept change", &err);
        }
    }

    fn accept_all_for(&self, tab: &DocumentTab) {
        self.change_session_for(tab, DiffSession::accept_all);
    }

    pub(super) fn undo_accept_for(&self, tab: &DocumentTab) {
        self.change_session_for(tab, DiffSession::undo);
    }

    pub(super) fn focus_relative_for(&self, tab: &DocumentTab, direction: i32) {
        let Some(diff) = tab.diff_page() else {
            return;
        };
        let previous = {
            let mut state = tab.diff_state.borrow_mut();
            let Some(session) = state.as_mut() else {
                return;
            };
            let previous = (session.focus(), session.inline_focus());
            if !session.focus_relative(direction) {
                return;
            }
            previous
        };

        let state = tab.diff_state.borrow();
        let session = state.as_ref().unwrap();
        if session.is_inspecting() {
            if (session.focus(), session.inline_focus()) != previous {
                diff.render(session);
            }
        } else {
            let toolbar = DiffToolbarState::for_session(session);
            diff.set_focus(session.diff(), session.focus(), toolbar.can_accept);
        }
    }

    /// The toolbar's idle inspection button is Back, not Close.
    fn on_diff_exit_clicked_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if tab.is_inspecting() && !tab.has_accepted_diff() {
            self.toggle_inspection_for(tab);
        } else {
            self.exit_diff_for(tab);
        }
    }

    /// Close an unchanged session, or commit pending accepts.
    pub(super) fn exit_diff_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if !tab.has_accepted_diff() {
            self.close_diff_view_for(tab);
            return;
        }

        self.require_saved_for(tab, PendingAction::ConfirmBaseline);
    }

    pub(super) fn confirm_diff_for(&self, tab: &DocumentTab) {
        if !self.commit_accepted_baseline_for(tab) {
            return;
        }
        let complete = tab
            .diff_state
            .borrow()
            .as_ref()
            .is_none_or(|session| session.diff().is_empty());
        if complete {
            self.close_diff_view_for(tab);
        } else {
            if let Some(diff) = tab.diff_page() {
                let mut state = tab.diff_state.borrow_mut();
                let session = state.as_mut().unwrap();
                session.mark_committed();
                diff.update_toolbar(DiffToolbarState::for_session(session));
                if self.is_active_tab(tab) {
                    diff.active_left_view().grab_focus();
                }
            }
            self.update_diff_timestamps_for(tab);
            self.update_title_for(tab);
            tab.refresh_baseline_differs(&self.store);
            self.refresh_explorer_diffs();
        }
    }

    pub(super) fn close_diff_view_for(&self, tab: &DocumentTab) {
        *tab.diff_state.borrow_mut() = None;
        tab.stack.set_visible_child_name("editor");
        tab.update_tab_page();
        tab.sync_mode_menu();
        self.reconcile_tab_chrome(tab);
        if self.is_active_tab(tab) {
            tab.editor_view.grab_focus();
        }
        self.refresh_explorer_diffs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discard_review_bodies_name_the_target_action() {
        for (target, action) in [
            (AfterDiscardReview::ReturnToEditor, "return to editing"),
            (
                AfterDiscardReview::Close(CloseTarget::Tab(1)),
                "close this tab",
            ),
            (
                AfterDiscardReview::Close(CloseTarget::Window),
                "continue quitting",
            ),
        ] {
            assert_eq!(
                discard_review_body(target),
                format!("Accepted changes aren't confirmed yet. Discard them and {action}?")
            );
        }
    }

    #[test]
    fn discard_review_buttons_are_specific() {
        assert_eq!(
            discard_review_button(AfterDiscardReview::ReturnToEditor),
            "Discard and End Review"
        );
        assert_eq!(
            discard_review_button(AfterDiscardReview::Close(CloseTarget::Tab(1))),
            "Discard and Close"
        );
        assert_eq!(
            discard_review_button(AfterDiscardReview::Close(CloseTarget::Window)),
            "Discard and Quit"
        );
    }
}
