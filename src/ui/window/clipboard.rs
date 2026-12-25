//! Header-bar copying from the editor or last-focused visible review pane.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;

use crate::core::textstats::copied_text_summary;
use crate::ui::diff_page::DiffPage;
use crate::ui::markdown_page::MarkdownPage;
use crate::ui::toast::ToastKind;

use super::tab::DocumentTab;
use super::{AppWindow, connect_button};

/// The header copy button's normal icon.
pub(super) const COPY_ICON: &str = "edit-copy-symbolic";
/// The temporary checkmark shown after a successful copy.
const COPIED_ICON: &str = "object-select-symbolic";
/// How long the checkmark stays visible after the newest copy.
const COPY_FLASH: Duration = Duration::from_secs(1);

impl AppWindow {
    pub(super) fn connect_copy_button(this: &Rc<Self>, button: &gtk::Button) {
        connect_button(button, this, |this| this.copy_selected_text());
    }

    /// Connect copy-clipboard and focus tracking on a tab's editor view.
    pub(super) fn connect_tab_copy_signals(this: &Rc<Self>, tab: &Rc<DocumentTab>) {
        // Native editor copies (Ctrl+C and the context menu) emit this signal.
        // The header button copies directly and flashes itself.
        let weak = Rc::downgrade(this);
        tab.editor_view.connect_copy_clipboard(move |view| {
            if view.buffer().has_selection()
                && let Some(this) = weak.upgrade()
            {
                this.flash_copy_button();
            }
        });

        let focus = gtk::EventControllerFocus::new();
        let weak_tab = Rc::downgrade(tab);
        let source = tab.editor_view.downgrade();
        focus.connect_enter(move |_| {
            if let (Some(tab), Some(source)) = (weak_tab.upgrade(), source.upgrade()) {
                tab.last_copy_view.set(Some(&source));
            }
        });
        tab.editor_view.add_controller(focus);
    }

    /// Connect copy-clipboard and focus tracking on a tab's lazily created DiffPage.
    pub(super) fn connect_diff_copy_signals(
        this: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        diff: &DiffPage,
    ) {
        for view in diff.views() {
            let focus = gtk::EventControllerFocus::new();
            let weak_tab = Rc::downgrade(tab);
            let source = view.downgrade();
            focus.connect_enter(move |_| {
                if let (Some(tab), Some(source)) = (weak_tab.upgrade(), source.upgrade()) {
                    tab.last_copy_view.set(Some(&source));
                }
            });
            view.add_controller(focus);

            // Diff panes copy their selection without the display-only markers.
            let weak = Rc::downgrade(this);
            view.connect_copy_clipboard(move |view| {
                view.stop_signal_emission_by_name("copy-clipboard");
                let Some(selected) =
                    crate::ui::diff_page::selected_text(view.buffer().upcast_ref())
                else {
                    return;
                };
                view.clipboard().set_text(&selected);
                if let Some(this) = weak.upgrade() {
                    this.flash_copy_button();
                }
            });
        }
        for popover in diff.context_menus() {
            Self::connect_popover_focus(
                this,
                popover.upcast_ref(),
                this.focus_action_chosen.clone(),
            );
        }
    }

    /// Connect copy-clipboard and focus tracking on a tab's lazily created MarkdownPage.
    pub(super) fn connect_markdown_copy_signals(
        this: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        markdown: &MarkdownPage,
    ) {
        let weak = Rc::downgrade(this);
        markdown.view.connect_copy_clipboard(move |view| {
            if view.buffer().has_selection()
                && let Some(this) = weak.upgrade()
            {
                this.flash_copy_button();
            }
        });

        let focus = gtk::EventControllerFocus::new();
        let weak_tab = Rc::downgrade(tab);
        let source = markdown.view.downgrade();
        focus.connect_enter(move |_| {
            if let (Some(tab), Some(source)) = (weak_tab.upgrade(), source.upgrade()) {
                tab.last_copy_view.set(Some(&source));
            }
        });
        markdown.view.add_controller(focus);
        Self::connect_popover_focus(
            this,
            markdown.context_menu.upcast_ref(),
            this.focus_action_chosen.clone(),
        );
    }

    /// Briefly show a checkmark on the header copy button after content reaches
    /// the clipboard. Each copy restarts the timer.
    pub(super) fn flash_copy_button(self: &Rc<Self>) {
        let generation = self.copy_flash.begin();
        self.copy_button.set_icon_name(COPIED_ICON);

        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(COPY_FLASH, move || {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if this.copy_flash.end(generation) {
                this.copy_button.set_icon_name(COPY_ICON);
            }
        });
    }

    pub(super) fn copy_tab_file_name(self: &Rc<Self>) {
        let Some(path) = self.tab_menu_path() else {
            return;
        };
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            return;
        };
        self.window.clipboard().set_text(&name);
        self.flash_copy_button();
    }

    pub(super) fn copy_tab_full_path(self: &Rc<Self>) {
        let Some(path) = self.tab_menu_path() else {
            return;
        };
        self.window
            .clipboard()
            .set_text(&path.display().to_string());
        self.flash_copy_button();
    }

    fn copy_selected_text(self: &Rc<Self>) {
        let tab = self.active_tab();
        let diff_page = if tab.diff_active() {
            tab.diff_page()
        } else if tab.compare_review_active() {
            tab.compare
                .borrow()
                .as_ref()
                .and_then(|c| c.diff_page.borrow().clone())
        } else {
            None
        };
        let source = if let Some(diff) = diff_page {
            tab.last_copy_view
                .upgrade()
                .filter(|view| view == diff.active_left_view() || view == diff.active_right_view())
                .unwrap_or_else(|| diff.active_left_view().clone())
        } else if tab.markdown_active() {
            let Some(md) = tab.markdown_page() else {
                return;
            };
            md.view.clone()
        } else if tab.process_log_active() {
            let Some(log) = tab.process_log_view() else {
                return;
            };
            log.view.clone()
        } else {
            tab.editor_view.clone()
        };
        let buffer = source.buffer();
        let selected = crate::ui::diff_page::selected_text(buffer.upcast_ref()).or_else(|| {
            // An empty selection copies the whole buffer (the focused pane in
            // Diff Mode / Compare review). Selecting it first makes the copied
            // range visible. An empty buffer selects nothing and keeps the
            // warning below.
            buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
            crate::ui::diff_page::selected_text(buffer.upcast_ref())
        });
        if let Some(selected) = selected {
            // Copying must not edit text, clear the selection or change the
            // last-edit timer. Display-only diff markers are left out.
            source.clipboard().set_text(&selected);
            self.toast(ToastKind::Success, &copied_text_summary(&selected));
            self.flash_copy_button();
        } else {
            self.toast(ToastKind::Warning, "No selected text to copy!");
        }
    }
}
