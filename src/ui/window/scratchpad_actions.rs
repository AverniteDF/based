//! Scratchpad swatches, tab activation, and debounced saves.

use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::core::fsutil;
use crate::core::fsutil::ReadError;
use crate::core::scratchpads::Scratchpad;
use crate::core::tabs;
use crate::ui::toast::ToastKind;

use super::{AppWindow, DocumentTab};

pub(super) const SAVE_COPY_LABEL: &str = "Save a Copy…";

fn swatch_icon(pad: Scratchpad) -> gio::BytesIcon {
    let color = match pad {
        Scratchpad::Red => "#e45a65",
        Scratchpad::Amber => "#efaa36",
        Scratchpad::Green => "#62b964",
        Scratchpad::Blue => "#5299ec",
        Scratchpad::Violet => "#a47ae2",
    };
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">
<rect x="1.5" y="1.5" width="13" height="13" rx="3" fill="{color}" stroke="#303030"/>
<rect x="0.5" y="0.5" width="15" height="15" rx="4" fill="none" stroke="#e0e0e0"/>
</svg>"##
    );
    gio::BytesIcon::new(&glib::Bytes::from_owned(svg.into_bytes()))
}

impl AppWindow {
    pub(super) fn build_scratchpad_row(self: &Rc<Self>) -> gtk::Box {
        let this = self;
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        row.set_margin_start(6);
        row.set_margin_end(6);
        row.set_homogeneous(true);
        for pad in Scratchpad::ALL {
            let button = gtk::Button::new();
            button.set_child(Some(&gtk::Image::from_gicon(&swatch_icon(pad))));
            button.update_property(&[gtk::accessible::Property::Label(pad.name())]);
            button.connect_clicked(weak_handler!(this, |_| {
                this.open_popover.popdown();
                this.open_scratchpad(pad);
            }));
            row.append(&button);
        }
        row
    }

    pub(super) fn open_scratchpad(self: &Rc<Self>, pad: Scratchpad) {
        match self.load_scratchpad(pad) {
            Ok((tab, opened)) => {
                self.tab_view.set_selected_page(tab.page());
                self.sync_active_tab_chrome();
                tab.editor_view.grab_focus();
                if opened && tab.flags.read_only.get() {
                    self.toast(
                        ToastKind::Warning,
                        "The scratchpad contains tab characters and was opened read-only",
                    );
                }
            }
            Err(err) => self.show_error(
                "Could not open scratchpad",
                &format!("{}: {err}", pad.name()),
            ),
        }
    }

    pub(super) fn load_scratchpad(
        self: &Rc<Self>,
        pad: Scratchpad,
    ) -> Result<(Rc<DocumentTab>, bool), ReadError> {
        let existing = self
            .tabs
            .borrow()
            .iter()
            .find(|tab| tab.scratchpad.get() == Some(pad))
            .cloned();
        if let Some(tab) = existing {
            return Ok((tab, false));
        }

        let text = pad.load(&self.scratchpad_root)?.unwrap_or_default();
        let tab = match self.try_active_tab() {
            Some(tab) if tab.is_empty_untitled() => tab,
            _ => self.create_tab(),
        };
        tab.scratchpad.set(Some(pad));
        tab.page().set_icon(Some(&swatch_icon(pad)));
        let read_only = tabs::contains_tab(&text);
        tab.set_editor_text(&text);
        tab.doc.borrow_mut().record_saved_text(text);
        tab.reset_cursor_to_top();
        self.set_read_only_for(&tab, read_only);
        self.set_tab_widget_tooltip_enabled(&tab, false);
        Ok((tab, true))
    }

    pub(super) fn schedule_scratchpad_save(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        tab.cancel_scratchpad_save();
        let Some(delay) = self.behavior.get().scratchpad_autosave.delay() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let timer = glib::timeout_add_local_once(delay, move || {
            let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            tab.scratchpad_save_timer.borrow_mut().take();
            if let Err(err) = this.save_scratchpad(&tab)
                && !tab.scratchpad_save_failed.replace(true)
            {
                this.toast(ToastKind::Warning, &err);
            }
        });
        *tab.scratchpad_save_timer.borrow_mut() = Some(timer);
    }

    pub(super) fn save_scratchpad(&self, tab: &DocumentTab) -> Result<(), String> {
        tab.cancel_scratchpad_save();
        let pad = tab.scratchpad.get().expect("scratchpad tab");
        if tab.flags.dirty.get() {
            let text = tab.current_text();
            let mut doc = tab.doc.borrow_mut();
            if doc.differs_from(&text) {
                pad.save(&self.scratchpad_root, doc.text(), &text)
                    .map_err(|err| format!("Could not save {}: {err}", pad.name()))?;
                doc.record_saved_text(text);
                self.clear_edit_for(tab);
            }
        }
        tab.scratchpad_save_failed.set(false);
        tab.flags.dirty.set(false);
        self.update_title_for(tab);
        Ok(())
    }

    /// Keep the app-owned storage out of the ordinary file-open and save flows.
    pub(super) fn is_scratchpad_storage(&self, canonical: &Path) -> bool {
        fsutil::canonical_target(&self.scratchpad_root)
            .is_ok_and(|root| canonical.starts_with(root))
    }
}

impl DocumentTab {
    pub(super) fn cancel_scratchpad_save(&self) {
        if let Some(timer) = self.scratchpad_save_timer.borrow_mut().take() {
            timer.remove();
        }
    }
}
