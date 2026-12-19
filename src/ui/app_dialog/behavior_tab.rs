//! Editing, session restoration and scratchpad autosave settings.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

use crate::core::behavior::{Behavior, MAX_SPACES_PER_INDENT, MAX_TAB_WIDTH, ScratchpadAutosave};
use crate::core::indent::IndentStyle;
use crate::ui::toast::{self, ToastKind};

use super::cleanup_dialog::settings_page;

pub(super) fn build(
    dialog: &adw::Dialog,
    toasts: &adw::ToastOverlay,
    initial: Behavior,
    on_change: impl Fn(Behavior) -> std::io::Result<()> + 'static,
) -> gtk::Box {
    let (root, groups, restore) = settings_page(dialog);
    let session = adw::PreferencesGroup::builder().title("Session").build();
    groups.append(&session);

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

    let current = Rc::new(Cell::new(initial));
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
                    current.get() != defaults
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
            let mut settings = current.get();
            change(&mut settings);
            if current.replace(settings) != settings {
                save(settings, false);
            }
            refresh_restore();
        })
    };
    let change = apply.clone();
    tabs.connect_active_notify(move |row| {
        change(&|settings| settings.remember_tabs = row.is_active());
    });
    let change = apply.clone();
    sidebar.connect_active_notify(move |row| {
        change(&|settings| settings.remember_sidebar = row.is_active());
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
        tabs.set_active(defaults.remember_tabs);
        sidebar.set_active(defaults.remember_sidebar);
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
        autosave.set_selected(
            ScratchpadAutosave::OPTIONS
                .iter()
                .position(|option| *option == defaults.scratchpad_autosave)
                .expect("every autosave option is listed") as u32,
        );
        current.set(defaults);
        resetting.set(false);
        refresh_restore();
        save(defaults, true);
    });
    root
}
