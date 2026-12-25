//! Tab-visit history navigation, mouse side buttons, and the Alt-revealed
//! top-right corner overlay with `<` and `>` shortcuts.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use super::tab::{EDITOR_END_INSET, EDITOR_TOP_INSET, editor_top_offset};
use super::{AppWindow, add_action};

const MOUSE_BUTTON_BACK: u32 = 8;
const MOUSE_BUTTON_FORWARD: u32 = 9;

/// Window-level overlay hosting the Back/Forward buttons in the top-right
/// corner of the active tab's editing area while an Alt key is held.
pub(super) struct TabHistoryOverlay {
    pub(super) overlay: gtk::Overlay,
    pub(super) revealer: gtk::Revealer,
    #[cfg(test)]
    pub(super) back_button: gtk::Button,
    #[cfg(test)]
    pub(super) forward_button: gtk::Button,
}

impl TabHistoryOverlay {
    pub(super) fn new(tab_view: &adw::TabView) -> Self {
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(tab_view));
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);

        let make_button = |icon: &str, action: &str, label: &str| {
            let button = gtk::Button::from_icon_name(icon);
            button.set_action_name(Some(action));
            button.set_focus_on_click(false);
            button.set_can_focus(false);
            button.update_property(&[gtk::accessible::Property::Label(label)]);
            button
        };

        let back_button = make_button("go-previous-symbolic", "win.nav-back", "Go Back");
        let forward_button = make_button("go-next-symbolic", "win.nav-forward", "Go Forward");

        let pill = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        pill.add_css_class("linked");
        pill.add_css_class("based-tab-history-nav");
        pill.set_can_focus(false);
        pill.append(&back_button);
        pill.append(&forward_button);

        let revealer = gtk::Revealer::new();
        revealer.add_css_class("based-tab-history-revealer");
        revealer.set_child(Some(&pill));
        revealer.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        revealer.set_transition_duration(120);
        revealer.set_reveal_child(false);
        revealer.set_halign(gtk::Align::End);
        revealer.set_valign(gtk::Align::Start);
        revealer.set_margin_top(EDITOR_TOP_INSET);
        revealer.set_margin_end(EDITOR_END_INSET);
        revealer.set_can_focus(false);
        revealer.set_can_target(false);

        overlay.add_overlay(&revealer);

        Self {
            overlay,
            revealer,
            #[cfg(test)]
            back_button,
            #[cfg(test)]
            forward_button,
        }
    }

    fn set_revealed(&self, show: bool) {
        self.revealer.set_can_target(show);
        self.revealer.set_reveal_child(show);
    }
}

impl AppWindow {
    /// Wire the history actions, overlay shortcuts, and mouse side buttons.
    pub(super) fn connect_tab_history(this: &Rc<Self>) {
        add_action(&this.window, this, "nav-back", |this| {
            this.navigate_tab_history_back();
        });
        add_action(&this.window, this, "nav-forward", |this| {
            this.navigate_tab_history_forward();
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-tab-history-keys"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        keys.connect_key_pressed(move |_, key, _, state| {
            use gdk::ModifierType as Mod;

            // Match the translated symbol and allow the Shift used to type it.
            let modifiers = state & gtk::accelerator_get_default_mod_mask() & !Mod::SHIFT_MASK;
            if modifiers == Mod::ALT_MASK
                && let Some(this) = weak.upgrade()
                && this.tab_history_overlay.revealer.reveals_child()
                && this.window.visible_dialog().is_none()
            {
                let handled = match key {
                    gdk::Key::less => this.navigate_tab_history_back(),
                    gdk::Key::greater => this.navigate_tab_history_forward(),
                    _ => false,
                };
                if handled {
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        this.window.add_controller(keys);

        // Mouse side buttons: button 8 = Back, button 9 = Forward.
        let mouse_nav = gtk::GestureClick::new();
        mouse_nav.set_button(0);
        mouse_nav.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let weak = Rc::downgrade(this);
            mouse_nav.connect_pressed(move |gesture, _, _, _| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                if this.window.visible_dialog().is_some() {
                    return;
                }
                let handled = match gesture.current_button() {
                    MOUSE_BUTTON_BACK => this.navigate_tab_history_back(),
                    MOUSE_BUTTON_FORWARD => this.navigate_tab_history_forward(),
                    _ => false,
                };
                if handled {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            });
        }
        this.window.add_controller(mouse_nav);
    }

    fn tab_history_top_offset(&self) -> i32 {
        self.try_active_tab()
            .map(|tab| editor_top_offset(&tab.search_bar))
            .unwrap_or(0)
    }

    /// Refresh the history overlay once layout settles, such as after the
    /// Find/Replace search bar finishes allocating its new height.
    pub(super) fn schedule_tab_history_ui_update(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(this) = weak.upgrade() {
                this.update_tab_history_ui();
            }
        });
    }

    fn is_tab_history_eligible(&self, tab_id: u64) -> bool {
        match self.tab_entry_by_id(tab_id) {
            Some(super::tab::TabEntryRef::Live(tab)) => !tab.diff_active(),
            Some(super::tab::TabEntryRef::Shell(_)) => true,
            None => false,
        }
    }

    fn tab_history_targets(&self) -> (Option<u64>, Option<u64>) {
        let Some(active) = self.try_active_tab() else {
            return (None, None);
        };
        if active.diff_active() {
            return (None, None);
        }
        let history = self.tab_history.borrow();
        let back = history.peek_back(active.id, |id| self.is_tab_history_eligible(id));
        let forward = history.peek_forward(active.id, |id| self.is_tab_history_eligible(id));
        (back, forward)
    }

    /// Record an ordinary switch to `tab_id` unless we are currently replaying
    /// a Back or Forward step.
    pub(super) fn record_tab_visit(&self, tab_id: u64) {
        if !self.navigating_tab_history.get() {
            self.tab_history.borrow_mut().visit(tab_id);
        }
    }

    /// Remove a closed tab from the visit history.
    pub(super) fn remove_tab_from_history(&self, tab_id: u64) {
        self.tab_history.borrow_mut().remove(tab_id);
    }

    /// Reset history so the currently active tab is the sole visit.
    pub(super) fn reset_tab_history_to_active(&self) {
        let active_id = self.active_tab_entry_id();
        self.tab_history.borrow_mut().reset(active_id);
        self.update_tab_history_ui();
    }

    /// Step backward to the previous eligible visited tab.
    pub(super) fn navigate_tab_history_back(&self) -> bool {
        self.navigate_tab_history(false)
    }

    /// Step forward to the next eligible visited tab.
    pub(super) fn navigate_tab_history_forward(&self) -> bool {
        self.navigate_tab_history(true)
    }

    fn navigate_tab_history(&self, forward: bool) -> bool {
        let Some(active) = self.try_active_tab() else {
            return false;
        };
        if active.diff_active() {
            return false;
        }
        let target_id = {
            let mut history = self.tab_history.borrow_mut();
            if forward {
                history.go_forward(active.id, |id| self.is_tab_history_eligible(id))
            } else {
                history.go_back(active.id, |id| self.is_tab_history_eligible(id))
            }
        };
        let Some(target_id) = target_id else {
            return false;
        };
        let Some(target) = self.tab_entry_by_id(target_id) else {
            self.update_tab_history_ui();
            return false;
        };

        let prev = self.navigating_tab_history.replace(true);
        self.tab_view.set_selected_page(target.page());
        self.navigating_tab_history.set(prev);
        self.update_tab_history_ui();
        true
    }

    /// Refresh action sensitivity and overlay visibility.
    pub(super) fn update_tab_history_ui(&self) {
        let (back, forward) = self.tab_history_targets();
        self.set_action_enabled("nav-back", back.is_some());
        self.set_action_enabled("nav-forward", forward.is_some());
        self.update_tab_history_overlay_visibility();
    }

    pub(super) fn update_tab_history_overlay_visibility(&self) {
        let top_offset = self.tab_history_top_offset();
        self.tab_history_overlay
            .revealer
            .set_margin_top(top_offset + EDITOR_TOP_INSET);
        let (left, right) = self.alt_keys.get();
        let alt_held = left || right;
        let (back, forward) = self.tab_history_targets();
        let show = alt_held
            && (back.is_some() || forward.is_some())
            && self.window.visible_dialog().is_none();
        self.tab_history_overlay.set_revealed(show);
        self.sync_editor_scrollbar();
    }
}
