//! Session restoration and scratchpad autosave settings.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

use crate::core::behavior::{Behavior, ScratchpadAutosave};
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
    autosave.connect_selected_notify(move |row| {
        if let Some(option) = ScratchpadAutosave::OPTIONS.get(row.selected() as usize) {
            apply(&|settings| settings.scratchpad_autosave = *option);
        }
    });
    page
}
