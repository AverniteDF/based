//! Lightweight read-only two-pane summary view for non-text Folder Compare
//! rows (**Type mismatch**, **Too large**, and empty one-sided folders).
//!
//! Displays centered `adw::StatusPage` icon/label/detail cards (matching the
//! **No file** pane on an absent side) with explicit left/right side-action
//! buttons and **Close**. It owns no text editor, line numbers, diff session,
//! or **Swap Sides** control.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use adw::prelude::*;
use gtk::glib;

use crate::core::folder_compare::{
    EntrySummary, EntrySummaryKind, FolderCount, RowSideActions, SideAction, format_folder_count,
};

struct SummaryPane {
    stack: gtk::Stack,
    title: gtk::Label,
    full_path: Rc<RefCell<Option<PathBuf>>>,
    time: gtk::Label,
    summary_page: adw::StatusPage,
}

impl SummaryPane {
    fn new(fallback_title: &str) -> (gtk::Box, Self) {
        let title = gtk::Label::new(Some(fallback_title));
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        title.set_margin_start(12);
        title.set_margin_top(4);
        title.set_margin_bottom(4);
        title.add_css_class("caption-heading");
        title.add_css_class("dim-label");
        let full_path = Rc::new(RefCell::new(None));
        super::attach_path_header_tooltip(&title, Rc::clone(&full_path));

        let time = gtk::Label::new(None);
        time.set_xalign(1.0);
        time.set_visible(false);
        time.set_margin_end(12);
        time.set_margin_top(4);
        time.set_margin_bottom(4);
        time.add_css_class("caption");
        time.add_css_class("dim-label");
        time.add_css_class("numeric");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("diff-pane-header");
        header.append(&title);
        header.append(&time);

        let summary_page = adw::StatusPage::builder()
            .hexpand(true)
            .vexpand(true)
            .build();

        let absent = adw::StatusPage::builder()
            .icon_name("text-x-generic-symbolic")
            .title("No file")
            .hexpand(true)
            .vexpand(true)
            .build();

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::None);
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.add_named(&summary_page, Some("summary"));
        stack.add_named(&absent, Some("absent"));
        stack.set_visible_child_name("summary");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.append(&header);
        root.append(&stack);

        (
            root,
            Self {
                stack,
                title,
                full_path,
                time,
                summary_page,
            },
        )
    }

    fn set_path(&self, path: &Path) {
        let home = glib::home_dir();
        self.full_path.replace(Some(path.to_path_buf()));
        self.title.set_text(&super::display_path(path, &home));
    }

    fn set_time(&self, at: Option<SystemTime>) {
        if let Some(text) = at.and_then(super::format_local_time) {
            self.time.set_text(&text);
            self.time.set_visible(true);
        } else {
            self.time.set_text("");
            self.time.set_visible(false);
        }
    }

    fn set_summary(&self, summary: &EntrySummary) {
        let icon_name = match summary.kind {
            EntrySummaryKind::File => "text-x-generic-symbolic",
            EntrySummaryKind::Folder => "folder-symbolic",
            EntrySummaryKind::BrokenLink => "dialog-warning-symbolic",
            EntrySummaryKind::Other => "dialog-question-symbolic",
        };
        self.summary_page.set_icon_name(Some(icon_name));
        self.summary_page.set_title(summary.label);
        let desc = summary.detail_lines.join("\n");
        self.summary_page
            .set_description((!desc.is_empty()).then_some(desc.as_str()));
        self.stack.set_visible_child_name("summary");
    }

    fn set_absent(&self) {
        self.set_time(None);
        self.stack.set_visible_child_name("absent");
    }

    fn update_folder_count(&self, count: &FolderCount) {
        if self.stack.visible_child_name().as_deref() != Some("summary") {
            return;
        }
        self.summary_page
            .set_description(Some(&format_folder_count(count)));
    }
}

/// Read-only two-pane summary view with explicit left/right side actions.
pub(crate) struct FolderCompareSummaryPage {
    pub(crate) root: gtk::Box,
    pub(crate) left_action_button: gtk::Button,
    pub(crate) right_action_button: gtk::Button,
    pub(crate) close_button: gtk::Button,
    left: SummaryPane,
    right: SummaryPane,
}

impl FolderCompareSummaryPage {
    pub(crate) fn new() -> Rc<Self> {
        let (left_box, left) = SummaryPane::new("Left");
        let (right_box, right) = SummaryPane::new("Right");
        right_box.add_css_class("diff-pane-divider");

        let panes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        panes.set_homogeneous(true);
        panes.set_hexpand(true);
        panes.set_vexpand(true);
        panes.append(&left_box);
        panes.append(&right_box);

        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        toolbar.add_css_class("toolbar");
        toolbar.add_css_class("diff-toolbar");

        let left_action_button = gtk::Button::new();
        left_action_button.set_visible(false);
        let right_action_button = gtk::Button::new();
        right_action_button.set_visible(false);
        let close_button = gtk::Button::with_label("Close");
        close_button.add_css_class("flat");

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        toolbar.append(&left_action_button);
        toolbar.append(&right_action_button);
        toolbar.append(&spacer);
        toolbar.append(&close_button);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_focusable(true);
        root.append(&toolbar);
        root.append(&panes);

        Rc::new(Self {
            root,
            left_action_button,
            right_action_button,
            close_button,
            left,
            right,
        })
    }

    pub(crate) fn set_paths(&self, left: &Path, right: &Path) {
        self.left.set_path(left);
        self.right.set_path(right);
    }

    pub(crate) fn set_left_side(&self, summary: Option<&EntrySummary>, mtime: Option<SystemTime>) {
        match summary {
            Some(s) => {
                self.left.set_time(mtime);
                self.left.set_summary(s);
            }
            None => self.left.set_absent(),
        }
    }

    pub(crate) fn set_right_side(&self, summary: Option<&EntrySummary>, mtime: Option<SystemTime>) {
        match summary {
            Some(s) => {
                self.right.set_time(mtime);
                self.right.set_summary(s);
            }
            None => self.right.set_absent(),
        }
    }

    pub(crate) fn update_folder_count(&self, is_left: bool, count: &FolderCount) {
        if is_left {
            self.left.update_folder_count(count);
        } else {
            self.right.update_folder_count(count);
        }
    }

    pub(crate) fn set_actions(&self, actions: RowSideActions, busy: bool) {
        apply_side_action_button(&self.left_action_button, actions.left, busy);
        apply_side_action_button(&self.right_action_button, actions.right, busy);
    }

    pub(crate) fn is_content_widget(&self, widget: &gtk::Widget) -> bool {
        let mut current = Some(widget.clone());
        while let Some(w) = current {
            if w.is::<gtk::Scrollbar>() {
                return false;
            }
            if w == self.left.stack || w == self.right.stack {
                return true;
            }
            if w == self.root {
                break;
            }
            current = w.parent();
        }
        false
    }

    pub(crate) fn is_focused_content_widget(&self, widget: &gtk::Widget) -> bool {
        widget == self.root.upcast_ref::<gtk::Widget>() || self.is_content_widget(widget)
    }

    pub(crate) fn tab_menu_anchor(
        &self,
        relative_to: &impl IsA<gtk::Widget>,
    ) -> Option<(i32, i32)> {
        let x = 24.0_f32.min((self.left.stack.width() as f32 - 1.0).max(0.0));
        let y = 24.0_f32.min((self.left.stack.height() as f32 - 1.0).max(0.0));
        self.left
            .stack
            .compute_point(relative_to, &gtk::graphene::Point::new(x, y))
            .map(|p| (p.x().round() as i32, p.y().round() as i32))
    }

    #[cfg(test)]
    pub(crate) fn pane_stack_for_test(&self, is_left: bool) -> &gtk::Stack {
        if is_left {
            &self.left.stack
        } else {
            &self.right.stack
        }
    }

    #[cfg(test)]
    pub(crate) fn pane_title_for_test(&self, is_left: bool) -> &gtk::Label {
        if is_left {
            &self.left.title
        } else {
            &self.right.title
        }
    }

    #[cfg(test)]
    pub(crate) fn side_state(&self, is_left: bool) -> (String, String, Vec<String>) {
        let pane = if is_left { &self.left } else { &self.right };
        let child = pane
            .stack
            .visible_child_name()
            .map(|s| s.to_string())
            .unwrap_or_default();
        if child != "summary" {
            return (child, String::new(), Vec::new());
        }
        let label = pane.summary_page.title().to_string();
        let details = pane
            .summary_page
            .description()
            .map(|d| d.lines().map(str::to_string).collect())
            .unwrap_or_default();
        (child, label, details)
    }
}

pub(crate) fn apply_side_action_button(
    button: &gtk::Button,
    action: Option<SideAction>,
    busy: bool,
) {
    match action {
        Some(act) => {
            button.set_label(act.label());
            button.set_visible(true);
            button.set_sensitive(!busy);
            if act.is_destructive() {
                button.add_css_class("destructive-action");
            } else {
                button.remove_css_class("destructive-action");
            }
        }
        None => {
            button.set_visible(false);
            button.remove_css_class("destructive-action");
        }
    }
}
