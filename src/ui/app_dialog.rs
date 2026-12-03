//! Manage App shell with one shared toast overlay.

mod appearance_tab;
mod behavior_tab;
mod cleanup_dialog;
mod font_controls;
pub(crate) mod snapshots_tab;

use adw::prelude::*;

use self::appearance_tab::AppearanceTab;
use crate::core::behavior::Behavior;
use crate::core::snapshot_store::SnapshotStore;
use crate::core::themes;
use crate::ui::app_dialog::snapshots_tab::{LinkTarget, SnapshotsTab};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Snapshots,
    #[default]
    Appearance,
    Behavior,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Snapshots => "snapshots",
            Self::Appearance => "appearance",
            Self::Behavior => "behavior",
        }
    }

    fn from_name(name: Option<&str>) -> Self {
        match name {
            Some("snapshots") => Self::Snapshots,
            Some("behavior") => Self::Behavior,
            _ => Self::Appearance,
        }
    }
}

/// Build Manage App and connect its settings pages.
#[allow(clippy::too_many_arguments)]
pub fn present(
    parent: &adw::ApplicationWindow,
    store: SnapshotStore,
    target: Option<LinkTarget>,
    persist_settings: bool,
    behavior: Behavior,
    initial_page: Page,
    on_behavior_changed: impl Fn(Behavior) -> std::io::Result<()> + 'static,
    on_closed: impl Fn(Page) + 'static,
) {
    let dialog = adw::Dialog::builder()
        .title("Manage App")
        .content_width(780)
        .content_height(640)
        .build();
    let toasts = adw::ToastOverlay::new();
    let stack = gtk::Stack::new();
    let snapshots = SnapshotsTab::new(&dialog, &toasts, store, target);
    stack.add_titled(&snapshots.root, Some("snapshots"), "Baselines");
    let appearance = AppearanceTab::new(
        &dialog,
        &toasts,
        persist_settings.then(themes::default_path),
        persist_settings,
    );
    stack.add_titled(&appearance.root, Some("appearance"), "Appearance");
    let behavior = behavior_tab::build(&dialog, &toasts, behavior, on_behavior_changed);
    stack.add_titled(&behavior, Some("behavior"), "Behavior");
    stack.set_visible_child_name(initial_page.name());
    let switcher = gtk::StackSwitcher::new();
    switcher.set_stack(Some(&stack));
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&switcher));
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    toasts.set_child(Some(&toolbar));
    dialog.set_child(Some(&toasts));
    if let Some(button) = active_switcher_button(&switcher) {
        dialog.set_focus(Some(&button));
    }
    // Sole strong owner of the tab state, released with the dialog.
    let closed_stack = stack.clone();
    dialog.connect_closed(move |_| {
        let _keep_alive = &snapshots;
        on_closed(Page::from_name(
            closed_stack.visible_child_name().as_deref(),
        ));
    });
    dialog.present(Some(parent));
}

fn active_switcher_button(switcher: &gtk::StackSwitcher) -> Option<gtk::ToggleButton> {
    let mut child = switcher.first_child();
    while let Some(widget) = child {
        if let Ok(button) = widget.clone().downcast::<gtk::ToggleButton>()
            && button.is_active()
        {
            return Some(button);
        }
        child = widget.next_sibling();
    }
    None
}
