//! Scratchpad swatches, tab activation, and debounced saves.

use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::core::fsutil;
use crate::core::fsutil::ReadError;
use crate::core::scratchpads::Scratchpad;
use crate::ui::toast::ToastKind;

use super::{AppWindow, DocumentTab};

pub(super) const SAVE_COPY_LABEL: &str = "Save a Copy…";

pub(crate) fn swatch_icon(pad: Scratchpad) -> gio::BytesIcon {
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

pub(super) fn swatch_button(pad: Scratchpad) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_child(Some(&gtk::Image::from_gicon(&swatch_icon(pad))));
    button.update_property(&[gtk::accessible::Property::Label(pad.name())]);
    button
}

impl AppWindow {
    pub(super) fn build_scratchpad_row(self: &Rc<Self>) -> gtk::Box {
        let this = self;
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        row.set_homogeneous(true);
        for pad in Scratchpad::ALL {
            let button = swatch_button(pad);
            button.connect_clicked(weak_handler!(this, |_| {
                this.open_popover.popdown();
                this.open_scratchpad(pad);
            }));
            row.append(&button);
        }
        row
    }

    pub(super) fn materialize_scratchpad_shell(
        self: &Rc<Self>,
        shell: Rc<super::tab::TabShell>,
        pad: Scratchpad,
        view: crate::core::session_layout::TabViewState,
    ) -> Result<Rc<DocumentTab>, (String, String)> {
        let text = pad
            .load(&self.scratchpad_root)
            .map_err(|err| {
                (
                    "Could not open scratchpad".to_string(),
                    format!("{}: {err}", pad.name()),
                )
            })?
            .unwrap_or_default();
        self.shells.borrow_mut().remove(&shell.page);
        let tab = self.create_live_tab_for_shell(&shell);
        tab.scratchpad.set(Some(pad));
        tab.page().set_icon(Some(&swatch_icon(pad)));
        tab.set_editor_text(&text);
        tab.doc.borrow_mut().record_saved_text(text);
        tab.reset_cursor_to_top();
        self.set_word_wrap_for(&tab, view.word_wrap);
        self.set_read_only_for(&tab, view.read_only);
        self.refresh_pinned_scripts_for(&tab);
        self.set_tab_widget_tooltip_enabled(&tab, false);
        shell.host.append(&tab.stack);
        Ok(tab)
    }

    pub(super) fn open_scratchpad(self: &Rc<Self>, pad: Scratchpad) {
        if let Some(shell) = self.shell_for_scratchpad(pad) {
            self.tab_view.set_selected_page(&shell.page);
            if let Some(tab) = self.tab_by_id(shell.id) {
                self.sync_active_tab_chrome();
                tab.editor_view.grab_focus();
            }
            return;
        }
        match self.load_scratchpad(pad) {
            Ok(tab) => {
                self.tab_view.set_selected_page(tab.page());
                self.sync_active_tab_chrome();
                tab.editor_view.grab_focus();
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
    ) -> Result<Rc<DocumentTab>, ReadError> {
        let existing = self
            .tabs
            .borrow()
            .iter()
            .find(|tab| tab.scratchpad.get() == Some(pad))
            .cloned();
        if let Some(tab) = existing {
            return Ok(tab);
        }

        let text = pad.load(&self.scratchpad_root)?.unwrap_or_default();
        let tab = match self.try_active_tab() {
            Some(tab) if tab.is_empty_untitled() => tab,
            _ => self.create_tab_with_key(|_| super::tab::TabSortKey::Scratchpad(pad)),
        };
        tab.scratchpad.set(Some(pad));
        tab.page().set_icon(Some(&swatch_icon(pad)));
        tab.set_editor_text(&text);
        tab.doc.borrow_mut().record_saved_text(text);
        tab.reset_cursor_to_top();
        self.set_read_only_for(&tab, false);
        self.set_tab_widget_tooltip_enabled(&tab, false);
        self.sort_tabs_if_enabled();
        Ok(tab)
    }

    pub(super) fn schedule_scratchpad_save(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        tab.cancel_scratchpad_save();
        let Some(delay) = self.behavior.borrow().clone().scratchpad_autosave.delay() else {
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

    /// Compare the directory entry itself, so moving an alias outside storage
    /// is allowed but moving the storage directory or an ancestor is refused.
    pub(super) fn affects_scratchpad_storage(&self, path: &Path) -> bool {
        let root = fsutil::canonical_target(&self.scratchpad_root)
            .unwrap_or_else(|_| self.scratchpad_root.clone());
        let entry = path
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(path.file_name())
            .map_or_else(|| path.to_path_buf(), |(parent, name)| parent.join(name));
        entry.starts_with(&root)
            || root.starts_with(&entry)
            || entry.starts_with(&self.scratchpad_root)
            || self.scratchpad_root.starts_with(&entry)
    }
}

impl DocumentTab {
    pub(super) fn cancel_scratchpad_save(&self) {
        if let Some(timer) = self.scratchpad_save_timer.borrow_mut().take() {
            timer.remove();
        }
    }
}
