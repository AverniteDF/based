//! Status bar bookkeeping of the main window.
//!
//! `StatusState` holds everything the editor status bar needs besides the
//! widgets: the measured buffer text, the idle-refresh flag, the time of the
//! last user edit and the timer that keeps the "Last edit" text current. It
//! has no widget dependencies apart from the timer's `SourceId`, so its logic
//! is unit-tested without a display. The `AppWindow` methods below connect it
//! to the buffer and the status bar.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Instant, SystemTime};

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::core::elapsed;
use crate::core::textstats::{self, TextStats};

use super::AppWindow;
use super::tab::DocumentTab;

/// The buffer text last measured, with its whole-text stats.
struct Measured {
    text: glib::GString,
    stats: TextStats,
}

#[derive(Default)]
pub(super) struct StatusState {
    /// Dropped whenever the buffer changes, so cursor and selection moves
    /// reuse it instead of copying and rescanning the whole buffer.
    measured: RefCell<Option<Measured>>,
    /// When the user last edited the buffer since loading; `None` until the
    /// first edit.
    last_edit: Cell<Option<Instant>>,
    /// Wall-clock time of the most recent edit, for absolute display.
    last_edit_wall: Cell<Option<SystemTime>>,
    refresh_pending: Cell<bool>,
    /// The one-shot timer that refreshes the elapsed time.
    last_edit_timer: RefCell<Option<glib::SourceId>>,
}

impl Drop for StatusState {
    fn drop(&mut self) {
        self.cancel_timer();
    }
}

impl StatusState {
    /// The buffer changed: forget the measured text.
    pub fn invalidate_text(&self) {
        self.measured.replace(None);
    }

    /// Run `use_measured` on the buffer text and its stats. The text is read
    /// with `read_text` only when nothing is cached.
    pub fn measure<R>(
        &self,
        read_text: impl FnOnce() -> glib::GString,
        use_measured: impl FnOnce(&str, &TextStats) -> R,
    ) -> R {
        let mut cache = self.measured.borrow_mut();
        let measured = cache.get_or_insert_with(|| {
            let text = read_text();
            let stats = textstats::text_stats(text.as_str());
            Measured { text, stats }
        });
        use_measured(measured.text.as_str(), &measured.stats)
    }

    /// Ask for an idle refresh. True when the caller must schedule it, false
    /// when one is already pending.
    pub fn begin_refresh(&self) -> bool {
        !self.refresh_pending.replace(true)
    }

    pub fn end_refresh(&self) {
        self.refresh_pending.set(false);
    }

    pub fn note_edit(&self, now: Instant, wall: SystemTime) {
        self.last_edit.set(Some(now));
        self.last_edit_wall.set(Some(wall));
    }

    /// The wall-clock time of the most recent edit, if any.
    pub fn last_edit_wall(&self) -> Option<SystemTime> {
        self.last_edit_wall.get()
    }

    /// Forget the last edit and stop the refresh timer.
    pub fn clear_edit(&self) {
        self.last_edit.set(None);
        self.last_edit_wall.set(None);
        self.cancel_timer();
    }

    #[cfg(test)]
    pub fn has_edit(&self) -> bool {
        self.last_edit.get().is_some()
    }

    fn elapsed_secs(&self, now: Instant) -> Option<u64> {
        self.last_edit
            .get()
            .map(|at| now.saturating_duration_since(at).as_secs())
    }

    /// `31 seconds ago`, or `None` before the first edit.
    pub fn last_edit_text(&self, now: Instant) -> Option<String> {
        self.elapsed_secs(now).map(elapsed::format_elapsed)
    }

    /// Seconds until the "Last edit" text can next change, or `None` when
    /// there is no edit and so nothing to refresh.
    pub fn next_tick_secs(&self, now: Instant) -> Option<u32> {
        self.elapsed_secs(now).map(elapsed::next_refresh_secs)
    }

    /// Remember the pending timer, removing any earlier one.
    pub fn set_timer(&self, id: glib::SourceId) {
        if let Some(old) = self.last_edit_timer.replace(Some(id)) {
            old.remove();
        }
    }

    /// The timer has fired; forget its ID before scheduling another one.
    pub fn timer_fired(&self) {
        self.last_edit_timer.take();
    }

    pub(super) fn cancel_timer(&self) {
        if let Some(id) = self.last_edit_timer.take() {
            id.remove();
        }
    }
}

impl AppWindow {
    /// Track both Alt keys for the active editor's whitespace indicator.
    pub(super) fn connect_alt_indicator(this: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-alt-indicator"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        keys.connect_key_pressed(move |_, key, _, _| {
            if let Some(this) = weak.upgrade() {
                if key == gdk::Key::Escape
                    && this
                        .try_active_tab()
                        .is_some_and(|tab| tab.status.dismiss_whitespace_popover())
                {
                    return glib::Propagation::Stop;
                }
                this.update_indicator_alt_key(key, true);
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(this);
        keys.connect_key_released(move |_, key, _, _| {
            if let Some(this) = weak.upgrade() {
                this.update_indicator_alt_key(key, false);
            }
        });
        // A release can be delivered to another window after Alt+Tab.
        let weak = Rc::downgrade(this);
        this.window.connect_is_active_notify(move |window| {
            if !window.is_active()
                && let Some(this) = weak.upgrade()
            {
                this.clear_alt_held_ui();
            }
        });
        this.window.add_controller(keys);

        let outside = gtk::GestureClick::new();
        outside.set_name(Some("based-whitespace-outside-click"));
        outside.set_button(0);
        outside.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        outside.connect_pressed(move |gesture, _, x, y| {
            if let Some(this) = weak.upgrade()
                && let Some(tab) = this.try_active_tab()
            {
                tab.status
                    .dismiss_whitespace_popover_on_outside_click(gesture, x, y);
            }
        });
        this.window.add_controller(outside);

        // Swallow pointer clicks outside the non-modal read-only warning
        // at the raw event level so dismissing the warning never activates
        // the clicked control underneath, while leaving keyboard events
        // free to reach the editor.
        let warning_outside = gtk::EventControllerLegacy::new();
        warning_outside.set_name(Some("based-read-only-warning-outside-click"));
        warning_outside.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        let swallowed_button = Rc::new(Cell::new(None::<u32>));
        warning_outside.connect_event(move |controller, event| {
            match event.event_type() {
                gdk::EventType::ButtonPress => {
                    swallowed_button.set(None);
                    let Some(this) = weak.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    let Some(tab) = this.try_active_tab() else {
                        return glib::Propagation::Proceed;
                    };
                    let Some(window) = controller.widget() else {
                        return glib::Propagation::Proceed;
                    };
                    let Some((sx, sy)) = event.position() else {
                        return glib::Propagation::Proceed;
                    };
                    let (tx, ty) = window
                        .native()
                        .map_or((0.0, 0.0), |native| native.surface_transform());
                    let surface = event.surface();
                    if tab.status.dismiss_read_only_warning_at(
                        &window,
                        surface.as_ref(),
                        sx - tx,
                        sy - ty,
                    ) {
                        swallowed_button.set(
                            event
                                .downcast_ref::<gdk::ButtonEvent>()
                                .map(|button| button.button()),
                        );
                        return glib::Propagation::Stop;
                    }
                }
                gdk::EventType::ButtonRelease => {
                    if let Some(button) = event.downcast_ref::<gdk::ButtonEvent>()
                        && swallowed_button.get() == Some(button.button())
                    {
                        swallowed_button.set(None);
                        return glib::Propagation::Stop;
                    }
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        this.window.add_controller(warning_outside);
    }

    pub(super) fn clear_alt_held_ui(&self) {
        self.alt_keys.set((false, false));
        if let Some(tab) = self.try_active_tab() {
            tab.status.set_alt_held(false);
            tab.status.dismiss_whitespace_popover();
        }
        self.update_tab_history_overlay_visibility();
    }

    fn update_indicator_alt_key(&self, key: gdk::Key, pressed: bool) {
        let (mut left, mut right) = self.alt_keys.get();
        match key {
            gdk::Key::Alt_L => left = pressed,
            gdk::Key::Alt_R => right = pressed,
            _ => return,
        }
        let previous = self.alt_keys.replace((left, right));
        if (previous.0 || previous.1) != (left || right) {
            if let Some(tab) = self.try_active_tab() {
                tab.status.set_alt_held(left || right);
            }
            self.update_tab_history_overlay_visibility();
        }
    }

    /// Background windows have no periodic elapsed-time wakeups.
    pub(super) fn connect_status_activity(this: &Rc<Self>) {
        let weak = Rc::downgrade(this);
        this.window.connect_is_active_notify(move |window| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if let Some(tab) = this.try_active_tab() {
                if window.is_active() {
                    this.resume_last_edit_for(&tab);
                } else {
                    tab.status_state.cancel_timer();
                }
            }
        });
    }

    pub(super) fn resume_last_edit_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        self.update_last_edit_for(tab);
        if let Some(next) = tab.status_state.next_tick_secs(Instant::now()) {
            self.schedule_last_edit_tick_for(tab, next);
        }
    }

    /// Refresh a tab's editor status bar once, on idle, however many signals
    /// asked for it since the last refresh.
    pub(super) fn schedule_status_update_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if !tab.status_state.begin_refresh() {
            return;
        }
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::idle_add_local_once(move || {
            let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            tab.status_state.end_refresh();
            this.update_status_for(&tab);
        });
    }

    /// Refresh a tab's editor status bar from its buffer.
    pub(super) fn update_status_for(&self, tab: &DocumentTab) {
        let offset = tab.editor_buffer.cursor_position().max(0) as usize;
        let selected = tab.selection_offsets();
        let (stats, cursor, selection) = tab.status_state.measure(
            || tab.buffer_text(),
            |text, stats| {
                (
                    *stats,
                    textstats::cursor_position(text, offset),
                    selected.and_then(|(start, end)| textstats::selection_stats(text, start, end)),
                )
            },
        );
        tab.status.set_stats(&stats);
        tab.status.set_cursor(&cursor, selection.as_ref());
        tab.status.set_mode(tab.edit_mode());
        if self.is_active_tab(tab) {
            self.set_action_enabled(
                "find-next-trailing-whitespace",
                stats.has_trailing_whitespace,
            );
            self.set_action_enabled(
                "find-next-non-empty-blank-line",
                stats.has_non_empty_blank_line,
            );
            self.set_action_enabled("find-next-mixed-whitespace", stats.has_mixed_whitespace);
            self.set_action_enabled("find-next-mixed-indentation", stats.has_mixed_indentation);
        }
        self.update_last_edit_for(tab);
    }

    /// Refresh the "Last edit" field from the monotonic elapsed time.
    pub(super) fn update_last_edit_for(&self, tab: &DocumentTab) {
        let text = tab.status_state.last_edit_text(Instant::now());
        tab.status.set_last_edit(text.as_deref());
    }

    /// The user edited the buffer: restart the elapsed time and its timer.
    pub(super) fn note_edit_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        tab.status_state
            .note_edit(Instant::now(), SystemTime::now());
        // Only the active tab in an active window runs a periodic timer.
        if self.window.is_active() && self.is_active_tab(tab) {
            self.schedule_last_edit_tick_for(tab, 1);
        }
    }

    /// Hide the elapsed-time field after loading or saving a document.
    pub(super) fn clear_edit_for(&self, tab: &DocumentTab) {
        tab.status_state.clear_edit();
        self.update_last_edit_for(tab);
    }

    /// Refresh the "Last edit" field after `secs` seconds, then schedule the
    /// next refresh for the moment its text can change again.
    fn schedule_last_edit_tick_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, secs: u32) {
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let id = glib::timeout_add_seconds_local_once(secs, move || {
            let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            tab.status_state.timer_fired();
            this.update_last_edit_for(&tab);
            if this.window.is_active()
                && this.is_active_tab(&tab)
                && let Some(next) = tab.status_state.next_tick_secs(Instant::now())
            {
                this.schedule_last_edit_tick_for(&tab, next);
            }
        });
        tab.status_state.set_timer(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn no_edit_means_no_text_and_no_tick() {
        let state = StatusState::default();
        let now = Instant::now();
        assert_eq!(state.last_edit_text(now), None);
        assert_eq!(state.next_tick_secs(now), None);
        assert_eq!(state.last_edit_wall(), None);
        assert!(!state.has_edit());
    }

    #[test]
    fn last_edit_text_follows_the_elapsed_time() {
        let state = StatusState::default();
        let start = Instant::now();
        state.note_edit(start, SystemTime::UNIX_EPOCH);
        let at = |secs| start + Duration::from_secs(secs);
        assert_eq!(state.last_edit_text(start).as_deref(), Some("just now"));
        assert_eq!(
            state
                .last_edit_text(start + Duration::from_millis(999))
                .as_deref(),
            Some("just now")
        );
        assert_eq!(state.last_edit_text(at(1)).as_deref(), Some("1 second ago"));
        assert_eq!(
            state.last_edit_text(at(4)).as_deref(),
            Some("4 seconds ago")
        );
        assert_eq!(
            state.last_edit_text(at(300)).as_deref(),
            Some("5 minutes ago")
        );
        assert_eq!(state.next_tick_secs(at(4)), Some(1));
        assert_eq!(state.next_tick_secs(at(61)), Some(59));
    }

    #[test]
    fn a_new_edit_restarts_the_clock_and_clearing_removes_it() {
        let state = StatusState::default();
        let start = Instant::now();
        let wall = SystemTime::UNIX_EPOCH;
        state.note_edit(start, wall);
        let later = start + Duration::from_secs(120);
        let later_wall = wall + Duration::from_secs(120);
        state.note_edit(later, later_wall);
        assert_eq!(state.last_edit_text(later).as_deref(), Some("just now"));
        assert_eq!(state.last_edit_wall(), Some(later_wall));
        state.clear_edit();
        assert!(!state.has_edit());
        assert_eq!(state.last_edit_wall(), None);
        assert_eq!(state.last_edit_text(later), None);
    }

    #[test]
    fn the_buffer_text_is_read_once_until_invalidated() {
        let state = StatusState::default();
        let reads = Cell::new(0);
        let read = || {
            reads.set(reads.get() + 1);
            glib::GString::from("ab\ncd")
        };
        assert_eq!(state.measure(read, |_, stats| stats.lines), 2);
        assert_eq!(state.measure(read, |text, _| text.len()), 5);
        assert_eq!(reads.get(), 1);
        state.invalidate_text();
        state.measure(read, |_, _| ());
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn refreshes_are_coalesced() {
        let state = StatusState::default();
        assert!(state.begin_refresh());
        assert!(!state.begin_refresh());
        state.end_refresh();
        assert!(state.begin_refresh());
    }
}
