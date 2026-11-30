//! Editing, session restoration and scratchpad autosave settings.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

use crate::core::behavior::{Behavior, MAX_SPACES_PER_INDENT, MAX_TAB_WIDTH, ScratchpadAutosave};
use crate::core::indent::IndentStyle;
use crate::ui::toast::{self, ToastKind};

pub(super) fn build(
    toasts: &adw::ToastOverlay,
    initial: Behavior,
    on_change: impl Fn(Behavior) -> std::io::Result<()> + 'static,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let session = adw::PreferencesGroup::builder().title("Session").build();
    page.add(&session);

    let tabs = adw::SwitchRow::builder()
        .title("Remember open tabs")
        .subtitle("Reopen files and scratchpads after quitting Based.")
        .active(initial.remember_tabs)
        .build();
    session.add(&tabs);
    let sidebar = adw::SwitchRow::builder()
        .title("Remember sidebar state")
        .subtitle("Restore the folder, visibility, and width of the Folder Sidebar.")
        .active(initial.remember_sidebar)
        .build();
    session.add(&sidebar);

    let editing = adw::PreferencesGroup::builder().title("Editing").build();
    page.add(&editing);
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
    editing.add(&spaces_per_indent);
    let tab_width = adw::SpinRow::with_range(1.0, f64::from(MAX_TAB_WIDTH), 1.0);
    tab_width.set_title("Tab Width");
    tab_width.set_subtitle("Columns between tab stops in the editor and Diff Mode.");
    tab_width.set_numeric(true);
    tab_width.set_snap_to_ticks(true);
    tab_width.set_value(f64::from(initial.tab_width));
    editing.add(&tab_width);

    let scratchpads = adw::PreferencesGroup::builder()
        .title("Scratchpads")
        .build();
    page.add(&scratchpads);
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

    let current = Cell::new(initial);
    let toasts = toasts.downgrade();
    let apply = Rc::new(move |change: &dyn Fn(&mut Behavior)| {
        let mut settings = current.get();
        change(&mut settings);
        current.set(settings);
        if let Err(err) = on_change(settings)
            && let Some(toasts) = toasts.upgrade()
        {
            toasts.add_toast(toast::new(
                ToastKind::Warning,
                &format!("Could not remember Behavior settings: {err}"),
            ));
        }
    });
    let change = apply.clone();
    tabs.connect_active_notify(move |row| {
        change(&|settings| settings.remember_tabs = row.is_active());
    });
    let change = apply.clone();
    sidebar.connect_active_notify(move |row| {
        change(&|settings| settings.remember_sidebar = row.is_active());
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
    page
}
