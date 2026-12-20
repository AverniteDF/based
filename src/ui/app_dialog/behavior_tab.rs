//! Editing, session restoration and scratchpad autosave settings.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

use crate::core::behavior::{Behavior, MAX_SPACES_PER_INDENT, MAX_TAB_WIDTH, ScratchpadAutosave};
use crate::core::indent::IndentStyle;
use crate::ui::spelling;
use crate::ui::toast::{self, ToastKind};

use super::cleanup_dialog::settings_page;

/// Maximum width, in characters, of the language names inside the dropdown
/// popover and of the selected descriptor in the Behavior row. AdwComboRow's
/// default factory caps both at 20 characters; the popover is widened so long
/// dictionary names fit, while the inline value stays narrower so it does not
/// crowd the row's title and subtitle.
const SPELL_LANGUAGE_POPOVER_MAX_CHARS: i32 = 48;
const SPELL_LANGUAGE_ROW_MAX_CHARS: i32 = 24;

fn configure_spell_language_label(label: &gtk::Label, max_width_chars: i32) {
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(max_width_chars);
    label.set_width_chars(1);
    label.set_valign(gtk::Align::Center);
}

/// Factory for the selected language displayed inline in the ComboRow.
fn spell_language_current_factory(
    current_label: Rc<RefCell<gtk::glib::WeakRef<gtk::Label>>>,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, obj| {
        let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let label = gtk::Label::new(None);
        configure_spell_language_label(&label, SPELL_LANGUAGE_ROW_MAX_CHARS);
        row.append(&label);
        list_item.set_child(Some(&row));
    });
    factory.connect_bind(move |_, obj| {
        let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(item) = list_item
            .item()
            .and_then(|item| item.downcast::<gtk::StringObject>().ok())
        else {
            return;
        };
        let Some(label) = list_item
            .child()
            .and_then(|widget| widget.first_child())
            .and_then(|widget| widget.downcast::<gtk::Label>().ok())
        else {
            return;
        };
        label.set_text(&item.string());
        *current_label.borrow_mut() = label.downgrade();
    });
    factory
}

fn sync_spell_language_check(row: &adw::ComboRow, row_box: &gtk::Box) {
    let selected = row
        .selected_item()
        .and_then(|item| item.downcast::<gtk::StringObject>().ok())
        .map(|item| item.string().to_string());
    let current = row_box
        .first_child()
        .and_then(|widget| widget.downcast::<gtk::Label>().ok())
        .map(|label| label.text().to_string());
    let is_selected = selected.is_some() && selected == current;
    if let Some(icon) = row_box
        .last_child()
        .and_then(|widget| widget.downcast::<gtk::Image>().ok())
    {
        icon.set_opacity(if is_selected { 1.0 } else { 0.0 });
    }
}

/// Factory for the language choices inside the dropdown popover. It mirrors
/// AdwComboRow's default box (label plus selected checkmark) with a wider
/// label cap so long dictionary names fit.
fn spell_language_list_factory(
    row: gtk::glib::WeakRef<adw::ComboRow>,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let row_setup = row.clone();
    factory.connect_setup(move |_, obj| {
        let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let label = gtk::Label::new(None);
        configure_spell_language_label(&label, SPELL_LANGUAGE_POPOVER_MAX_CHARS);
        row_box.append(&label);
        let icon = gtk::Image::from_icon_name("object-select-symbolic");
        icon.set_opacity(0.0);
        row_box.append(&icon);
        list_item.set_child(Some(&row_box));

        if let Some(row) = row_setup.upgrade() {
            let weak_box = row_box.downgrade();
            row.connect_selected_notify(move |row| {
                if let Some(row_box) = weak_box.upgrade() {
                    sync_spell_language_check(row, &row_box);
                }
            });
        }
    });
    factory.connect_bind(move |_, obj| {
        let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(item) = list_item
            .item()
            .and_then(|item| item.downcast::<gtk::StringObject>().ok())
        else {
            return;
        };
        let Some(row_box) = list_item
            .child()
            .and_then(|widget| widget.downcast::<gtk::Box>().ok())
        else {
            return;
        };
        let Some(label) = row_box
            .first_child()
            .and_then(|widget| widget.downcast::<gtk::Label>().ok())
        else {
            return;
        };
        label.set_text(&item.string());
        if let Some(row) = row.upgrade() {
            sync_spell_language_check(&row, &row_box);
        }
    });
    factory
}

fn find_spell_language_popover(row: &adw::ComboRow) -> Option<gtk::Popover> {
    let mut widgets = vec![row.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = widgets.pop() {
        if let Ok(popover) = widget.clone().downcast::<gtk::Popover>() {
            return Some(popover);
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            widgets.push(next);
        }
    }
    None
}

/// The ComboRow's suffix container holding the selected value and dropdown
/// arrow. The inline label's GtkListView has `can-target=false`, so the
/// tooltip belongs on the suffix box that actually receives pointer events.
fn find_spell_language_suffixes(row: &adw::ComboRow) -> Option<gtk::Box> {
    let mut widgets = vec![row.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = widgets.pop() {
        if widget.has_css_class("suffixes")
            && let Ok(suffixes) = widget.clone().downcast::<gtk::Box>()
        {
            return Some(suffixes);
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            widgets.push(next);
        }
    }
    None
}

pub(super) fn build(
    dialog: &adw::Dialog,
    toasts: &adw::ToastOverlay,
    initial: Behavior,
    on_change: impl Fn(Behavior) -> std::io::Result<()> + 'static,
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
    let mut spelling_names = vec!["Off".to_string()];
    spelling_names.extend(
        spelling_languages
            .iter()
            .map(|language| language.name.clone()),
    );
    let spelling_refs: Vec<&str> = spelling_names.iter().map(String::as_str).collect();
    let spelling_choices = gtk::StringList::new(&spelling_refs);
    let spelling_selected = initial
        .spell_check_language
        .as_deref()
        .and_then(|code| {
            spelling_languages
                .iter()
                .position(|language| language.code == code)
        })
        .map_or(0, |index| index as u32 + 1);
    if spelling_selected == 0 {
        // A saved language whose dictionary is no longer installed behaves as
        // Off. Normalize the dialog state to Off so changing another setting
        // does not carry the stale code forward.
        initial.spell_check_language = None;
    }
    let spell_check_language = adw::ComboRow::builder()
        .title("Spell Check Language")
        .subtitle("Offer suggestions for the selected word in the editor context menu.")
        .build();
    if let Some(popover) = find_spell_language_popover(&spell_check_language) {
        let current_label = Rc::new(RefCell::new(gtk::glib::WeakRef::new()));
        let current_factory = spell_language_current_factory(current_label.clone());
        let list_factory = spell_language_list_factory(spell_check_language.downgrade());
        spell_check_language.set_factory(Some(&current_factory));
        spell_check_language.set_list_factory(Some(&list_factory));

        // Filter installed languages by case-insensitive substring in the
        // popover's built-in search entry.
        let expression = gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            None::<&gtk::Expression>,
            "string",
        );
        spell_check_language.set_expression(Some(&expression));
        spell_check_language.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
        spell_check_language.set_enable_search(true);

        if let Some(suffixes) = find_spell_language_suffixes(&spell_check_language) {
            suffixes.set_has_tooltip(true);
            suffixes.connect_query_tooltip(move |_, _, _, _, tooltip| {
                let Some(label) = current_label.borrow().upgrade() else {
                    return false;
                };
                let Some(text) = crate::ui::ellipsized_tooltip_text(&label) else {
                    return false;
                };
                tooltip.set_text(Some(text.as_str()));
                true
            });
            crate::ui::suppress_query_tooltip_while_popover_open(&suffixes, &popover);
        }
    }
    spell_check_language.set_model(Some(&spelling_choices));
    spell_check_language.set_selected(spelling_selected);
    editing.add(&spell_check_language);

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
    {
        let change = apply.clone();
        let spelling_languages = spelling_languages.clone();
        spell_check_language.connect_selected_notify(move |row| {
            let language = match row.selected() {
                0 => None,
                index => spelling_languages
                    .get(index as usize - 1)
                    .map(|language| language.code.clone()),
            };
            change(&|settings| settings.spell_check_language = language.clone());
        });
    }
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
        spell_check_language.set_selected(0);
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
