//! Shared Manage App page scaffolding, rows, confirmation and weak helpers.
//! Tabs own their pages; widget callbacks hold state weakly and state holds the
//! dialog weakly, so closing the dialog releases its state.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::ui::dialogs::{self, Response};

pub const PATH_LABEL_NAME: &str = "based-cleanup-path";
pub const PATH_BUTTON_NAME: &str = "based-cleanup-path-button";

pub enum Lead {
    Check(gtk::CheckButton),
    Button(gtk::Button),
    Icon(gtk::Image),
    Warning,
    Plain,
}

pub enum RowTitle<'a> {
    Path(&'a str),
    Text(&'a str),
}

type Checks = RefCell<Vec<(PathBuf, gtk::CheckButton)>>;

/// Explanation, scrolling list, counting delete button and Close.
pub struct CleanupPage {
    pub root: gtk::Box,
    pub list: gtk::Box,
    pub delete_button: gtk::Button,
    close_button: gtk::Button,
    checks: Rc<Checks>,
}

impl CleanupPage {
    pub fn new(explanation: &str) -> Self {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 10);
        list.set_margin_start(6);
        list.set_margin_end(6);
        list.set_margin_top(6);
        list.set_margin_bottom(12);
        let scroller = page_scroller(&list);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_start(18);
        content.set_margin_end(18);
        content.set_margin_top(12);
        content.set_margin_bottom(6);
        content.set_vexpand(true);
        content.append(&note_label(explanation));
        content.append(&scroller);
        let delete_button = gtk::Button::with_label("Delete Selected");
        delete_button.add_css_class("destructive-action");
        delete_button.set_sensitive(false);
        let close_button = gtk::Button::with_label("Close");
        let bottom = page_footer(&delete_button, &close_button);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&content);
        root.append(&bottom);
        Self {
            root,
            list,
            delete_button,
            close_button,
            checks: Rc::new(RefCell::new(Vec::new())),
        }
    }

    pub fn connect_close(&self, dialog: &adw::Dialog) {
        connect_close_button(&self.close_button, dialog);
    }

    pub fn clear(&self) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.checks.borrow_mut().clear();
    }

    /// A tracked checkbox that updates the delete button's count.
    pub fn new_check(&self, path: PathBuf) -> gtk::CheckButton {
        let check = gtk::CheckButton::new();
        let checks = Rc::downgrade(&self.checks);
        let button = self.delete_button.clone();
        let list = self.list.downgrade();
        check.connect_toggled(move |_| {
            if let (Some(checks), Some(list)) = (checks.upgrade(), list.upgrade()) {
                update_delete_button(&button, &checks, list.upcast_ref());
            }
        });
        self.checks.borrow_mut().push((path, check.clone()));
        check
    }

    /// Checked paths whose rows are currently visible in the list.
    pub fn selected(&self) -> Vec<PathBuf> {
        let list: &gtk::Widget = self.list.upcast_ref();
        self.checks
            .borrow()
            .iter()
            .filter(|(_, check)| {
                check.is_active() && is_effectively_visible(check.upcast_ref(), list)
            })
            .map(|(path, _)| path.clone())
            .collect()
    }

    pub fn refresh_delete_button(&self) {
        update_delete_button(&self.delete_button, &self.checks, self.list.upcast_ref());
    }

    /// Confirm removal of selected paths; do nothing for an empty selection.
    pub fn confirm_removal(
        &self,
        parent: &adw::Dialog,
        verb: &str,
        noun: &str,
        body: &str,
        button: &'static str,
        on_confirm: impl FnOnce(Vec<PathBuf>) + 'static,
    ) {
        let selected = self.selected();
        if selected.is_empty() {
            return;
        }
        let heading = format!("{verb} {}?", counted(selected.len(), noun));
        dialogs::ask(
            parent,
            &heading,
            body,
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("confirm", button),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response == "confirm" {
                    on_confirm(selected);
                }
            },
        );
    }
}

pub(super) fn settings_page(dialog: &adw::Dialog) -> (gtk::Box, gtk::Box, gtk::Button) {
    let groups = gtk::Box::new(gtk::Orientation::Vertical, 24);
    groups.set_margin_start(24);
    groups.set_margin_end(24);
    groups.set_margin_top(18);
    groups.set_margin_bottom(18);

    let restore = gtk::Button::with_label("Restore Defaults");
    let close = gtk::Button::with_label("Close");
    connect_close_button(&close, dialog);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&page_scroller(&groups));
    root.append(&page_footer(&restore, &close));
    (root, groups, restore)
}

fn page_scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(child));
    scroller.set_vexpand(true);
    scroller.set_hexpand(true);
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller
}

pub(super) fn page_footer(action: &gtk::Button, close: &gtk::Button) -> gtk::Box {
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bottom.set_widget_name(super::PAGE_FOOTER_NAME);
    bottom.set_margin_start(12);
    bottom.set_margin_end(12);
    bottom.set_margin_top(8);
    bottom.set_margin_bottom(8);
    bottom.append(action);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bottom.append(&spacer);
    bottom.append(close);
    bottom
}

pub(super) fn connect_close_button(button: &gtk::Button, dialog: &adw::Dialog) {
    let weak = dialog.downgrade();
    button.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            let _ = dialog.close();
        }
    });
}

fn is_effectively_visible(widget: &gtk::Widget, stop_at: &gtk::Widget) -> bool {
    let mut current = Some(widget.clone());
    while let Some(w) = current {
        if &w == stop_at {
            return true;
        }
        if !w.is_visible() {
            return false;
        }
        current = w.parent();
    }
    true
}

fn update_delete_button(button: &gtk::Button, checks: &Checks, list: &gtk::Widget) {
    let count = checks
        .borrow()
        .iter()
        .filter(|(_, check)| check.is_active() && is_effectively_visible(check.upcast_ref(), list))
        .count();
    button.set_sensitive(count > 0);
    if count == 0 {
        button.set_label("Delete Selected");
    } else {
        button.set_label(&format!("Delete Selected ({count})"));
    }
}

pub fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        noun.to_string()
    } else {
        format!("{noun}s")
    }
}

pub fn connect_weak<S: 'static>(
    button: &gtk::Button,
    state: &Rc<S>,
    action: impl Fn(&Rc<S>) + 'static,
) {
    let weak = Rc::downgrade(state);
    button.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade() {
            action(&state);
        }
    });
}

pub fn show_error(dialog: &glib::WeakRef<adw::Dialog>, heading: &str, body: &str) {
    let Some(dialog) = dialog.upgrade() else {
        return;
    };
    dialogs::ask(
        &dialog,
        heading,
        body,
        &[Response::new("close", "Close")],
        "close",
        "close",
        |_| {},
    );
}

pub fn note_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_xalign(0.0);
    label.add_css_class("dim-label");
    label
}

pub fn empty_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("dim-label");
    label.set_margin_top(18);
    label.set_halign(gtk::Align::Center);
    label
}

pub fn section_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("heading");
    label.set_halign(gtk::Align::Start);
    label.set_xalign(0.0);
    label.set_margin_top(8);
    label
}

/// A card row with an optional lead/action, title, detail, badges and warning.
pub fn build_row(
    lead: Lead,
    title: RowTitle<'_>,
    detail: &str,
    badges: &[(String, &'static str)],
    action: Option<&gtk::Button>,
) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("card");
    row.set_margin_start(2);
    row.set_margin_end(2);
    row.set_margin_top(2);
    row.set_margin_bottom(2);
    let warning = matches!(lead, Lead::Warning);
    let plain = matches!(lead, Lead::Plain);
    match lead {
        Lead::Check(check) => {
            let holder = gtk::CenterBox::new();
            holder.set_margin_start(10);
            holder.set_valign(gtk::Align::Center);
            holder.set_size_request(check_lead_width(), -1);
            if !check.is_sensitive()
                && let Some(tip) = check.tooltip_text()
            {
                holder.set_tooltip_text(Some(&tip));
            }
            holder.set_center_widget(Some(&check));
            row.append(&holder);
        }
        Lead::Button(button) => {
            let holder = gtk::CenterBox::new();
            holder.set_margin_start(10);
            holder.set_valign(gtk::Align::Center);
            holder.set_size_request(check_lead_width(), -1);
            if !button.is_sensitive()
                && let Some(tip) = button.tooltip_text()
            {
                holder.set_tooltip_text(Some(&tip));
            }
            holder.set_center_widget(Some(&button));
            row.append(&holder);
        }
        Lead::Icon(icon) => {
            let holder = gtk::CenterBox::new();
            holder.set_margin_start(10);
            holder.set_valign(gtk::Align::Center);
            holder.set_size_request(check_lead_width(), -1);
            holder.set_center_widget(Some(&icon));
            row.append(&holder);
        }
        Lead::Warning => {
            let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
            icon.set_margin_start(10);
            icon.add_css_class("warning");
            icon.set_valign(gtk::Align::Center);
            row.append(&icon);
        }
        Lead::Plain => {}
    }
    let details = gtk::Box::new(gtk::Orientation::Vertical, 2);
    details.set_margin_top(8);
    details.set_margin_bottom(8);
    details.set_margin_end(12);
    details.set_hexpand(true);
    if plain {
        details.set_margin_start(12);
    }
    let title_label: gtk::Widget = match title {
        RowTitle::Path(path) => {
            let label = gtk::Label::new(Some(path));
            label.set_widget_name(PATH_LABEL_NAME);
            label.set_halign(gtk::Align::Start);
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            label.set_xalign(0.0);
            label.add_css_class("monospace");
            label.set_has_tooltip(true);
            let full_path = path.to_string();
            label.connect_query_tooltip(move |label, _, _, _, tooltip| {
                if label.layout().is_ellipsized() {
                    tooltip.set_text(Some(&full_path));
                    true
                } else {
                    false
                }
            });
            // A flat button gives the path the same hover/active highlighting
            // as the clickable script path in Run Script. It is not focusable,
            // so keyboard traversal of the dialog is unchanged. No cursor is
            // set, so it uses the default arrow like the dialog's other buttons.
            let button = gtk::Button::new();
            button.set_widget_name(PATH_BUTTON_NAME);
            button.set_child(Some(&label));
            button.set_halign(gtk::Align::Start);
            button.add_css_class("flat");
            button.add_css_class("based-copy-path-button");
            button.add_css_class("based-card-path-button");
            button.set_can_focus(false);
            button.set_focusable(false);
            button.update_property(&[gtk::accessible::Property::Label("Copy full path")]);
            button.upcast()
        }
        RowTitle::Text(text) => {
            let label = gtk::Label::new(Some(text));
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_xalign(0.0);
            label.upcast()
        }
    };
    details.append(&title_label);
    let meta = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let detail_label = gtk::Label::new(Some(detail));
    detail_label.set_xalign(0.0);
    detail_label.add_css_class("dim-label");
    detail_label.add_css_class("caption");
    if badges.is_empty() {
        detail_label.set_wrap(true);
        detail_label.set_hexpand(true);
    }
    meta.append(&detail_label);
    for (text, class) in badges {
        let badge = gtk::Label::new(Some(text));
        badge.add_css_class("caption");
        badge.add_css_class(class);
        meta.append(&badge);
    }
    details.append(&meta);
    if warning {
        let note = gtk::Label::new(Some("Location unavailable"));
        note.set_halign(gtk::Align::Start);
        note.add_css_class("caption");
        note.add_css_class("warning");
        details.append(&note);
    }
    row.append(&details);
    if let Some(button) = action {
        button.set_margin_end(12);
        row.append(button);
    }
    row
}

/// Natural width of a theme checkbox so button leads match its exact footprint.
fn check_lead_width() -> i32 {
    let (_, natural, _, _) = gtk::CheckButton::new().measure(gtk::Orientation::Horizontal, -1);
    natural.max(24)
}

#[cfg(test)]
mod tests {
    use super::counted;
    #[test]
    fn counted_pluralizes() {
        assert_eq!(counted(1, "baseline"), "baseline");
        assert_eq!(counted(0, "baseline"), "baselines");
        assert_eq!(counted(2, "baseline"), "baselines");
    }
}
