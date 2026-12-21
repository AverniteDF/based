//! Editing, session restoration and scratchpad autosave settings.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

use crate::core::behavior::{Behavior, MAX_SPACES_PER_INDENT, MAX_TAB_WIDTH, ScratchpadAutosave};
use crate::core::indent::IndentStyle;
use crate::ui::spelling;
use crate::ui::toast::{self, ToastKind};

use super::cleanup_dialog::settings_page;

/// Maximum width, in characters, of the language names inside the picker
/// popover and of the selected descriptor in the Behavior row.
const SPELL_LANGUAGE_POPOVER_MAX_CHARS: i32 = 48;
const SPELL_LANGUAGE_ROW_MAX_CHARS: i32 = 24;
/// Vertical ceiling for the scrolled language list inside the Behavior dialog
/// so the popover stays compact and always fits inside the dialog window.
const SPELL_LANGUAGE_LIST_HEIGHT: i32 = 260;

fn configure_spell_language_label(label: &gtk::Label, max_width_chars: i32) {
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(max_width_chars);
    label.set_valign(gtk::Align::Center);
    // GtkButton / GtkMenuButton apply bold text by default in libadwaita;
    // keep language descriptors regular weight like AdwComboRow labels.
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Normal));
    label.set_attributes(Some(&attrs));
}

struct SpellLanguageOption {
    code: Option<String>,
    name: String,
    name_lower: String,
    button: gtk::Button,
    check: gtk::Image,
}

/// Build the **Spell Check Language** row using an `adw::ActionRow` with a
/// plain `gtk::MenuButton` + `gtk::Popover` we own directly, mirroring the
/// **Run Script** popover: a plain `Filter` entry (no icons), Esc
/// clear-then-close, Up/Down row traversal with wraparound, stable width and
/// height while filtering, and a **No matching languages** placeholder.
type SyncLanguageFn = Rc<dyn Fn(Option<&str>)>;

fn build_spell_language_row(
    languages: &[spelling::SpellLanguage],
    initial_code: Option<&str>,
    on_select: impl Fn(Option<String>) + 'static,
) -> (adw::ActionRow, SyncLanguageFn) {
    let row = adw::ActionRow::builder()
        .title("Spell Check Language")
        .subtitle("Offer suggestions for the selected word in the editor context menu.")
        .build();

    let value_label = gtk::Label::new(None);
    configure_spell_language_label(&value_label, SPELL_LANGUAGE_ROW_MAX_CHARS);
    let arrow = gtk::Image::from_icon_name("pan-down-symbolic");
    let suffix_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    suffix_box.set_valign(gtk::Align::Center);
    suffix_box.append(&value_label);
    suffix_box.append(&arrow);

    let popover = gtk::Popover::new();
    popover.set_has_arrow(false);
    popover.set_position(gtk::PositionType::Bottom);
    popover.set_halign(gtk::Align::End);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    popover.set_child(Some(&content));
    // Parent to `row` (not `suffix_box`) and anchor via `pointing_to` so the
    // visible popover never affects `suffix_box`'s alignment in the row, and
    // there is no MenuButton to acquire a `:checked` highlight while open.
    popover.set_parent(&row);
    {
        let pop_weak = popover.downgrade();
        row.connect_destroy(move |_| {
            if let Some(pop) = pop_weak.upgrade() {
                pop.unparent();
            }
        });
    }

    let filter_entry = gtk::Entry::builder()
        .placeholder_text("Filter")
        .hexpand(true)
        .build();
    content.append(&filter_entry);

    let list_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .build();
    let empty_label = gtk::Label::builder()
        .label("No matching languages")
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .visible(false)
        .build();
    empty_label.add_css_class("dim-label");
    list_box.append(&empty_label);

    let mut choices: Vec<(Option<String>, String)> = Vec::with_capacity(languages.len() + 1);
    choices.push((None, "Off".to_string()));
    for language in languages {
        choices.push((Some(language.code.clone()), language.name.clone()));
    }

    let options: Rc<Vec<SpellLanguageOption>> = Rc::new(
        choices
            .into_iter()
            .map(|(code, name)| {
                let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let label = gtk::Label::new(Some(&name));
                configure_spell_language_label(&label, SPELL_LANGUAGE_POPOVER_MAX_CHARS);
                let check = gtk::Image::from_icon_name("object-select-symbolic");
                check.set_opacity(0.0);
                row_box.append(&label);
                row_box.append(&check);

                let button = gtk::Button::builder()
                    .child(&row_box)
                    .halign(gtk::Align::Fill)
                    .build();
                button.add_css_class("flat");
                list_box.append(&button);

                SpellLanguageOption {
                    code,
                    name_lower: name.to_lowercase(),
                    name,
                    button,
                    check,
                }
            })
            .collect(),
    );

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .max_content_height(SPELL_LANGUAGE_LIST_HEIGHT)
        .child(&list_box)
        .build();
    content.append(&scroller);

    // Lock both width and height to the popover's actual allocated size on the
    // first rendered frame while open, disabling natural-size propagation so
    // GTK4 cannot shrink or grow any edge while filtering. Reset on close so
    // reopening after resizing the window re-fits cleanly.
    let locked_size = Rc::new(Cell::new(false));
    let lock_allocated_size = {
        let locked_size = locked_size.clone();
        let content_weak = content.downgrade();
        let scroller_weak = scroller.downgrade();
        let pop_weak = popover.downgrade();
        move || {
            let (Some(content), Some(scroller), Some(pop)) = (
                content_weak.upgrade(),
                scroller_weak.upgrade(),
                pop_weak.upgrade(),
            ) else {
                return false;
            };
            if locked_size.get() {
                return true;
            }
            if !pop.is_visible() || !pop.is_mapped() {
                return false;
            }
            let cw = content.width();
            let ch = content.height();
            let sw = scroller.width();
            let sh = scroller.height();
            if cw > 0 && ch > 0 && sw > 0 && sh > 0 {
                locked_size.set(true);
                scroller.set_propagate_natural_width(false);
                scroller.set_propagate_natural_height(false);
                scroller.set_min_content_width(sw);
                scroller.set_max_content_width(sw);
                scroller.set_min_content_height(sh);
                scroller.set_max_content_height(sh);
                content.set_size_request(cw, ch);
                return true;
            }
            false
        }
    };

    let selected_code: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let sync_selection: SyncLanguageFn = {
        let options = options.clone();
        let value_label = value_label.clone();
        let selected_code = selected_code.clone();
        Rc::new(move |code: Option<&str>| {
            let normalized = code.filter(|c| {
                options
                    .iter()
                    .any(|option| option.code.as_deref() == Some(*c))
            });
            *selected_code.borrow_mut() = normalized.map(str::to_owned);
            let display_name = options
                .iter()
                .find(|option| option.code.as_deref() == normalized)
                .map_or("Off", |option| option.name.as_str());
            value_label.set_text(display_name);
            for option in options.iter() {
                let is_selected = option.code.as_deref() == normalized;
                option
                    .check
                    .set_opacity(if is_selected { 1.0 } else { 0.0 });
            }
        })
    };
    sync_selection(initial_code);

    let on_select = Rc::new(on_select);
    for option in options.iter() {
        let code = option.code.clone();
        let sync = sync_selection.clone();
        let on_select = on_select.clone();
        let pop_weak = popover.downgrade();
        option.button.connect_clicked(move |_| {
            sync(code.as_deref());
            on_select(code.clone());
            if let Some(pop) = pop_weak.upgrade() {
                pop.popdown();
            }
        });
    }

    // Filter rows by case-insensitive substring; scroller min width/height stay
    // locked to the initial opened size.
    {
        let options = options.clone();
        let empty = empty_label.clone();
        let lock_size = lock_allocated_size.clone();
        filter_entry.connect_changed(move |entry| {
            let _ = lock_size();
            let query = entry.text().trim().to_lowercase();
            let mut any_visible = false;
            for option in options.iter() {
                let visible = query.is_empty() || option.name_lower.contains(&query);
                option.button.set_visible(visible);
                if visible {
                    any_visible = true;
                }
            }
            empty.set_visible(!any_visible);
        });
    }

    // Enter activates the first visible match.
    {
        let options = options.clone();
        filter_entry.connect_activate(move |_| {
            if let Some(option) = options.iter().find(|option| option.button.is_visible()) {
                option.button.emit_clicked();
            }
        });
    }

    // Esc clears non-empty filter text first, and closes the popover when
    // empty — matching the Run Script popover.
    {
        let entry_weak = filter_entry.downgrade();
        let pop_weak = popover.downgrade();
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-spell-filter-esc"));
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if let Some(entry) = entry_weak.upgrade()
                    && !entry.text().is_empty()
                {
                    entry.set_text("");
                    return gtk::glib::Propagation::Stop;
                }
                if let Some(pop) = pop_weak.upgrade() {
                    pop.popdown();
                    return gtk::glib::Propagation::Stop;
                }
            }
            gtk::glib::Propagation::Proceed
        });
        filter_entry.add_controller(keys);
    }

    // Up/Down/Home/End/Page_Up/Page_Down navigation across Filter and visible
    // language buttons.
    // - Home on a language row jumps to the first visible row; if already on
    //   the first row, moves focus up to Filter.
    // - End in Filter moves the caret to the end when that isn't a no-op;
    //   otherwise jumps focus to the last visible row.
    // - Page_Up/Page_Down move focus by one visible page of rows (Page_Up from
    //   the first row steps up to Filter; Page_Down from Filter enters a page
    //   down).
    {
        let filter_entry = filter_entry.clone();
        let options = options.clone();
        let scroller_weak = scroller.downgrade();
        let nav_keys = gtk::EventControllerKey::new();
        nav_keys.set_name(Some("based-spell-filter-nav"));
        nav_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        nav_keys.connect_key_pressed(move |_, key, _, modifiers| {
            if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) {
                return gtk::glib::Propagation::Proceed;
            }
            let visible_buttons: Vec<gtk::Button> = options
                .iter()
                .filter(|option| option.button.get_visible() && option.button.is_sensitive())
                .map(|option| option.button.clone())
                .collect();
            let entry_focused = crate::ui::widget_is_focused(filter_entry.upcast_ref());
            let focused_index = visible_buttons
                .iter()
                .position(|btn| crate::ui::widget_is_focused(btn.upcast_ref()));

            let focus_row = |widget: &gtk::Widget| {
                widget.grab_focus();
                if let Some(window) = widget.root().and_downcast::<gtk::Window>() {
                    window.set_focus_visible(true);
                }
            };
            let page_step = || -> usize {
                let Some(scroller) = scroller_weak.upgrade() else {
                    return 1;
                };
                let view_h = scroller.height();
                let row_h = visible_buttons
                    .first()
                    .map_or(0, gtk::prelude::WidgetExt::height);
                if view_h > 0 && row_h > 0 {
                    (view_h / row_h).max(1) as usize
                } else {
                    1
                }
            };

            match key {
                gtk::gdk::Key::Home | gtk::gdk::Key::KP_Home if !entry_focused => {
                    if let Some(index) = focused_index {
                        if index == 0 {
                            focus_row(filter_entry.upcast_ref());
                        } else if let Some(first) = visible_buttons.first() {
                            focus_row(first.upcast_ref());
                        }
                        return gtk::glib::Propagation::Stop;
                    }
                }
                gtk::gdk::Key::End | gtk::gdk::Key::KP_End if entry_focused => {
                    let len = filter_entry.text().chars().count() as i32;
                    let at_end =
                        filter_entry.selection_bounds().is_none() && filter_entry.position() >= len;
                    if at_end && let Some(last) = visible_buttons.last() {
                        focus_row(last.upcast_ref());
                        return gtk::glib::Propagation::Stop;
                    }
                    return gtk::glib::Propagation::Proceed;
                }
                gtk::gdk::Key::Page_Down | gtk::gdk::Key::KP_Page_Down => {
                    if !visible_buttons.is_empty() {
                        let last = visible_buttons.len() - 1;
                        let step = page_step();
                        let target = if entry_focused {
                            step.saturating_sub(1).min(last)
                        } else if let Some(index) = focused_index {
                            index.saturating_add(step).min(last)
                        } else {
                            0
                        };
                        focus_row(visible_buttons[target].upcast_ref());
                    }
                    return gtk::glib::Propagation::Stop;
                }
                gtk::gdk::Key::Page_Up | gtk::gdk::Key::KP_Page_Up => {
                    if let Some(index) = focused_index {
                        if index == 0 {
                            focus_row(filter_entry.upcast_ref());
                        } else {
                            let target = index.saturating_sub(page_step());
                            focus_row(visible_buttons[target].upcast_ref());
                        }
                    }
                    return gtk::glib::Propagation::Stop;
                }
                _ => {}
            }

            let mut rows: Vec<Vec<gtk::Widget>> = vec![vec![filter_entry.clone().upcast()]];
            for btn in visible_buttons {
                rows.push(vec![btn.upcast()]);
            }
            crate::ui::handle_row_grid_navigation(&rows, key, modifiers)
        });
        content.add_controller(nav_keys);
    }

    // Focus Filter, suppress outer viewport scroll-to-focus so Up/Down inside
    // the popover cannot scroll the Behavior tab behind it, and lock allocated
    // width/height on the first rendered frame after opening; reset on close.
    let disabled_viewport: Rc<RefCell<Option<gtk::glib::WeakRef<gtk::Viewport>>>> =
        Rc::new(RefCell::new(None));
    {
        let entry_weak = filter_entry.downgrade();
        let row_weak = row.downgrade();
        let lock_size = lock_allocated_size.clone();
        let disabled_viewport = disabled_viewport.clone();
        popover.connect_map(move |pop| {
            if let Some(row) = row_weak.upgrade()
                && let Some(viewport) = row
                    .ancestor(gtk::Viewport::static_type())
                    .and_downcast::<gtk::Viewport>()
            {
                viewport.set_scroll_to_focus(false);
                *disabled_viewport.borrow_mut() = Some(viewport.downgrade());
            }
            if let Some(entry) = entry_weak.upgrade() {
                entry.grab_focus();
            }
            let lock_size = lock_size.clone();
            pop.add_tick_callback(move |pop, _| {
                if !pop.is_visible() || !pop.is_mapped() || lock_size() {
                    gtk::glib::ControlFlow::Break
                } else {
                    gtk::glib::ControlFlow::Continue
                }
            });
        });
    }
    {
        let entry_weak = filter_entry.downgrade();
        let content_weak = content.downgrade();
        let scroller_weak = scroller.downgrade();
        let locked_size = locked_size.clone();
        popover.connect_closed(move |_| {
            locked_size.set(false);
            if let Some(viewport) = disabled_viewport
                .borrow_mut()
                .take()
                .and_then(|weak| weak.upgrade())
            {
                viewport.set_scroll_to_focus(true);
            }
            if let Some(content) = content_weak.upgrade() {
                content.set_size_request(-1, -1);
            }
            if let Some(scroller) = scroller_weak.upgrade() {
                scroller.set_min_content_width(-1);
                scroller.set_max_content_width(-1);
                scroller.set_min_content_height(-1);
                scroller.set_max_content_height(SPELL_LANGUAGE_LIST_HEIGHT);
                scroller.set_propagate_natural_width(true);
                scroller.set_propagate_natural_height(true);
            }
            if let Some(entry) = entry_weak.upgrade() {
                entry.set_text("");
            }
        });
    }

    // Show the full language name as a tooltip only when the inline descriptor
    // is ellipsized, and suppress it while the popover is open.
    suffix_box.set_has_tooltip(true);
    {
        let label_weak = value_label.downgrade();
        suffix_box.connect_query_tooltip(move |_, _, _, _, tooltip| {
            let Some(label) = label_weak.upgrade() else {
                return false;
            };
            let Some(text) = crate::ui::ellipsized_tooltip_text(&label) else {
                return false;
            };
            tooltip.set_text(Some(text.as_str()));
            true
        });
    }
    crate::ui::suppress_query_tooltip_while_popover_open(&suffix_box, &popover);

    row.add_suffix(&suffix_box);
    row.set_activatable(true);
    {
        let pop_weak = popover.downgrade();
        let suffix_weak = suffix_box.downgrade();
        row.connect_activated(move |row| {
            if let Some(pop) = pop_weak.upgrade() {
                if let Some(suffix) = suffix_weak.upgrade()
                    && let Some(bounds) = suffix.compute_bounds(row)
                {
                    let rect = gtk::gdk::Rectangle::new(
                        bounds.x().round() as i32,
                        bounds.y().round() as i32,
                        bounds.width().round() as i32,
                        bounds.height().round() as i32,
                    );
                    pop.set_pointing_to(Some(&rect));
                }
                pop.popup();
            }
        });
    }
    (row, sync_selection)
}

pub(super) fn build(
    dialog: &adw::Dialog,
    toasts: &adw::ToastOverlay,
    initial: Behavior,
    on_change: impl Fn(Behavior) -> std::io::Result<()> + 'static,
    on_edit_dictionary: impl Fn(String) + 'static,
) -> gtk::Box {
    let mut initial = initial;
    let (root, groups, restore) = settings_page(dialog);
    let session = adw::PreferencesGroup::builder().title("Session").build();
    groups.append(&session);

    let session_state = adw::SwitchRow::builder()
        .title("Remember session state")
        .subtitle("Reopen tabs, scratchpads, and the Folder Sidebar after quitting Based.")
        .active(initial.remember_session)
        .build();
    session.add(&session_state);
    let recent = adw::SwitchRow::builder()
        .title("Remember recent files and folders")
        .subtitle("List recently opened files and folders in menus and dialogs.")
        .active(initial.remember_recent)
        .build();
    session.add(&recent);

    let tabs_group = adw::PreferencesGroup::builder().title("Tabs").build();
    groups.append(&tabs_group);
    let sort_tabs = adw::SwitchRow::builder()
        .title("Sort tabs alphabetically")
        .subtitle("Keep open tabs in alphabetical order and disable manual tab reordering.")
        .active(initial.sort_tabs_alphabetically)
        .build();
    tabs_group.add(&sort_tabs);

    let editing = adw::PreferencesGroup::builder().title("Editing").build();
    groups.append(&editing);
    let auto_indent = adw::SwitchRow::builder()
        .title("Auto Indentation")
        .subtitle("Copy the current line’s indentation when you press Enter.")
        .active(initial.auto_indentation)
        .build();
    editing.add(&auto_indent);
    let indentation_character = adw::ComboRow::builder()
        .title("Indentation Character")
        .subtitle("Whether the Tab key inserts spaces or a literal tab.")
        .model(&gtk::StringList::new(&["Space", "Tab"]))
        .selected(u32::from(
            initial.indentation_character == IndentStyle::Tabs,
        ))
        .build();
    editing.add(&indentation_character);
    let spaces_per_indent = adw::SpinRow::with_range(1.0, f64::from(MAX_SPACES_PER_INDENT), 1.0);
    spaces_per_indent.set_title("Spaces per Indent");
    spaces_per_indent.set_subtitle("Spaces inserted by the Tab key in Space mode.");
    spaces_per_indent.set_numeric(true);
    spaces_per_indent.set_snap_to_ticks(true);
    spaces_per_indent.set_value(f64::from(initial.spaces_per_indent));
    crate::ui::restrict_int_input(&spaces_per_indent, false);
    editing.add(&spaces_per_indent);
    let tab_width = adw::SpinRow::with_range(1.0, f64::from(MAX_TAB_WIDTH), 1.0);
    tab_width.set_title("Tab Width");
    tab_width.set_subtitle("Columns between tab stops in the editor and Diff Mode.");
    tab_width.set_numeric(true);
    tab_width.set_snap_to_ticks(true);
    tab_width.set_value(f64::from(initial.tab_width));
    crate::ui::restrict_int_input(&tab_width, false);
    editing.add(&tab_width);

    let spelling_languages = Rc::new(spelling::languages());
    let has_saved_language = initial.spell_check_language.as_deref().is_some_and(|code| {
        spelling_languages
            .iter()
            .any(|language| language.code == code)
    });
    if !has_saved_language {
        // A saved language whose dictionary is no longer installed behaves as
        // Off. Normalize the dialog state to Off so changing another setting
        // does not carry the stale code forward.
        initial.spell_check_language = None;
    }

    let scratchpads = adw::PreferencesGroup::builder()
        .title("Scratchpads")
        .build();
    groups.append(&scratchpads);
    let choices = gtk::StringList::new(&[
        "After 1 second",
        "After 5 seconds",
        "After 60 seconds",
        "On close or quit",
    ]);
    let autosave = adw::ComboRow::builder()
        .title("Scratchpad autosave")
        .subtitle("Save after typing pauses. Ctrl+S always saves immediately.")
        .model(&choices)
        .selected(
            ScratchpadAutosave::OPTIONS
                .iter()
                .position(|option| *option == initial.scratchpad_autosave)
                .expect("every autosave option is listed") as u32,
        )
        .build();
    scratchpads.add(&autosave);

    let current = Rc::new(RefCell::new(initial));
    let resetting = Rc::new(Cell::new(false));
    let refresh_restore = {
        let current = current.clone();
        let restore = restore.downgrade();
        let spaces = spaces_per_indent.downgrade();
        let width = tab_width.downgrade();
        Rc::new(move || {
            if let (Some(restore), Some(spaces), Some(width)) =
                (restore.upgrade(), spaces.upgrade(), width.upgrade())
            {
                let defaults = Behavior::default();
                restore.set_sensitive(
                    *current.borrow() != defaults
                        || spaces.text() != defaults.spaces_per_indent.to_string()
                        || width.text() != defaults.tab_width.to_string(),
                );
            }
        })
    };
    refresh_restore();
    let refresh = refresh_restore.clone();
    spaces_per_indent.connect_changed(move |_| refresh());
    let refresh = refresh_restore.clone();
    tab_width.connect_changed(move |_| refresh());

    let toasts = toasts.downgrade();
    let save = Rc::new(move |settings, restored| {
        let notice = match on_change(settings) {
            Err(err) => Some(toast::new(
                ToastKind::Warning,
                &format!("Could not remember Behavior settings: {err}"),
            )),
            Ok(()) if restored => {
                Some(toast::new(ToastKind::Success, "Behavior defaults restored"))
            }
            Ok(()) => None,
        };
        if let (Some(toasts), Some(notice)) = (toasts.upgrade(), notice) {
            toasts.add_toast(notice);
        }
    });
    let apply = {
        let current = current.clone();
        let resetting = resetting.clone();
        let refresh_restore = refresh_restore.clone();
        let save = save.clone();
        Rc::new(move |change: &dyn Fn(&mut Behavior)| {
            if resetting.get() {
                return;
            }
            let mut settings = current.borrow().clone();
            change(&mut settings);
            if current.replace(settings.clone()) != settings {
                save(settings, false);
            }
            refresh_restore();
        })
    };

    let personal_dictionary_row = adw::ActionRow::builder()
        .title("Personal Dictionary")
        .subtitle("Edit words added to the active spell-check dictionary.")
        .focusable(false)
        .build();
    let edit_dictionary_button = gtk::Button::builder()
        .label("Edit")
        .valign(gtk::Align::Center)
        .sensitive(current.borrow().spell_check_language.is_some())
        .build();
    personal_dictionary_row.add_suffix(&edit_dictionary_button);
    personal_dictionary_row.set_activatable(false);

    let (spell_check_language, sync_spell_language) = {
        let change = apply.clone();
        let initial_code = current.borrow().spell_check_language.clone();
        let edit_btn = edit_dictionary_button.downgrade();
        build_spell_language_row(&spelling_languages, initial_code.as_deref(), move |code| {
            if let Some(btn) = edit_btn.upgrade() {
                btn.set_sensitive(code.is_some());
            }
            change(&|settings| settings.spell_check_language = code.clone());
        })
    };
    editing.add(&spell_check_language);
    editing.add(&personal_dictionary_row);

    {
        let current = current.clone();
        let dialog = dialog.downgrade();
        edit_dictionary_button.connect_clicked(move |_| {
            let Some(language) = current.borrow().spell_check_language.clone() else {
                return;
            };
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
            on_edit_dictionary(language);
        });
    }

    let change = apply.clone();
    session_state.connect_active_notify(move |row| {
        change(&|settings| settings.remember_session = row.is_active());
    });
    let change = apply.clone();
    recent.connect_active_notify(move |row| {
        change(&|settings| settings.remember_recent = row.is_active());
    });
    let change = apply.clone();
    sort_tabs.connect_active_notify(move |row| {
        change(&|settings| settings.sort_tabs_alphabetically = row.is_active());
    });
    let change = apply.clone();
    auto_indent.connect_active_notify(move |row| {
        change(&|settings| settings.auto_indentation = row.is_active());
    });
    let change = apply.clone();
    indentation_character.connect_selected_notify(move |row| {
        if let Some(&style) = [IndentStyle::Spaces, IndentStyle::Tabs].get(row.selected() as usize)
        {
            change(&|settings| settings.indentation_character = style);
        }
    });
    let change = apply.clone();
    spaces_per_indent.connect_value_notify(move |row| {
        change(&|settings| settings.spaces_per_indent = row.value().round() as u32);
    });
    let change = apply.clone();
    tab_width.connect_value_notify(move |row| {
        change(&|settings| settings.tab_width = row.value().round() as u32);
    });
    autosave.connect_selected_notify(move |row| {
        if let Some(option) = ScratchpadAutosave::OPTIONS.get(row.selected() as usize) {
            apply(&|settings| settings.scratchpad_autosave = *option);
        }
    });
    restore.connect_clicked(move |_| {
        let defaults = Behavior::default();
        resetting.set(true);
        session_state.set_active(defaults.remember_session);
        recent.set_active(defaults.remember_recent);
        sort_tabs.set_active(defaults.sort_tabs_alphabetically);
        auto_indent.set_active(defaults.auto_indentation);
        indentation_character.set_selected(u32::from(
            defaults.indentation_character == IndentStyle::Tabs,
        ));
        spaces_per_indent.set_value(f64::from(defaults.spaces_per_indent));
        spaces_per_indent.set_text(&defaults.spaces_per_indent.to_string());
        tab_width.set_value(f64::from(defaults.tab_width));
        tab_width.set_text(&defaults.tab_width.to_string());
        sync_spell_language(None);
        edit_dictionary_button.set_sensitive(false);
        autosave.set_selected(
            ScratchpadAutosave::OPTIONS
                .iter()
                .position(|option| *option == defaults.scratchpad_autosave)
                .expect("every autosave option is listed") as u32,
        );
        current.replace(defaults.clone());
        resetting.set(false);
        refresh_restore();
        save(defaults, true);
    });
    root
}
