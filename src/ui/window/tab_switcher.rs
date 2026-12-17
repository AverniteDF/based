//! Jump list for the tab header menu, shown when the tab bar overflows.

use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use gtk::glib::variant::ToVariant;

use crate::core::scratchpads::Scratchpad;
use crate::ui::toast::ToastKind;

use super::AppWindow;
use super::menus::display_directory;
use super::scratchpad_actions::swatch_button;
use super::tab::DocumentTab;

impl AppWindow {
    pub(super) fn build_tab_switcher(self: &Rc<Self>) -> gtk::Box {
        let active = self.tab_view.selected_page();
        let mut documents = Vec::new();
        let mut scratchpads = Vec::new();
        for tab in self.ordered_tabs() {
            let is_active = active.as_ref() == Some(tab.page());
            if let Some(pad) = tab.scratchpad.get() {
                scratchpads.push((pad, tab.id, is_active));
            } else {
                documents.push((glib::casefold(tab.display_name()), tab, is_active));
            }
        }
        // Stable sorting keeps the tab-bar order for equal names.
        documents.sort_by(|a, b| a.0.cmp(&b.0));

        let section = gtk::Box::new(gtk::Orientation::Vertical, 4);
        if !documents.is_empty() {
            let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let home = glib::home_dir();
            for group in documents.chunk_by(|a, b| a.0 == b.0) {
                for (index, (_, tab, is_active)) in group.iter().enumerate() {
                    let duplicate = (group.len() > 1).then_some(index + 1);
                    let path = tab.canonical_path();
                    let button = document_button(tab, path.as_deref(), duplicate, &home);
                    if let Some(path) = path {
                        let weak = Rc::downgrade(self);
                        crate::ui::attach_right_click_copy_full_path(&button, path, move || {
                            if let Some(this) = weak.upgrade() {
                                this.flash_copy_button();
                                this.toast(ToastKind::Success, "Copied full path");
                            }
                        });
                    }
                    configure_tab_button(&button, tab.id, *is_active);
                    list.append(&button);
                }
            }

            let viewport = gtk::Viewport::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
            viewport.set_scroll_to_focus(true);
            viewport.set_child(Some(&list));
            let scroller = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vscrollbar_policy(gtk::PolicyType::Automatic)
                .propagate_natural_width(true)
                .propagate_natural_height(true)
                .max_content_height(crate::ui::popover_max_list_height(&self.window, 260))
                .child(&viewport)
                .build();
            section.append(&scroller);
        }

        if !scratchpads.is_empty() {
            if !documents.is_empty() {
                let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
                separator.add_css_class("based-tab-switcher-separator");
                section.append(&separator);
            }
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            row.set_homogeneous(true);
            for pad in Scratchpad::ALL {
                if let Some(&(_, id, is_active)) =
                    scratchpads.iter().find(|(open_pad, _, _)| *open_pad == pad)
                {
                    let button = swatch_button(pad);
                    configure_tab_button(&button, id, is_active);
                    row.append(&button);
                }
            }
            section.append(&row);
        }
        section
    }

    pub(super) fn select_tab_from_menu(&self, id: u64) {
        self.tab_popover.popdown();
        if let Some(tab) = self.tab_by_id(id) {
            if self.tab_view.selected_page().as_ref() == Some(tab.page()) {
                self.scroll_active_tab_into_view(true);
            } else {
                self.tab_view.set_selected_page(tab.page());
            }
        }
        self.restore_content_focus();
    }
}

fn document_button(
    tab: &DocumentTab,
    path: Option<&Path>,
    duplicate: Option<usize>,
    home: &Path,
) -> gtk::Button {
    let mut directory = None;
    let mut duplicate_suffix = None;
    if let Some(number) = duplicate {
        if let Some(parent) = path.and_then(Path::parent) {
            directory = Some(display_directory(parent, home));
        } else {
            duplicate_suffix = Some(format!(" ({number})"));
        }
    }

    let title = tab_label("");
    let binding = tab
        .page()
        .bind_property("title", &title, "label")
        .sync_create();
    if let Some(suffix) = duplicate_suffix {
        binding
            .transform_to(move |_, value: String| Some(format!("{value}{suffix}")))
            .build();
    } else {
        binding.build();
    }
    let button = gtk::Button::new();
    if let Some(directory) = directory {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.append(&title);
        let label = tab_label(&directory);
        label.add_css_class("caption");
        label.add_css_class("dim-label");
        content.append(&label);
        button.set_child(Some(&content));
    } else if tab.page().icon().is_some() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let icon = gtk::Image::new();
        icon.set_pixel_size(14);
        tab.page()
            .bind_property("icon", &icon, "gicon")
            .sync_create()
            .build();
        tab.page()
            .bind_property("icon", &icon, "visible")
            .transform_to(|_, value: Option<gtk::gio::Icon>| Some(value.is_some()))
            .sync_create()
            .build();
        row.append(&icon);
        row.append(&title);
        button.set_child(Some(&row));
    } else {
        button.set_child(Some(&title));
    }
    button.add_css_class("flat");
    button.add_css_class("tab-switcher-document");
    button
}

fn tab_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    label.set_max_width_chars(48);
    label
}

fn configure_tab_button(button: &gtk::Button, id: u64, is_active: bool) {
    button.set_action_target_value(Some(&id.to_variant()));
    button.set_action_name(Some("win.select-open-tab"));
    button.add_css_class("tab-switcher-button");
    if is_active {
        button.add_css_class("tab-switcher-current");
        button.update_property(&[gtk::accessible::Property::Description("Active tab")]);
    }
}
