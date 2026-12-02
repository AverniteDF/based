//! Per-tab read-only Markdown Preview mode wiring (`Alt+V` / `Ctrl+Shift+M`).

use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::variant::ToVariant;
use gtk::{gio, glib};

use crate::ui::markdown_page::MarkdownPage;
use crate::ui::toast::ToastKind;

use super::AppWindow;
use super::tab::DocumentTab;

impl AppWindow {
    pub(super) fn connect_markdown_actions(this: &Rc<Self>) {
        let action = gio::SimpleAction::new_stateful("markdown-preview", None, &false.to_variant());
        action.connect_change_state(weak_handler!(this, |_, value| {
            let Some(want) = value.and_then(glib::Variant::get::<bool>) else {
                return;
            };
            let tab = this.active_tab();
            if want {
                this.enter_markdown_preview_for(&tab);
            } else {
                this.leave_markdown_preview_for(&tab);
            }
        }));
        this.window.add_action(&action);
        this.sync_markdown_action();
    }

    pub(super) fn sync_markdown_action(&self) {
        let Some(tab) = self.try_active_tab() else {
            self.set_action_enabled("markdown-preview", false);
            return;
        };
        let eligible = tab.is_markdown() && !tab.diff_active();
        let active = eligible && tab.markdown_active();
        if let Some(action) = self.lookup_simple_action("markdown-preview") {
            action.set_enabled(eligible);
            if action.state().and_then(|v| v.get::<bool>()) != Some(active) {
                action.set_state(&active.to_variant());
            }
        }
    }

    pub(super) fn build_tab_markdown_row(self: &Rc<Self>, tab: &Rc<DocumentTab>) -> gtk::Button {
        let label = gtk::Label::new(Some("Markdown Preview"));
        label.set_xalign(0.0);
        label.set_hexpand(true);

        let accel = gtk::Label::new(Some("Alt+V"));
        accel.add_css_class("dim-label");
        accel.add_css_class("caption");

        let check = gtk::Image::from_icon_name("object-select-symbolic");
        check.set_opacity(if tab.markdown_active() { 1.0 } else { 0.0 });

        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.append(&label);
        content.append(&accel);
        content.append(&check);

        let button = gtk::Button::new();
        button.set_child(Some(&content));
        button.add_css_class("flat");
        button.add_css_class("based-tab-menu-check-row");
        button.set_sensitive(!tab.diff_active());

        let weak = Rc::downgrade(self);
        let tab_id = tab.id;
        button.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            this.tab_popover.popdown();
            if let Some(tab) = this.tab_by_id(tab_id) {
                if tab.markdown_active() {
                    this.leave_markdown_preview_for(&tab);
                } else {
                    this.enter_markdown_preview_for(&tab);
                }
            }
        });
        button
    }

    pub(super) fn enter_markdown_preview_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if !tab.is_markdown() || tab.diff_active() {
            return;
        }
        tab.search_bar.set_search_mode(false);
        let page = self.ensure_markdown_page_for(tab);
        page.render_if_changed(tab.buffer_text().as_str());
        tab.stack.set_visible_child_name("markdown");
        if self.is_active_tab(tab) {
            self.sync_markdown_action();
            self.sync_editing_actions_for(tab);
            self.update_search_actions();
            page.view.grab_focus();
        }
    }

    pub(super) fn leave_markdown_preview_for(&self, tab: &DocumentTab) {
        if !tab.markdown_active() {
            return;
        }
        if let Some(page) = tab.markdown_page()
            && page.is_search_open()
        {
            page.close_search();
        }
        tab.stack.set_visible_child_name("editor");
        if self.is_active_tab(tab) {
            self.sync_markdown_action();
            self.sync_editing_actions_for(tab);
            self.update_search_actions();
            tab.editor_view.grab_focus();
        }
    }

    fn ensure_markdown_page_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) -> Rc<MarkdownPage> {
        if let Some(page) = tab.markdown_page() {
            return page;
        }
        let weak = Rc::downgrade(self);
        let page = MarkdownPage::new(move |dest| {
            if let Some(this) = weak.upgrade() {
                this.open_markdown_link(dest);
            }
        });
        Self::connect_markdown_copy_signals(self, tab, &page);
        tab.stack.add_named(&page.root, Some("markdown"));
        *tab.markdown.borrow_mut() = Some(page.clone());
        page
    }

    fn open_markdown_link(self: &Rc<Self>, dest: &str) {
        let dest = dest.trim();
        if dest.is_empty() || dest.starts_with('#') {
            return;
        }
        if dest.starts_with("http://")
            || dest.starts_with("https://")
            || dest.starts_with("mailto:")
        {
            gtk::UriLauncher::new(dest).launch(Some(&self.window), gio::Cancellable::NONE, |_| {});
            return;
        }
        let path_part = dest.split('#').next().unwrap_or(dest);
        if path_part == "scripts.md" || path_part.ends_with("/scripts.md") {
            let tab = self.active_tab();
            if tab.doc.borrow().path().is_none() {
                self.open_reference_tab("scripts.md", include_str!("../../../docs/scripts.md"));
                return;
            }
        }
        let base_dir = self
            .active_tab()
            .doc
            .borrow()
            .path()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| self.explorer.root_folder());
        let candidate = if Path::new(path_part).is_absolute() {
            Path::new(path_part).to_path_buf()
        } else if let Some(dir) = base_dir {
            dir.join(path_part)
        } else {
            return;
        };
        if candidate.is_file() {
            self.open_path_in_tab(&candidate, false);
        } else {
            self.toast(
                ToastKind::Warning,
                &format!("Could not find linked file: {path_part}"),
            );
        }
    }
}
