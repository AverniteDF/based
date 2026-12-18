//! Staged font fields; Apply Font updates all content views via their CSS class.

use std::rc::Rc;

use adw::prelude::*;

use crate::core::appearance::{Appearance, MAX_FONT_SIZE_PT, MIN_FONT_SIZE_PT};
use crate::ui::{
    theme,
    toast::{self, ToastKind},
};

pub(super) struct FontControls {
    pub group: adw::PreferencesGroup,
    family: gtk::Entry,
    size: gtk::SpinButton,
}

impl FontControls {
    pub fn reset_fields(&self) {
        let defaults = Appearance::default();
        self.family.set_text(defaults.font_family());
        self.size.set_value(defaults.font_size_pt() as f64);
        // Also replace any uncommitted spin-button text when the value is unchanged.
        self.size.set_text(&defaults.font_size_pt().to_string());
    }

    /// Report whether the draft fields are at defaults, including uncommitted text.
    pub(super) fn observe_defaults(
        &self,
        update: impl Fn(bool) -> bool + 'static,
    ) -> Rc<dyn Fn() -> bool> {
        let family = self.family.downgrade();
        let size = self.size.downgrade();
        let check: Rc<dyn Fn() -> bool> = Rc::new(move || {
            let (Some(family), Some(size)) = (family.upgrade(), size.upgrade()) else {
                return false;
            };
            let defaults = Appearance::default();
            update(
                family.text() == defaults.font_family()
                    && size.text() == defaults.font_size_pt().to_string(),
            )
        });
        let refresh = check.clone();
        self.family.connect_changed(move |_| {
            refresh();
        });
        let refresh = check.clone();
        self.size.connect_changed(move |_| {
            refresh();
        });
        check();
        check
    }
}

pub(super) fn build(toasts: &adw::ToastOverlay, persist: bool) -> FontControls {
    let current = theme::appearance();
    let group = adw::PreferencesGroup::builder().title("Fonts").build();

    let family = gtk::Entry::new();
    family.set_text(current.font_family());
    family.set_hexpand(true);
    family.set_valign(gtk::Align::Center);
    family.set_tooltip_text(Some(
        "Comma-separated family names, for example Fira Code, monospace",
    ));
    let browse = gtk::Button::with_label("...");
    browse.set_valign(gtk::Align::Center);
    {
        let family = family.downgrade();
        browse.connect_clicked(move |button| {
            if let Some(family) = family.upgrade() {
                super::font_chooser::present(button, &family);
            }
        });
    }
    let family_controls = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    family_controls.add_css_class("linked");
    family_controls.set_hexpand(true);
    family_controls.set_valign(gtk::Align::Center);
    family_controls.append(&family);
    family_controls.append(&browse);
    let family_row = adw::ActionRow::new();
    family_row.set_title("Font family");
    family_row.set_subtitle("First installed family is used");
    family_row.add_suffix(&family_controls);
    family_row.set_activatable_widget(Some(&family));
    family_row.set_focusable(false);
    group.add(&family_row);

    let size = gtk::SpinButton::with_range(MIN_FONT_SIZE_PT as f64, MAX_FONT_SIZE_PT as f64, 1.0);
    size.set_digits(0);
    size.set_numeric(true);
    size.set_value(current.font_size_pt() as f64);
    size.set_valign(gtk::Align::Center);
    crate::ui::disable_scroll_wheel(&size);
    crate::ui::restrict_int_input(&size, false);
    let size_row = adw::ActionRow::new();
    size_row.set_title("Font size (pt)");
    size_row.set_subtitle("Editor, diff panes and line numbers");
    size_row.add_suffix(&size);
    size_row.set_activatable_widget(Some(&size));
    size_row.set_focusable(false);
    group.add(&size_row);

    let apply = gtk::Button::with_label("Apply");
    apply.add_css_class("suggested-action");
    apply.add_css_class("baseline-header-button");
    apply.set_valign(gtk::Align::Center);
    let fields = FontControls {
        group: group.clone(),
        family: family.clone(),
        size: size.clone(),
    };
    let apply_font: Rc<dyn Fn()> = {
        let weak_family = family.downgrade();
        let weak_size = size.downgrade();
        let weak_toasts = toasts.downgrade();
        Rc::new(move || {
            let (Some(family), Some(size)) = (weak_family.upgrade(), weak_size.upgrade()) else {
                return;
            };
            // Commit text that has not yet lost focus before reading the adjustment.
            size.update();
            let value = match theme::appearance()
                .with_font(family.text().as_str(), size.value_as_int() as u32)
            {
                Ok(value) => value,
                Err(message) => {
                    if let Some(toasts) = weak_toasts.upgrade() {
                        toasts.add_toast(toast::new(ToastKind::Warning, message));
                    }
                    return;
                }
            };
            theme::apply_appearance(value.clone());
            let result = if persist {
                value.save_to(&Appearance::default_path())
            } else {
                Ok(())
            };
            if let Some(toasts) = weak_toasts.upgrade() {
                let notice = match result {
                    Ok(()) => toast::new(ToastKind::Success, "Font applied"),
                    Err(err) => toast::new(
                        ToastKind::Warning,
                        &format!("Font applied, but could not be remembered: {err}"),
                    ),
                };
                toasts.add_toast(notice);
            }
        })
    };
    {
        let apply_font = apply_font.clone();
        apply.connect_clicked(move |_| apply_font());
    }
    {
        let apply_font = apply_font.clone();
        size.connect_activate(move |_| apply_font());
    }
    {
        // GtkSpinButton suppresses its activate signal on the first Enter after
        // the text was edited: that press only commits the typed value. Apply
        // here, after committing the text ourselves, so one Enter is enough.
        let apply_font = apply_font.clone();
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-font-size-enter"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, _| {
            if matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter) {
                apply_font();
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        size.add_controller(keys);
    }
    {
        let apply_font = apply_font.clone();
        family.connect_activate(move |_| apply_font());
    }
    let sync_apply_visible: Rc<dyn Fn() -> bool> = {
        let weak_apply = apply.downgrade();
        let weak_family = family.downgrade();
        let weak_size = size.downgrade();
        Rc::new(move || {
            let (Some(apply), Some(family), Some(size)) = (
                weak_apply.upgrade(),
                weak_family.upgrade(),
                weak_size.upgrade(),
            ) else {
                return false;
            };
            let current = theme::appearance();
            let dirty = family.text() != current.font_family()
                || size.text() != current.font_size_pt().to_string();
            if !dirty && apply.has_focus() {
                family.grab_focus();
            }
            apply.set_visible(dirty);
            true
        })
    };
    {
        let sync = sync_apply_visible.clone();
        family.connect_changed(move |_| {
            sync();
        });
    }
    {
        let sync = sync_apply_visible.clone();
        size.connect_changed(move |_| {
            sync();
        });
    }
    {
        let sync = sync_apply_visible.clone();
        theme::on_appearance(move || sync());
    }
    sync_apply_visible();
    group.set_header_suffix(Some(&apply));
    fields
}
