//! Editor Find, Replace and Go to Line.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};
use sourceview5::prelude::*;

use crate::core::textlines;
use crate::core::textstats::format_thousands;
use crate::ui::dialogs::{self, Response};
use crate::ui::theme;
use crate::ui::toast::ToastKind;

use super::tab::DocumentTab;
use super::{AppWindow, add_action};

/// Maximum length of a single-line selection that automatically pre-populates
/// the Find entry when Find or Replace is invoked.
const MAX_PREPOPULATE_CHARS: usize = 256;
const NO_MATCH_CLASS: &str = "based-search-no-match";

pub(super) struct SearchControls {
    pub(super) replacement: gtk::Entry,
    pub(super) match_case: gtk::ToggleButton,
    pub(super) whole_word: gtk::ToggleButton,
    pub(super) replace_toggle: gtk::ToggleButton,
    pub(super) match_count: gtk::Label,
    replace_row: gtk::Box,
    context: sourceview5::SearchContext,
    pub(super) settings: sourceview5::SearchSettings,
    /// Character offset where the current incremental search began.
    anchor_offset: Cell<i32>,
    /// Suppresses one incremental `buffer.select_range` after pre-populating
    /// `search_entry` from the editor selection so X11 primary selection stays
    /// on `search_entry` and typing replaces it cleanly.
    skip_next_incremental_select: Cell<bool>,
}

pub(super) fn build_search_bar(
    buffer: &sourceview5::Buffer,
) -> (gtk::SearchBar, gtk::SearchEntry, SearchControls) {
    let settings = sourceview5::SearchSettings::new();
    settings.set_wrap_around(true);
    settings.set_regex_enabled(false);
    settings.set_case_sensitive(false);
    settings.set_at_word_boundaries(false);

    let context = sourceview5::SearchContext::new(buffer, Some(&settings));
    context.set_highlight(false);

    let replace_toggle = gtk::ToggleButton::new();
    replace_toggle.set_icon_name("pan-end-symbolic");
    replace_toggle.add_css_class("flat");
    replace_toggle.set_tooltip_text(Some("Toggle Replace (Ctrl+H)"));

    let search_entry = gtk::SearchEntry::new();
    search_entry.set_placeholder_text(Some("Find in document"));
    search_entry.set_hexpand(true);

    let match_count = gtk::Label::new(None);
    match_count.add_css_class("dim-label");
    match_count.add_css_class("search-match-count");
    match_count.set_visible(false);

    let nav_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    nav_box.add_css_class("linked");
    let prev_button = gtk::Button::from_icon_name("go-up-symbolic");
    prev_button.set_tooltip_text(Some("Previous Match (Shift+Enter / Shift+F3)"));
    prev_button.set_action_name(Some("win.find-previous"));
    let next_button = gtk::Button::from_icon_name("go-down-symbolic");
    next_button.set_tooltip_text(Some("Next Match (Enter / F3)"));
    next_button.set_action_name(Some("win.find-next"));
    nav_box.append(&prev_button);
    nav_box.append(&next_button);

    let options_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    options_box.add_css_class("linked");
    let match_case = gtk::ToggleButton::with_label("Aa");
    match_case.set_tooltip_text(Some("Match Case"));
    let whole_word = gtk::ToggleButton::with_label("W");
    whole_word.set_tooltip_text(Some("Whole Word"));
    options_box.append(&match_case);
    options_box.append(&whole_word);

    let find_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    find_row.append(&replace_toggle);
    find_row.append(&search_entry);
    find_row.append(&match_count);
    find_row.append(&nav_box);
    find_row.append(&options_box);

    let replacement = gtk::Entry::new();
    replacement.set_placeholder_text(Some("Replace with"));
    replacement.set_hexpand(true);
    let replace_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    replace_row.append(&replacement);
    for (label, tooltip, action) in [
        (
            "Replace",
            "Replace current match (Enter)",
            "win.replace-one",
        ),
        (
            "Replace All",
            "Replace all matches (Ctrl+Enter)",
            "win.replace-all",
        ),
    ] {
        let button = gtk::Button::with_label(label);
        button.set_tooltip_text(Some(tooltip));
        button.set_action_name(Some(action));
        replace_row.append(&button);
    }
    replace_row.set_visible(false);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&find_row);
    content.append(&replace_row);

    let search_bar = gtk::SearchBar::new();
    search_bar.set_child(Some(&content));
    search_bar.set_search_mode(false);
    search_bar.set_show_close_button(true);

    (
        search_bar,
        search_entry,
        SearchControls {
            replacement,
            match_case,
            whole_word,
            replace_toggle,
            match_count,
            replace_row,
            context,
            settings,
            anchor_offset: Cell::new(0),
            skip_next_incremental_select: Cell::new(false),
        },
    )
}

impl AppWindow {
    /// Connect window-level Find, Replace, Go to Line actions and Escape key.
    pub(super) fn connect_search(this: &Rc<Self>) {
        let window = &this.window;
        add_action(window, this, "find", |this| this.open_search_bar(false));
        add_action(window, this, "find-next", |this| this.find_next());
        add_action(window, this, "find-previous", |this| this.find_previous());
        add_action(window, this, "replace", |this| this.open_search_bar(true));
        add_action(window, this, "replace-one", |this| this.replace_one());
        add_action(window, this, "replace-all", |this| this.replace_all());
        add_action(window, this, "goto-line", |this| this.show_goto_line());

        // Escape closes the active tab's search bar from any focus target.
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-search-keys"));
        keys.set_propagation_phase(gtk::PropagationPhase::Bubble);
        {
            let weak = Rc::downgrade(this);
            keys.connect_key_pressed(move |_, key, _, _| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let Some(tab) = this.try_active_tab() else {
                    return glib::Propagation::Proceed;
                };
                if key != gdk::Key::Escape
                    || this.window.visible_dialog().is_some()
                    || gtk::prelude::GtkWindowExt::focus(&this.window)
                        .is_some_and(|focus| focus.ancestor(gtk::Popover::static_type()).is_some())
                {
                    return glib::Propagation::Proceed;
                }
                if tab.markdown_active() {
                    if let Some(md) = tab.markdown_page()
                        && md.is_search_open()
                    {
                        md.close_search();
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                if !tab.search_bar.is_search_mode() {
                    return glib::Propagation::Proceed;
                }
                tab.search_bar.set_search_mode(false);
                active_search_target(&tab).0.grab_focus();
                glib::Propagation::Stop
            });
        }
        this.window.add_controller(keys);
    }

    /// Connect per-tab search bar widgets and signals.
    pub(super) fn connect_tab_search(this: &Rc<Self>, tab: &Rc<DocumentTab>) {
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.search_entry.connect_changed(move |entry| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    let text = entry.text();
                    let query = (!text.is_empty()).then_some(text.as_str());
                    tab.search_controls.settings.set_search_text(query);
                    update_match_count_for(&tab);
                    if this.is_active_tab(&tab) {
                        this.update_search_actions();
                    }
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.search_entry.connect_search_changed(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    if this.is_active_tab(&tab) {
                        this.update_search_actions();
                    }
                    if tab
                        .search_controls
                        .skip_next_incremental_select
                        .replace(false)
                    {
                        update_match_count_for(&tab);
                        return;
                    }
                    find_incremental_for(&tab);
                }
            });
        }
        {
            let weak_tab = Rc::downgrade(tab);
            tab.search_entry.connect_activate(move |_| {
                if let Some(tab) = weak_tab.upgrade() {
                    find_next_for(&tab);
                }
            });
        }
        {
            let entry_keys = gtk::EventControllerKey::new();
            entry_keys.set_name(Some("based-search-entry-keys"));
            entry_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak_tab = Rc::downgrade(tab);
            entry_keys.connect_key_pressed(move |_, key, _, modifiers| {
                let active_mods = modifiers & gtk::accelerator_get_default_mod_mask();
                if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                    && active_mods == gdk::ModifierType::SHIFT_MASK
                    && let Some(tab) = weak_tab.upgrade()
                {
                    find_previous_for(&tab);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            tab.search_entry.add_controller(entry_keys);
        }
        {
            let weak_tab = Rc::downgrade(tab);
            tab.search_entry.connect_stop_search(move |_| {
                if let Some(tab) = weak_tab.upgrade() {
                    tab.search_bar.set_search_mode(false);
                    active_search_target(&tab).0.grab_focus();
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.search_bar
                .connect_search_mode_enabled_notify(move |bar| {
                    if let Some(tab) = weak_tab.upgrade() {
                        let active = bar.is_search_mode();
                        let log_active = tab.process_log_active();
                        tab.search_controls
                            .context
                            .set_highlight(active && !log_active);
                        if let Some(log) = tab.process_log_view() {
                            log.search_context.set_highlight(active && log_active);
                        }
                        if active {
                            update_match_count_for(&tab);
                        } else {
                            tab.search_entry.remove_css_class(NO_MATCH_CLASS);
                        }
                    }
                    if let Some(this) = weak.upgrade() {
                        this.update_tab_history_ui();
                        this.schedule_tab_history_ui_update();
                    }
                });
        }
        {
            // `GtkSearchBar` animates its internal revealer; refresh once the
            // reveal finishes so the overlay and visible Spelling popover use
            // the final height rather than an intermediate allocation.
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            if let Some(revealer) = tab
                .search_bar
                .first_child()
                .and_then(|child| child.downcast::<gtk::Revealer>().ok())
            {
                revealer.connect_child_revealed_notify(move |_| {
                    if let Some(tab) = weak_tab.upgrade()
                        && tab.editor_spelling_menu.is_visible()
                    {
                        tab.sync_spelling_menu_anchor();
                    }
                    if let Some(this) = weak.upgrade() {
                        this.update_tab_history_ui();
                    }
                });
            }
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.search_controls
                .context
                .connect_occurrences_count_notify(move |_| {
                    if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                        update_match_count_for(&tab);
                        if this.is_active_tab(&tab) {
                            this.update_search_actions();
                        }
                    }
                });
        }
        {
            let weak_tab = Rc::downgrade(tab);
            tab.editor_buffer.connect_mark_set(move |_, _, mark| {
                if matches!(mark.name().as_deref(), Some("insert" | "selection_bound"))
                    && let Some(tab) = weak_tab.upgrade()
                    && tab.search_bar.is_search_mode()
                {
                    update_match_count_for(&tab);
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.search_controls
                .replace_toggle
                .connect_toggled(move |toggle| {
                    let Some(tab) = weak_tab.upgrade() else {
                        return;
                    };
                    let show = toggle.is_active() && !tab.flags.read_only.get();
                    tab.search_controls.replace_row.set_visible(show);
                    toggle.set_icon_name(if show {
                        "pan-down-symbolic"
                    } else {
                        "pan-end-symbolic"
                    });
                    if !show && tab.search_bar.is_search_mode() {
                        tab.search_entry.grab_focus();
                    }
                    if let Some(this) = weak.upgrade() {
                        this.schedule_tab_history_ui_update();
                    }
                });
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.search_controls
                .match_case
                .connect_toggled(move |toggle| {
                    if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                        tab.search_controls
                            .settings
                            .set_case_sensitive(toggle.is_active());
                        update_match_count_for(&tab);
                        if this.is_active_tab(&tab) {
                            this.update_search_actions();
                        }
                        find_incremental_for(&tab);
                    }
                });
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.search_controls
                .whole_word
                .connect_toggled(move |toggle| {
                    if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                        tab.search_controls
                            .settings
                            .set_at_word_boundaries(toggle.is_active());
                        update_match_count_for(&tab);
                        if this.is_active_tab(&tab) {
                            this.update_search_actions();
                        }
                        find_incremental_for(&tab);
                    }
                });
        }
        {
            let weak = Rc::downgrade(this);
            tab.search_controls.replacement.connect_activate(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.replace_one();
                }
            });
        }
        {
            let replace_keys = gtk::EventControllerKey::new();
            replace_keys.set_name(Some("based-replace-entry-keys"));
            replace_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(this);
            replace_keys.connect_key_pressed(move |_, key, _, modifiers| {
                let active_mods = modifiers & gtk::accelerator_get_default_mod_mask();
                if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                    && active_mods == gdk::ModifierType::CONTROL_MASK
                    && let Some(this) = weak.upgrade()
                {
                    this.replace_all();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            tab.search_controls.replacement.add_controller(replace_keys);
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.stack.connect_visible_child_name_notify(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    if tab.diff_active() {
                        tab.search_bar.set_search_mode(false);
                        tab.search_controls.context.set_highlight(false);
                        if let Some(log) = tab.process_log_view() {
                            log.search_context.set_highlight(false);
                        }
                    }
                    if this.is_active_tab(&tab) {
                        this.sync_markdown_action();
                        this.sync_editing_actions_for(&tab);
                        this.update_search_actions();
                    }
                }
            });
        }

        sync_search_match_style(&tab.search_controls.context);
        {
            let weak_tab = Rc::downgrade(tab);
            theme::on_change(move || {
                let Some(tab) = weak_tab.upgrade() else {
                    return false;
                };
                sync_search_match_style(&tab.search_controls.context);
                if let Some(log) = tab.process_log_view() {
                    sync_search_match_style(&log.search_context);
                }
                true
            });
        }
    }

    fn open_search_bar(&self, show_replace: bool) {
        let tab = self.active_tab();
        if tab.diff_active() {
            return;
        }
        if tab.markdown_active() {
            if !show_replace && let Some(md) = tab.markdown_page() {
                md.open_search();
            }
            return;
        }
        if show_replace && tab.flags.read_only.get() {
            return;
        }
        let was_open = tab.search_bar.is_search_mode();
        let prepopulated = prepopulate_from_selection_for(&tab);
        let focus_replace =
            show_replace && was_open && !prepopulated && !tab.search_entry.text().is_empty();

        tab.search_controls.replace_toggle.set_active(show_replace);
        tab.search_controls.replace_row.set_visible(show_replace);
        tab.search_bar.set_search_mode(true);
        active_search_target(&tab).2.set_highlight(true);

        if focus_replace {
            tab.search_controls.replacement.grab_focus();
            tab.search_controls.replacement.select_region(0, -1);
        } else {
            tab.search_entry.grab_focus();
            tab.search_entry.select_region(0, -1);
        }
        update_match_count_for(&tab);
        self.update_search_actions();
    }

    pub(super) fn update_search_actions(&self) {
        let Some(tab) = self.try_active_tab() else {
            return;
        };
        let markdown_active = tab.markdown_active();
        let in_text_view = !tab.diff_active() && !markdown_active;
        let editable = in_text_view && !tab.process_log_active() && !tab.flags.read_only.get();
        let has_query = !tab.search_entry.text().is_empty();
        let has_matches = has_query && active_search_target(&tab).2.occurrences_count() != 0;

        for (name, enabled) in [
            ("find", in_text_view || markdown_active),
            (
                "find-next",
                (in_text_view && has_matches) || markdown_active,
            ),
            (
                "find-previous",
                (in_text_view && has_matches) || markdown_active,
            ),
            ("replace", editable),
            ("replace-one", editable && has_matches),
            ("replace-all", editable && has_matches),
            ("goto-line", in_text_view),
        ] {
            self.set_action_enabled(name, enabled);
        }
        tab.search_controls.replace_toggle.set_sensitive(editable);
        if !editable && tab.search_controls.replace_toggle.is_active() {
            tab.search_controls.replace_toggle.set_active(false);
        }
        tab.search_controls.replacement.set_sensitive(editable);
    }

    fn replace_one(&self) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.flags.read_only.get() || tab.search_entry.text().is_empty() {
            return;
        }
        let buffer = &tab.editor_buffer;
        let matched = buffer.selection_bounds().filter(|(start, end)| {
            tab.search_controls
                .context
                .forward(start)
                .is_some_and(|(a, b, wrapped)| {
                    !wrapped && a.offset() == start.offset() && b.offset() == end.offset()
                })
        });
        if matched.is_some() {
            let replacement = tab.search_controls.replacement.text();
            tab.begin_editor_action();
            buffer.delete_selection(true, true);
            buffer.insert_at_cursor(&replacement);
            find_next_for(&tab);
            buffer.end_user_action();
            return;
        }
        find_next_for(&tab);
    }

    fn replace_all(&self) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.flags.read_only.get() || tab.search_entry.text().is_empty() {
            return;
        }
        let buffer = &tab.editor_buffer;
        let replacement = tab.search_controls.replacement.text();
        let mut matches = Vec::new();
        let mut iter = buffer.start_iter();
        while let Some((start, end, wrapped)) = tab.search_controls.context.forward(&iter) {
            if wrapped || start.offset() < iter.offset() {
                break;
            }
            matches.push((start.offset(), end.offset()));
            if end.offset() <= iter.offset() {
                break;
            }
            iter = end;
        }
        if !matches.is_empty() {
            tab.begin_editor_action();
            for &(start, end) in matches.iter().rev() {
                let mut start = buffer.iter_at_offset(start);
                let mut end = buffer.iter_at_offset(end);
                buffer.delete(&mut start, &mut end);
                buffer.place_cursor(&start);
                buffer.insert_at_cursor(&replacement);
            }
            buffer.end_user_action();
            tab.editor_view.scroll_mark_onscreen(&buffer.get_insert());
        }
        let count = matches.len();
        self.toast(
            ToastKind::Info,
            &format!(
                "Replaced {} {}",
                format_thousands(count),
                if count == 1 { "match" } else { "matches" }
            ),
        );
    }

    fn show_goto_line(self: &Rc<Self>) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.markdown_active() {
            return;
        }

        let (_, buffer, _) = active_search_target(&tab);
        let line_count = buffer.line_count().max(1);
        let current_line = buffer.iter_at_offset(buffer.cursor_position()).line() + 1;

        let entry = gtk::Entry::new();
        entry.set_input_purpose(gtk::InputPurpose::Digits);
        entry.set_text(&current_line.to_string());
        entry.set_activates_default(true);

        let dialog = dialogs::build(
            "Go to Line",
            &format!("Enter a line number from 1 to {line_count}."),
            &[
                Response::new("cancel", "Cancel"),
                Response::suggested("go", "Go"),
            ],
            "go",
            "cancel",
        );
        dialog.set_extra_child(Some(&entry));
        dialog.set_focus(Some(&entry));

        let this = self.clone();
        dialogs::choose(&dialog, &self.window, move |response| {
            if response != "go" {
                return;
            }
            match parse_goto_line(&entry.text(), line_count) {
                Some(line) => go_to_line_for(&tab, line),
                None => {
                    this.toast(
                        ToastKind::Error,
                        &format!("Enter a line number from 1 to {line_count}"),
                    );
                }
            }
        });
    }

    pub(super) fn find_next(&self) {
        let tab = self.active_tab();
        if tab.markdown_active() {
            if let Some(md) = tab.markdown_page() {
                md.find_next();
            }
            return;
        }
        find_next_for(&tab);
    }

    pub(super) fn find_previous(&self) {
        let tab = self.active_tab();
        if tab.markdown_active() {
            if let Some(md) = tab.markdown_page() {
                md.find_previous();
            }
            return;
        }
        find_previous_for(&tab);
    }
}

fn active_search_target(
    tab: &DocumentTab,
) -> (
    sourceview5::View,
    sourceview5::Buffer,
    sourceview5::SearchContext,
) {
    if tab.process_log_active()
        && let Some(log) = tab.process_log_view()
    {
        return (
            log.view.clone(),
            log.buffer.clone(),
            log.search_context.clone(),
        );
    }
    (
        tab.editor_view.clone(),
        tab.editor_buffer.clone(),
        tab.search_controls.context.clone(),
    )
}

fn prepopulate_from_selection_for(tab: &DocumentTab) -> bool {
    let (_, buffer, _) = active_search_target(tab);
    if let Some((start, end)) = buffer.selection_bounds() {
        let selected = buffer.text(&start, &end, false);
        if is_prepopulatable_selection(&selected) {
            tab.search_controls.anchor_offset.set(start.offset());
            if tab.search_entry.text().as_str() != selected.as_str() {
                tab.search_controls.skip_next_incremental_select.set(true);
                tab.search_entry.set_text(&selected);
            }
            return true;
        }
        tab.search_controls.anchor_offset.set(start.offset());
        return false;
    }
    tab.search_controls
        .anchor_offset
        .set(buffer.cursor_position());
    false
}

pub(super) fn update_match_count_for(tab: &DocumentTab) {
    let has_query = !tab.search_entry.text().is_empty();
    if !has_query || !tab.search_bar.is_search_mode() {
        tab.search_controls.match_count.set_visible(false);
        tab.search_entry.remove_css_class(NO_MATCH_CLASS);
        return;
    }
    let (_, buffer, context) = active_search_target(tab);
    let total = context.occurrences_count();
    if total < 0 {
        tab.search_entry.remove_css_class(NO_MATCH_CLASS);
        return;
    }
    if total == 0 {
        tab.search_controls.match_count.set_text("No matches");
        tab.search_controls.match_count.set_visible(true);
        tab.search_entry.add_css_class(NO_MATCH_CLASS);
        return;
    }
    tab.search_entry.remove_css_class(NO_MATCH_CLASS);
    let position = buffer
        .selection_bounds()
        .map(|(start, end)| context.occurrence_position(&start, &end))
        .filter(|&pos| pos > 0);
    let label = format_match_count(position, total);
    tab.search_controls.match_count.set_text(&label);
    tab.search_controls.match_count.set_visible(true);
}

fn go_to_line_for(tab: &DocumentTab, line: i32) {
    let (view, buffer, _) = active_search_target(tab);
    let line_count = buffer.line_count().max(1);
    let index = line.clamp(1, line_count) - 1;
    if let Some(mut iter) = buffer.iter_at_line(index) {
        buffer.place_cursor(&iter);
        view.scroll_to_iter(&mut iter, 0.1, true, 0.0, 0.5);
    }
    view.grab_focus();
}

fn find_incremental_for(tab: &DocumentTab) {
    if tab.diff_active() || tab.search_entry.text().is_empty() {
        return;
    }
    let (_, buffer, context) = active_search_target(tab);
    let clamped = tab
        .search_controls
        .anchor_offset
        .get()
        .clamp(0, buffer.char_count());
    let start = buffer.iter_at_offset(clamped);
    if let Some((match_start, match_end, _)) = context.forward(&start) {
        select_match_for(tab, match_start, match_end);
    }
    update_match_count_for(tab);
}

fn find_next_for(tab: &DocumentTab) {
    if tab.diff_active() || tab.search_entry.text().is_empty() {
        return;
    }
    let (_, buffer, context) = active_search_target(tab);
    let start = buffer
        .selection_bounds()
        .map(|(_, end)| end)
        .unwrap_or_else(|| buffer.iter_at_offset(buffer.cursor_position()));
    if let Some((match_start, match_end, _)) = context.forward(&start) {
        tab.search_controls.anchor_offset.set(match_start.offset());
        select_match_for(tab, match_start, match_end);
    }
    update_match_count_for(tab);
}

fn find_previous_for(tab: &DocumentTab) {
    if tab.diff_active() || tab.search_entry.text().is_empty() {
        return;
    }
    let (_, buffer, context) = active_search_target(tab);
    let start = buffer
        .selection_bounds()
        .map(|(start, _)| start)
        .unwrap_or_else(|| buffer.iter_at_offset(buffer.cursor_position()));
    if let Some((match_start, match_end, _)) = context.backward(&start) {
        tab.search_controls.anchor_offset.set(match_start.offset());
        select_match_for(tab, match_start, match_end);
    }
    update_match_count_for(tab);
}

fn select_match_for(tab: &DocumentTab, match_start: gtk::TextIter, match_end: gtk::TextIter) {
    let (view, buffer, _) = active_search_target(tab);
    buffer.select_range(&match_start, &match_end);
    let mut iter = match_start;
    view.scroll_to_iter(&mut iter, 0.1, false, 0.0, 0.3);
}

/// Ensure `SearchContext` always has a valid match style, even when a user
/// theme's `scheme.xml` omits `search-match`.
pub(super) fn sync_search_match_style(context: &sourceview5::SearchContext) {
    let current = theme::current();
    let has_own = current
        .scheme
        .as_ref()
        .and_then(|scheme| scheme.style("search-match"))
        .is_some();
    if has_own {
        context.set_match_style(None);
        return;
    }
    let fallback_id = if current.dark { "dark" } else { "light" };
    let fallback = theme::catalog()
        .into_iter()
        .find(|entry| entry.id == fallback_id)
        .and_then(|entry| entry.scheme.as_ref()?.style("search-match"));
    context.set_match_style(fallback.as_ref());
}

fn is_prepopulatable_selection(text: &str) -> bool {
    !text.is_empty() && !textlines::has_break(text) && text.chars().count() <= MAX_PREPOPULATE_CHARS
}

fn format_match_count(position: Option<i32>, total: i32) -> String {
    let total_text = format_thousands(total.max(0) as usize);
    match position {
        Some(pos) if pos > 0 => format!("{} of {total_text}", format_thousands(pos as usize)),
        _ => format!(
            "{total_text} {}",
            if total == 1 { "match" } else { "matches" }
        ),
    }
}

fn parse_goto_line(text: &str, line_count: i32) -> Option<i32> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let line = text.parse::<u64>().unwrap_or(u64::MAX);
    (line > 0).then(|| line.min(line_count.max(1) as u64) as i32)
}

#[cfg(test)]
mod tests {
    use super::{format_match_count, is_prepopulatable_selection, parse_goto_line};

    #[test]
    fn goto_line_parsing_clamps_and_rejects_invalid_input() {
        assert_eq!(parse_goto_line("3", 10), Some(3));
        assert_eq!(parse_goto_line(" 3 ", 10), Some(3));
        assert_eq!(parse_goto_line("10", 10), Some(10));
        assert_eq!(parse_goto_line("11", 10), Some(10));
        assert_eq!(parse_goto_line("999999999999999999999999", 10), Some(10));
        assert_eq!(parse_goto_line("0", 10), None);
        assert_eq!(parse_goto_line("-1", 10), None);
        assert_eq!(parse_goto_line("1.5", 10), None);
        assert_eq!(parse_goto_line("abc", 10), None);
        assert_eq!(parse_goto_line("", 10), None);
    }

    #[test]
    fn prepopulate_accepts_short_single_line_selections_only() {
        assert!(!is_prepopulatable_selection(""));
        assert!(is_prepopulatable_selection("hello world"));
        assert!(!is_prepopulatable_selection("line 1\nline 2"));
        assert!(!is_prepopulatable_selection("line 1\r\nline 2"));
        assert!(!is_prepopulatable_selection("line 1\u{2029}line 2"));
        assert!(is_prepopulatable_selection(&"a".repeat(256)));
        assert!(!is_prepopulatable_selection(&"a".repeat(257)));
    }

    #[test]
    fn match_count_formats_position_and_total() {
        assert_eq!(format_match_count(Some(3), 12), "3 of 12");
        assert_eq!(format_match_count(Some(1000), 2500), "1,000 of 2,500");
        assert_eq!(format_match_count(None, 1), "1 match");
        assert_eq!(format_match_count(None, 5), "5 matches");
    }
}
