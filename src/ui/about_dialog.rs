//! The About dialog.

use adw::prelude::*;

use crate::ui::toast::{self, ToastKind};

// Version, author and description come from Cargo.toml so they cannot drift.
const APP_NAME: &str = "Based";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const AUTHOR: &str = env!("CARGO_PKG_AUTHORS");
const DESCRIPTION: &str = env!("CARGO_PKG_DESCRIPTION");
const EASTER_EGG_DESCRIPTION: &str = "“It's a great text editor. Probably the best text editor. A text editor like no one's ever seen.”";
const RELEASE_DATE: &str = "November 25, 2026";
const LICENSE_NAME: &str = "MIT License";
const LICENSE_URL: &str = "https://opensource.org/licenses/MIT";

/// Show the About dialog. Everything is visible immediately; there are no
/// Details, Credits or Legal pages.
pub fn present(parent: &adw::ApplicationWindow) {
    build_dialog().present(Some(parent));
}

fn build_dialog() -> adw::Dialog {
    let icon = gtk::Image::from_icon_name(crate::APP_ID);
    icon.set_pixel_size(96);
    icon.set_halign(gtk::Align::Center);

    let name = gtk::Label::new(Some(APP_NAME));
    name.add_css_class("about-app-name");
    let subtitle = gtk::Label::new(Some("Text Editor"));
    subtitle.add_css_class("title-4");
    subtitle.add_css_class("dim-label");
    let branding = gtk::Box::new(gtk::Orientation::Vertical, 2);
    branding.append(&name);
    branding.append(&subtitle);

    let toast_overlay = adw::ToastOverlay::new();

    // The version is a blue pill button that copies itself to the clipboard.
    let version = gtk::Button::with_label(APP_VERSION);
    version.add_css_class("pill");
    version.add_css_class("suggested-action");
    version.add_css_class("version-pill");
    version.set_halign(gtk::Align::Center);
    version.set_margin_bottom(12);
    {
        let toast_overlay = toast_overlay.downgrade();
        version.connect_clicked(move |button| {
            button.clipboard().set_text(APP_VERSION);
            let Some(toast_overlay) = toast_overlay.upgrade() else {
                return;
            };
            let toast = toast::new(ToastKind::Success, "Version copied to clipboard");
            toast.set_timeout(2);
            toast_overlay.add_toast(toast);
        });
    }

    let description = if gtk::glib::random_int_range(0, 10) == 0 {
        centered_label(EASTER_EGG_DESCRIPTION)
    } else {
        centered_label(&format!(
            "{DESCRIPTION}. Review changes without a repository."
        ))
    };

    let released = centered_label(&format!("Released {RELEASE_DATE}."));
    released.add_css_class("dim-label");

    let copyright = centered_label(&format!("© 2026 {AUTHOR}"));

    let license = centered_markup_label(&format!(
        "This application comes with absolutely no warranty. See the \
         <a href=\"{LICENSE_URL}\">{LICENSE_NAME}</a> for details."
    ));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_start(24);
    content.set_margin_end(24);
    content.set_margin_top(0);
    content.set_margin_bottom(24);
    content.append(&icon);
    content.append(&branding);
    content.append(&version);
    content.append(&description);
    content.append(&released);
    content.append(&copyright);
    content.append(&license);

    let header = adw::HeaderBar::new();
    header.set_show_title(false);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    toast_overlay.set_child(Some(&toolbar));

    let dialog = adw::Dialog::builder()
        .title("About Based")
        .content_width(420)
        .build();
    dialog.set_child(Some(&toast_overlay));
    dialog
}

#[cfg(test)]
pub(crate) fn build_for_test() -> adw::Dialog {
    build_dialog()
}

fn centered_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_justify(gtk::Justification::Center);
    label
}

/// Markup is opt-in: Cargo metadata such as the author name is plain text and
/// must not be parsed as Pango markup.
fn centered_markup_label(markup: &str) -> gtk::Label {
    let label = centered_label("");
    label.set_use_markup(true);
    label.set_markup(markup);
    label
}
