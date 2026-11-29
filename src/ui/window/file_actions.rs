//! File handling of the main window: new tab, open in tab (with duplicate-tab
//! focusing and same-tab reload), save with an external-change overwrite guard,
//! save as (with baseline carry-over), rename or move, the Convert Tabs prompt,
//! external-change handling, save-then-continue flow and sequential tab/window
//! close confirmation.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::core::LARGE_FILE_WARNING_BYTES;
use crate::core::document::{DiskChange, Document};
use crate::core::fsutil;
use crate::core::pending::{AfterOpen, ExternalCheck, PendingAction};
use crate::core::rename::{self, BaselineMove, RenameError};
use crate::core::snapshot_store::LinkMode;
use crate::core::tabs;
use crate::ui::dialogs::{self, Response};
use crate::ui::toast::ToastKind;

use super::diff_actions::AfterDiscardReview;
use super::scratchpad_actions::SAVE_COPY_LABEL;
use super::tab::DocumentTab;
use super::{AppWindow, add_action, add_string_action, connect_button};

/// How a freshly opened file is presented under the no-tab policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenMode {
    /// Editable, text exactly as on disk.
    Normal,
    /// Tabs were converted to spaces, so the buffer differs from disk and
    /// the document starts out dirty.
    ConvertedTabs,
    /// Tabs left intact and the editor locked.
    ReadOnly,
}

/// Keep viewing the original text as the safe, default choice on open/reload.
pub(super) fn convert_tabs_dialog() -> adw::AlertDialog {
    dialogs::build(
        "Convert Tabs",
        "The target file contains tab characters. Convert them to spaces?",
        &[
            Response::new("cancel", "Cancel"),
            Response::destructive("yes", "Yes"),
            Response::suggested("no", "No (Read Only)"),
        ],
        "no",
        "cancel",
    )
}

/// Label for the save action in the unsaved-changes prompt. An untitled
/// document can only be saved through the file chooser, which is Save As.
pub(super) fn save_action_label(has_path: bool) -> &'static str {
    if has_path { "Save" } else { "Save As" }
}

impl AppWindow {
    /// Save As and Rename or Move are unavailable while the active tab is in
    /// Diff Mode. New File and Open File remain enabled because they open tabs.
    pub(super) fn update_file_actions(&self) {
        let tab = self.try_active_tab();
        let enabled = !tab.as_ref().is_some_and(|tab| tab.diff_active());
        let is_scratchpad = tab.is_some_and(|tab| tab.scratchpad.get().is_some());
        self.set_action_enabled("save-as", enabled);
        self.set_action_enabled("rename", enabled && !is_scratchpad);
        self.update_open_tooltip();
    }

    /// The Open button keeps its shortcut tooltip while its menu is not showing.
    pub(super) fn update_open_tooltip(&self) {
        let tooltip = (!self.open_popover.is_visible()).then_some("Open File (Ctrl+O)");
        self.open_button.set_tooltip_text(tooltip);
    }

    /// Connect the file-related actions and window signals. Called once from
    /// `connect_signals`; every handler holds the window weakly.
    pub(super) fn connect_file_actions(this: &Rc<Self>) {
        let window = &this.window;
        add_action(window, this, "new", |this| {
            this.new_tab_and_select();
        });
        add_action(window, this, "open", |this| this.request_open_dialog());
        add_string_action(window, this, "open-recent", |this, path| {
            this.open_path_in_tab(&PathBuf::from(path), true);
        });
        add_action(window, this, "save", |this| {
            let tab = this.active_tab();
            this.save_then_for(&tab, None);
        });
        add_action(window, this, "save-as", |this| {
            let tab = this.active_tab();
            this.save_as_then_for(&tab, None);
        });
        add_action(window, this, "rename", |this| {
            let tab = this.active_tab();
            this.show_rename_for(&tab);
        });

        connect_button(&this.new_button, this, |this| {
            this.new_tab_and_select();
        });

        {
            let weak = Rc::downgrade(this);
            this.window.connect_close_request(move |_| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if this.allow_close.get() {
                    return glib::Propagation::Proceed;
                }
                if this.window.visible_dialog().is_some() {
                    return glib::Propagation::Stop;
                }
                if this.request_close_window_inner() {
                    glib::Propagation::Proceed
                } else {
                    glib::Propagation::Stop
                }
            });
        }

        {
            let weak = Rc::downgrade(this);
            this.window.connect_is_active_notify(move |window| {
                if !window.is_active() {
                    return;
                }
                let Some(this) = weak.upgrade() else {
                    return;
                };
                this.update_diff_button();
                if let Some(tab) = this.try_active_tab()
                    && !tab.flags.external_dialog_open.get()
                {
                    this.check_external_for(&tab, ExternalCheck::Focus);
                }
            });
        }
    }

    /// Put `tab`'s document text into its editor under `mode`.
    fn show_document_text_for(&self, tab: &DocumentTab, mode: OpenMode) {
        tab.status.dismiss_read_only_warning();
        let mut text = tab.doc.borrow().text().to_string();
        let mut mode = mode;
        if mode == OpenMode::Normal && tabs::contains_tab(&text) {
            mode = OpenMode::ReadOnly;
            self.toast(
                ToastKind::Warning,
                "The file gained tab characters while loading, so it was opened read-only",
            );
        }
        if mode == OpenMode::ConvertedTabs {
            text = tabs::convert_tabs(&text);
        }
        self.clear_edit_for(tab);
        tab.set_editor_text(&text);
        tab.flags.dirty.set(mode == OpenMode::ConvertedTabs);
        self.set_read_only_for(tab, mode == OpenMode::ReadOnly);
    }

    fn load_document_into(&self, tab: &DocumentTab, document: Document, mode: OpenMode) {
        *tab.doc.borrow_mut() = document;
        *tab.untitled_name.borrow_mut() = None;
        tab.flags.declined_reload_mtime.set(None);
        self.show_document_text_for(tab, mode);
        tab.reset_cursor_to_top();
        tab.stack.set_visible_child_name("editor");
        *tab.diff_state.borrow_mut() = None;
        tab.search_bar.set_search_mode(false);
        self.update_title_for(tab);
        if self.is_active_tab(tab) {
            self.update_diff_button();
            tab.editor_view.grab_focus();
        }
    }

    /// Restore a file quietly. Tab-containing files open read-only so a
    /// session with several such files doesn't queue Convert Tabs dialogs.
    pub(super) fn restore_file_tab(self: &Rc<Self>, path: &Path) -> Option<Rc<DocumentTab>> {
        let document = Document::open(path).ok()?;
        let canonical = document.path()?;
        if self.is_scratchpad_storage(canonical) {
            return None;
        }
        if let Some(tab) = self.tab_for_canonical_path(canonical) {
            return Some(tab);
        }
        let mode = if tabs::contains_tab(document.text()) {
            OpenMode::ReadOnly
        } else {
            OpenMode::Normal
        };
        let tab = match self.try_active_tab() {
            Some(tab) if tab.is_empty_untitled() => tab,
            _ => self.create_tab(),
        };
        self.load_document_into(&tab, document, mode);
        Some(tab)
    }

    /// Open `path` in a tab: focus its existing tab if already open (reloading
    /// if `reload_if_active` and it is already the active tab), otherwise reuse
    /// an untouched empty untitled active tab or spawn a new tab.
    pub(super) fn open_path_in_tab(self: &Rc<Self>, path: &Path, reload_if_active: bool) {
        self.open_path_in_tab_then(path, reload_if_active, |_, _| {});
    }

    /// Open `path` in a tab and invoke `on_loaded` once the buffer is ready.
    pub(super) fn open_path_in_tab_then(
        self: &Rc<Self>,
        path: &Path,
        reload_if_active: bool,
        on_loaded: impl FnOnce(&Rc<Self>, &Rc<DocumentTab>) + 'static,
    ) {
        if let Some(existing) = self.tab_for_open_path(path) {
            if let Some(canon) = existing.path_for_snapshot() {
                self.recent.record(&canon);
            }
            if reload_if_active && self.is_active_tab(&existing) {
                self.request_reload_for(&existing);
            } else {
                self.tab_view.set_selected_page(existing.page());
                if existing.doc.borrow().path().is_some() {
                    on_loaded(self, &existing);
                }
            }
            return;
        }

        let document = match Document::open(path) {
            Ok(document) => document,
            Err(err) => {
                self.show_error("Could not open file", &err.open_message());
                return;
            }
        };
        if document
            .path()
            .is_some_and(|path| self.is_scratchpad_storage(path))
        {
            self.show_error(
                "Could not open file",
                "Open scratchpads from the Open File menu.",
            );
            return;
        }

        let active = self.try_active_tab();
        let (tab, after) = match active {
            Some(tab) if tab.is_empty_untitled() => (tab, AfterOpen::Stay),
            _ => {
                let tab = self.create_tab();
                self.tab_view.set_selected_page(tab.page());
                let id = tab.id;
                (tab, AfterOpen::CloseTabOnCancel(id))
            }
        };
        Self::open_document_into_tab(self, &tab, document, path, after, on_loaded);
    }

    /// Load an already-read `document` into `tab`, prompting for Convert Tabs
    /// when needed.
    fn open_document_into_tab(
        this: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        document: Document,
        path: &Path,
        after: AfterOpen,
        on_loaded: impl FnOnce(&Rc<Self>, &Rc<DocumentTab>) + 'static,
    ) {
        let large = std::fs::metadata(path)
            .map(|meta| meta.len() > LARGE_FILE_WARNING_BYTES)
            .unwrap_or(false);

        if !tabs::contains_tab(document.text()) {
            this.finish_open_for(tab, document, OpenMode::Normal, large);
            on_loaded(this, tab);
            return;
        }

        if let Some(canonical) = document.path() {
            tab.pending_open.replace(Some(canonical.to_path_buf()));
        }
        let opener = this.clone();
        let target_tab = tab.clone();
        this.prompt_convert_tabs(move |mode| match mode {
            Some(mode) => {
                opener.finish_open_for(&target_tab, document, mode, large);
                on_loaded(&opener, &target_tab);
            }
            None => opener.abort_open_for(&target_tab, after),
        });
    }

    fn abort_open_for(&self, tab: &DocumentTab, after: AfterOpen) {
        tab.pending_open.replace(None);
        match after {
            AfterOpen::Stay => {}
            AfterOpen::CloseTabOnCancel(id) => {
                self.close_tab_by_id_immediately(id);
            }
        }
    }

    /// Ask what to do with a file that contains tab characters.
    fn prompt_convert_tabs(&self, on_choice: impl FnOnce(Option<OpenMode>) + 'static) {
        dialogs::choose(&convert_tabs_dialog(), &self.window, move |response| {
            on_choice(match response {
                "yes" => Some(OpenMode::ConvertedTabs),
                "no" => Some(OpenMode::ReadOnly),
                _ => None,
            })
        });
    }

    /// Lock immediately; unlocking tabs requires conversion under the no-tab policy.
    pub(super) fn request_read_only_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, read_only: bool) {
        tab.editor_view.grab_focus();
        if tab.diff_active() || read_only == tab.flags.read_only.get() {
            return;
        }
        if read_only {
            self.set_read_only_for(tab, true);
            return;
        }
        if !tabs::contains_tab(&tab.current_text()) {
            self.set_read_only_for(tab, false);
            return;
        }
        let this = self.clone();
        let tab = tab.clone();
        self.prompt_convert_tabs(move |mode| {
            if mode == Some(OpenMode::ConvertedTabs) {
                this.convert_buffer_tabs_for(&tab);
                this.set_read_only_for(&tab, false);
            }
        });
    }

    fn convert_buffer_tabs_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let buffer = &tab.editor_buffer;
        let offset = buffer.cursor_position();
        let converted = tabs::convert_tabs(&tab.current_text());
        tab.set_editor_text(&converted);
        buffer.place_cursor(&buffer.iter_at_offset(offset));
        self.record_user_edit_for(tab);
    }

    fn finish_open_for(&self, tab: &DocumentTab, document: Document, mode: OpenMode, large: bool) {
        tab.pending_open.replace(None);
        if let Some(path) = document.path() {
            self.recent.record(path);
        }
        self.load_document_into(tab, document, mode);
        if large {
            self.toast(
                ToastKind::Warning,
                "Large file: diffing runs in-process and may be slow",
            );
        }
    }

    pub(super) fn request_open_dialog(self: &Rc<Self>) {
        self.show_open_dialog_with(None, None);
    }

    /// Open a path typed into the Open menu's path field. Relative paths
    /// resolve from the active tab's folder, falling back to the open Folder
    /// Sidebar root, then home.
    pub(super) fn request_open_location(self: &Rc<Self>, text: &str) {
        let current = self.try_active_tab().and_then(|t| t.path_for_snapshot());
        let sidebar_root = self.explorer.root_folder();
        let Some(path) = resolve_open_location(text, current.as_deref(), sidebar_root.as_deref())
        else {
            return;
        };

        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => {
                self.reject_open_location();
                return;
            }
        };
        match location_kind(&metadata) {
            LocationKind::Folder => {
                self.open_popover.popdown();
                self.show_open_dialog_with(Some(&path), None);
                return;
            }
            LocationKind::Device => {
                self.open_popover.popdown();
                self.show_open_dialog_with(None, Some(&path));
                return;
            }
            LocationKind::Other => {
                self.reject_open_location();
                return;
            }
            LocationKind::Regular => {}
        }

        if let Err(err) = Document::open(&path) {
            match err {
                fsutil::ReadError::TooLarge { .. }
                | fsutil::ReadError::NotUtf8
                | fsutil::ReadError::NulByte => {
                    self.show_error("Could not open file", &err.open_message());
                }
                _ => self.reject_open_location(),
            }
            return;
        }
        self.open_popover.popdown();
        self.open_path_in_tab(&path, true);
    }

    fn reject_open_location(&self) {
        if let Some(row) = self.open_location_row.borrow().as_ref() {
            row.flash_error();
        }
    }

    /// The user re-opened the document already loaded in the active tab. Treat
    /// that as an explicit reload from disk.
    fn request_reload_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if tab.diff_active() {
            return;
        }
        if tab.flags.dirty.get() {
            let this = self.clone();
            let tab = tab.clone();
            dialogs::ask(
                &self.window,
                "Reload from Disk?",
                "The document has unsaved changes.",
                &[
                    Response::new("cancel", "Cancel"),
                    Response::destructive("reload", "Reload from Disk"),
                ],
                "cancel",
                "cancel",
                move |response| {
                    if response == "reload" {
                        tab.flags.external_dialog_open.set(true);
                        this.reload_from_disk_for(&tab, ExternalCheck::Focus);
                    }
                },
            );
            return;
        }

        let disk = tab.doc.borrow().read_disk();
        match disk {
            Ok(text) if text == tab.current_text() => {
                if let Err(err) = tab.doc.borrow_mut().adopt_disk_mtime() {
                    self.show_error("Could not reload file", &err.to_string());
                    return;
                }
                self.toast(
                    ToastKind::Info,
                    "Document is identical with its file on disk",
                );
            }
            _ => {
                tab.flags.external_dialog_open.set(true);
                self.reload_from_disk_for(tab, ExternalCheck::Focus);
            }
        }
    }

    fn show_open_dialog_with(self: &Rc<Self>, folder: Option<&Path>, file: Option<&Path>) {
        let dialog = gtk::FileDialog::builder()
            .title("Open File")
            .modal(true)
            .build();
        if let Some(folder) = folder {
            dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        if let Some(file) = file {
            dialog.set_initial_file(Some(&gio::File::for_path(file)));
        }
        let this = self.clone();
        dialog.open(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |result| Self::finish_open_dialog(&this, result),
        );
    }

    pub(super) fn finish_open_dialog(this: &Rc<Self>, result: Result<gio::File, glib::Error>) {
        if let Ok(file) = result
            && let Some(path) = file.path()
        {
            this.open_path_in_tab(&path, true);
        } else {
            this.restore_content_focus();
        }
    }

    pub(super) fn persist_for(&self, tab: &DocumentTab, path: Option<&Path>) -> Result<(), String> {
        let text = tab.current_text();
        let mut doc = tab.doc.borrow_mut();
        let result = match path {
            Some(path) => doc.save_as(path, text),
            None => doc.save_live(text),
        };
        match result {
            Ok(()) => {
                drop(doc);
                if path.is_some()
                    && let Some(saved) = tab.path_for_snapshot()
                {
                    self.recent.record(&saved);
                }
                tab.flags.dirty.set(false);
                self.update_title_for(tab);
                if self.is_active_tab(tab) {
                    self.update_diff_button();
                }
                self.refresh_explorer_diffs();
                Ok(())
            }
            Err(err) => Err(err.to_string()),
        }
    }

    pub(super) fn save_then_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        then: Option<PendingAction>,
    ) {
        if tab.scratchpad.get().is_some() {
            match (self.save_scratchpad(tab), then) {
                (Ok(()), Some(action)) => self.run_pending_for(tab, action),
                (Ok(()), None) => self.toast(ToastKind::Success, "Saved"),
                (Err(err), Some(action)) => {
                    self.confirm_scratchpad_close_failure(tab, action, &err);
                }
                (Err(err), None) => self.show_error("Could not save scratchpad", &err),
            }
            return;
        }
        if tab.doc.borrow().path().is_none() {
            self.save_as_then_for(tab, then);
            return;
        }

        let change = tab.doc.borrow().disk_change();
        match change {
            DiskChange::Unchanged => self.save_now_for(tab, then),
            DiskChange::Modified(time) => self.confirm_overwrite_save_for(tab, time, then),
            DiskChange::Unavailable(err) => {
                self.cancel_pending_close(then.as_ref());
                self.show_error(
                    "Could not save",
                    &format!("The current file is unavailable: {err}\n\nUse Save As to save to a different path."),
                );
            }
        }
    }

    fn save_now_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, then: Option<PendingAction>) {
        match self.persist_for(tab, None) {
            Ok(()) => {
                self.toast(ToastKind::Success, "Saved");
                if tab.diff_active() {
                    self.update_diff_timestamps_for(tab);
                }
                if let Some(action) = then {
                    self.run_pending_for(tab, action);
                }
            }
            Err(err) => {
                self.cancel_pending_close(then.as_ref());
                self.show_error("Could not save", &err);
            }
        }
    }

    fn confirm_overwrite_save_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        observed: SystemTime,
        then: Option<PendingAction>,
    ) {
        if tab.flags.external_dialog_open.replace(true) {
            return;
        }
        let dialog = dialogs::build(
            "File changed on disk",
            "The file changed on disk since it was opened or last saved. Saving now \
             will replace the version on disk.",
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("overwrite", "Overwrite"),
            ],
            "cancel",
            "cancel",
        );
        let this = self.clone();
        let tab = tab.clone();
        dialogs::choose(&dialog, &self.window, move |response| {
            tab.flags.external_dialog_open.set(false);
            if response == "overwrite" {
                let current = tab.doc.borrow().disk_change();
                if matches!(current, DiskChange::Modified(time) if time == observed)
                    || matches!(current, DiskChange::Unchanged)
                {
                    this.save_now_for(&tab, then);
                } else {
                    glib::idle_add_local_once(move || this.save_then_for(&tab, then));
                }
            } else {
                this.cancel_pending_close(then.as_ref());
            }
        });
    }

    pub(super) fn save_as_then_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        then: Option<PendingAction>,
    ) {
        if tab.diff_active() {
            return;
        }

        let scratchpad = tab.scratchpad.get();
        let initial_name = tab
            .doc
            .borrow()
            .path()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .or_else(|| scratchpad.map(|pad| format!("{}.txt", pad.name())))
            .or_else(|| tab.untitled_name.borrow().clone())
            .unwrap_or_else(|| "untitled.md".to_string());

        let dialog = gtk::FileDialog::builder()
            .title(if scratchpad.is_some() {
                SAVE_COPY_LABEL
            } else {
                "Save As"
            })
            .modal(true)
            .initial_name(&initial_name)
            .build();

        let this = self.clone();
        let tab = tab.clone();
        dialog.save(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |result| {
                let file = match result {
                    Ok(file) => file,
                    Err(_) => {
                        this.cancel_pending_close(then.as_ref());
                        tab.editor_view.grab_focus();
                        return;
                    }
                };
                let Some(path) = file.path() else {
                    this.cancel_pending_close(then.as_ref());
                    tab.editor_view.grab_focus();
                    return;
                };
                this.save_as_path_for(&tab, &path, then);
            },
        );
    }

    pub(super) fn save_as_path_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        path: &Path,
        then: Option<PendingAction>,
    ) {
        if tab.diff_active() {
            return;
        }

        let canonical = match fsutil::canonical_target(path) {
            Ok(canonical) => canonical,
            Err(err) => {
                self.cancel_pending_close(then.as_ref());
                self.show_error("Could not save", &err.to_string());
                return;
            }
        };
        if self.is_scratchpad_storage(&canonical) {
            self.cancel_pending_close(then.as_ref());
            self.show_error(
                "Could not save",
                "Choose a location outside Based’s scratchpad storage.",
            );
            return;
        }
        if let Some(owner) = self.tab_for_canonical_path(&canonical)
            && !Rc::ptr_eq(&owner, tab)
        {
            self.cancel_pending_close(then.as_ref());
            self.show_error(
                "Could not save",
                "That file is already open in another tab.",
            );
            return;
        }

        if tab.scratchpad.get().is_some() {
            match Document::new().save_as(&canonical, tab.current_text()) {
                Ok(()) => {
                    self.refresh_explorer_if_affected(None, Some(&canonical));
                    self.refresh_explorer_diffs();
                    self.toast(ToastKind::Success, "Saved a copy");
                }
                Err(err) => self.show_error("Could not save a copy", &err.to_string()),
            }
            return;
        }

        let previous = tab.path_for_snapshot();
        if previous.as_deref() == Some(canonical.as_path()) {
            self.save_then_for(tab, then);
            return;
        }
        match self.persist_for(tab, Some(path)) {
            Ok(()) => {
                *tab.untitled_name.borrow_mut() = None;
                self.refresh_explorer_if_affected(
                    previous.as_deref(),
                    tab.path_for_snapshot().as_deref(),
                );
                self.toast(ToastKind::Success, "Saved");
                self.finish_save_as_for(tab, previous, then);
            }
            Err(err) => {
                self.cancel_pending_close(then.as_ref());
                self.show_error("Could not save", &err);
            }
        }
    }

    fn finish_save_as_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        previous: Option<PathBuf>,
        then: Option<PendingAction>,
    ) {
        let current = tab.path_for_snapshot();
        let offer = match (previous, current) {
            (Some(previous), Some(current))
                if previous != current
                    && self.store.has_for_canonical(&previous)
                    && !self.store.has_for_canonical(&current) =>
            {
                Some(previous)
            }
            _ => None,
        };

        let Some(previous) = offer else {
            if let Some(action) = then {
                self.run_pending_for(tab, action);
            }
            return;
        };

        let name = previous
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        let this = self.clone();
        let tab = tab.clone();
        dialogs::ask(
            &self.window,
            "Copy the baseline too?",
            &format!(
                "{name} has a baseline. Copy it to the new file so Review Changes compares \
                 against the same save point? The original keeps its baseline."
            ),
            &[
                Response::new("no", "No Baseline"),
                Response::suggested("copy", "Copy Baseline"),
            ],
            "copy",
            "no",
            move |response| {
                if response == "copy" {
                    this.copy_baseline_from_for(&tab, &previous);
                }
                if let Some(action) = then {
                    this.run_pending_for(&tab, action);
                }
            },
        );
    }

    pub(super) fn copy_baseline_from_for(&self, tab: &DocumentTab, previous: &Path) {
        let Some(target) = tab.path_for_snapshot() else {
            return;
        };
        let source = self.store.snapshot_path_for_canonical(previous);
        match self.store.link(&source, &target, LinkMode::Copy) {
            Ok(()) => self.toast(ToastKind::Success, "Baseline copied to the new file"),
            Err(err) => self.show_error("Could not copy baseline", &err.to_string()),
        }
        tab.invalidate_baseline_cache();
        if self.is_active_tab(tab) {
            self.update_diff_button();
        }
        self.refresh_explorer_diffs();
    }

    /// Carry out an action that was waiting for `tab` to be saved (or discarded).
    fn run_pending_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, action: PendingAction) {
        match action {
            PendingAction::CreateBaseline => self.write_baseline_for(tab),
            PendingAction::ConfirmBaseline => self.confirm_diff_for(tab),
            PendingAction::CloseTab(id) => {
                if tab.has_accepted_diff() {
                    self.confirm_discard_review_for(tab, AfterDiscardReview::CloseTab(id));
                } else {
                    self.finish_close_tab(id, true);
                }
            }
            PendingAction::CloseWindow => {
                if tab.has_accepted_diff() {
                    self.confirm_discard_review_for(tab, AfterDiscardReview::CloseWindow);
                } else {
                    self.close_tab_immediately(tab);
                    self.continue_window_close();
                }
            }
        }
    }

    fn cancel_pending_close(&self, action: Option<&PendingAction>) {
        match action {
            Some(PendingAction::CloseTab(id)) => self.cancel_close_tab(*id),
            Some(PendingAction::CloseWindow) => self.cancel_close_window(),
            _ => {}
        }
    }

    fn confirm_scratchpad_close_failure(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        action: PendingAction,
        error: &str,
    ) {
        let this = self.clone();
        let tab = tab.clone();
        dialogs::ask(
            &self.window,
            "Could not save scratchpad",
            &format!(
                "{error}\n\nCancel to keep the scratchpad open, or discard its unsaved edits."
            ),
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("discard", "Discard Unsaved Changes"),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response == "discard" {
                    this.run_pending_for(&tab, action);
                } else {
                    this.cancel_pending_close(Some(&action));
                }
            },
        );
    }

    /// Run `action` once `tab` is saved. A clean tab runs it at once; a dirty
    /// tab shows the appropriate save prompt.
    pub(super) fn require_saved_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, action: PendingAction) {
        if !tab.flags.dirty.get() {
            self.run_pending_for(tab, action);
            return;
        }
        if tab.scratchpad.get().is_some() {
            self.save_then_for(tab, Some(action));
            return;
        }

        let this = self.clone();
        let target_tab = tab.clone();
        let save_label = save_action_label(tab.doc.borrow().path().is_some());
        match action.baseline_label() {
            Some(label) => dialogs::ask(
                &self.window,
                "Save the document first?",
                &format!(
                    "{label} updates the saved baseline, so the live document must be saved \
                     first. If you cancel, nothing changes and the baseline stays as it is."
                ),
                &[
                    Response::new("cancel", "Cancel"),
                    Response::suggested("save", save_label),
                ],
                "save",
                "cancel",
                move |response| {
                    if response == "save" {
                        this.save_then_for(&target_tab, Some(action));
                    }
                },
            ),
            None => dialogs::ask(
                &self.window,
                "Save changes?",
                "The document has unsaved changes.",
                &[
                    Response::new("cancel", "Cancel"),
                    Response::destructive("discard", "Discard Changes"),
                    Response::suggested("save", save_label),
                ],
                "save",
                "cancel",
                move |response| match response {
                    "save" => this.save_then_for(&target_tab, Some(action)),
                    "discard" if action.can_discard() => this.run_pending_for(&target_tab, action),
                    _ => this.cancel_pending_close(Some(&action)),
                },
            ),
        }
    }

    /// Request closing the active tab via `adw::TabView`.
    pub(super) fn request_close_active_tab(&self) {
        if let Some(page) = self.tab_view.selected_page() {
            self.tab_view.close_page(&page);
        }
    }

    /// Start or continue sequential window close across all tabs.
    pub(super) fn request_close_window(self: &Rc<Self>) {
        if self.request_close_window_inner() {
            self.window.close();
        }
    }

    /// Returns true if the window can close immediately with no prompts.
    fn request_close_window_inner(self: &Rc<Self>) -> bool {
        if self.closing_window.replace(true) {
            return false;
        }
        self.capture_quitting_session();
        self.continue_window_close_inner()
    }

    pub(super) fn continue_window_close(self: &Rc<Self>) {
        if !self.closing_window.get() {
            return;
        }
        if self.continue_window_close_inner() {
            self.window.close();
        }
    }

    fn continue_window_close_inner(self: &Rc<Self>) -> bool {
        for tab in self.ordered_tabs() {
            if tab.flags.dirty.get() {
                if tab.scratchpad.get().is_some() {
                    if let Err(err) = self.save_scratchpad(&tab) {
                        self.tab_view.set_selected_page(tab.page());
                        self.confirm_scratchpad_close_failure(
                            &tab,
                            PendingAction::CloseWindow,
                            &err,
                        );
                        return false;
                    }
                    continue;
                }
                self.tab_view.set_selected_page(tab.page());
                self.require_saved_for(&tab, PendingAction::CloseWindow);
                return false;
            }
            if tab.has_accepted_diff() {
                self.tab_view.set_selected_page(tab.page());
                self.confirm_discard_review_for(&tab, AfterDiscardReview::CloseWindow);
                return false;
            }
        }
        self.save_quitting_session();
        self.allow_close.set(true);
        true
    }

    pub(super) fn cancel_close_window(&self) {
        self.quitting_session.borrow_mut().take();
        self.closing_window.set(false);
    }

    pub(super) fn finish_close_tab(&self, id: u64, confirm: bool) {
        if let Some(tab) = self.tab_by_id(id) {
            if confirm && self.is_sole_tab() {
                self.reset_tab_to_untitled_in_place(&tab);
                self.tab_view.close_page_finish(tab.page(), false);
            } else {
                self.tab_view.close_page_finish(tab.page(), confirm);
            }
        }
    }

    pub(super) fn cancel_close_tab(&self, id: u64) {
        self.finish_close_tab(id, false);
    }

    pub(super) fn close_tab_immediately(&self, tab: &DocumentTab) {
        let prev = self.closing_tab_force.replace(true);
        self.tab_view.close_page(tab.page());
        self.closing_tab_force.set(prev);
    }

    pub(super) fn close_tab_by_id_immediately(&self, id: u64) {
        if let Some(tab) = self.tab_by_id(id) {
            self.close_tab_immediately(&tab);
        }
    }

    /// Ask for a new name or path for `tab`. Does nothing in Diff Mode.
    pub(super) fn show_rename_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if tab.diff_active() || tab.scratchpad.get().is_some() {
            return;
        }
        let Some(path) = tab.path_for_snapshot() else {
            self.save_as_then_for(tab, None);
            return;
        };
        let current = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();

        let entry = gtk::Entry::new();
        entry.set_text(&current);
        entry.set_activates_default(true);
        entry.set_hexpand(true);

        let browse = gtk::Button::with_label("...");
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            let entry = entry.clone();
            browse.connect_clicked(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    this.browse_rename_target_for(&tab, &entry);
                }
            });
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&entry);
        row.append(&browse);

        let dialog = dialogs::build(
            "Rename or Move File",
            "Enter a new name and/or path.",
            &[
                Response::new("cancel", "Cancel"),
                Response::suggested("rename", "Rename"),
            ],
            "rename",
            "cancel",
        );
        dialog.set_extra_child(Some(&row));
        dialog.set_focus(Some(&entry));

        let this = self.clone();
        let tab = tab.clone();
        dialogs::choose(&dialog, &self.window, move |response| {
            if response == "rename" {
                this.rename_file_for(&tab, &entry.text());
            }
        });
    }

    fn browse_rename_target_for(&self, tab: &DocumentTab, entry: &gtk::Entry) {
        let Some(current) = tab.path_for_snapshot() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title("Choose New Location")
            .accept_label("Select")
            .modal(true)
            .build();
        if let Some(folder) = current.parent() {
            dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        if let Some(name) = current.file_name().and_then(|name| name.to_str()) {
            dialog.set_initial_name(Some(name));
        }

        let entry = entry.clone();
        dialog.save(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |result| {
                if let Ok(file) = result
                    && let Some(path) = file.path()
                {
                    entry.set_text(&path.display().to_string());
                    entry.set_position(-1);
                    entry.grab_focus();
                }
            },
        );
    }

    pub(super) fn rename_file_for(&self, tab: &DocumentTab, input: &str) {
        let old_path = tab.path_for_snapshot();
        let old_folder = old_path
            .as_deref()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        if let Some(old) = old_path.as_deref()
            && let Ok(planned) = rename::plan(old, input)
        {
            if self.is_scratchpad_storage(&planned) {
                self.show_error(
                    "Could not rename or move file",
                    "Choose a location outside Based’s scratchpad storage.",
                );
                return;
            }
            if let Some(owner) = self.tab_for_canonical_path(&planned)
                && !std::ptr::eq(tab, owner.as_ref())
            {
                self.show_error(
                    "Could not rename or move file",
                    "That file is already open in another tab.",
                );
                return;
            }
        }
        let result = {
            let mut doc = tab.doc.borrow_mut();
            rename::rename_document(&mut doc, &self.store, input)
        };
        match result {
            Ok(baseline) => {
                self.update_title_for(tab);
                if self.is_active_tab(tab) {
                    self.update_diff_button();
                }
                let new_path = tab.path_for_snapshot().unwrap_or_default();
                if !new_path.as_os_str().is_empty() {
                    self.recent.record(&new_path);
                }
                self.refresh_explorer_if_affected(
                    old_path.as_deref(),
                    (!new_path.as_os_str().is_empty()).then_some(new_path.as_path()),
                );
                let name = new_path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let moved = new_path.parent().map(Path::to_path_buf) != old_folder;
                let what = if moved {
                    format!("Moved to {}", new_path.display())
                } else {
                    format!("Renamed to {name}")
                };
                match baseline {
                    BaselineMove::None | BaselineMove::Moved => {
                        self.toast(ToastKind::Success, &what)
                    }
                    BaselineMove::Failed(err) => self.show_error(
                        "Baseline not moved",
                        &format!(
                            "The file is now at {}, but its baseline could not be moved: \
                             {err}\n\nThe old baseline is still in the snapshot store. \
                             Manage App… → Baseline Snapshots can link it to this \
                             document.",
                            new_path.display()
                        ),
                    ),
                }
            }
            Err(RenameError::Unchanged) => {}
            Err(
                err @ (RenameError::Empty
                | RenameError::InvalidName
                | RenameError::MissingFolder(_)),
            ) => {
                self.toast(ToastKind::Error, &err.to_string());
            }
            Err(err) => self.show_error("Could not rename or move file", &err.to_string()),
        }
    }

    pub(super) fn check_external_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, after: ExternalCheck) {
        if tab.flags.external_dialog_open.get() {
            return;
        }

        let change = tab.doc.borrow().disk_change();
        let disk_mtime = match change {
            DiskChange::Modified(time) => time,
            DiskChange::Unchanged => {
                self.run_after_check_for(tab, after);
                return;
            }
            DiskChange::Unavailable(_) => {
                self.toast(ToastKind::Warning, "The current file is unavailable");
                self.run_after_check_for(tab, after);
                return;
            }
        };
        if Some(disk_mtime) == tab.flags.declined_reload_mtime.get() {
            self.run_after_check_for(tab, after);
            return;
        }

        let dirty = tab.flags.dirty.get();
        let mut body = if dirty {
            "The file changed on disk since it was opened, and this tab has unsaved edits. \
             Reloading discards those edits. Keeping them does not touch the disk until you save."
        } else {
            "The file changed on disk since it was opened. Reload it now, or keep the version in memory."
        }.to_string();
        if tab.diff_active() {
            body.push_str(" Reloading leaves Diff Mode and discards any unconfirmed review changes. The saved baseline will not be changed.");
        }

        tab.flags.external_dialog_open.set(true);
        let dialog = dialogs::build(
            "File changed on disk",
            &body,
            &[
                Response::new("keep", "Keep Current Text"),
                Response::destructive("reload", "Reload from Disk"),
            ],
            if dirty { "keep" } else { "reload" },
            "close",
        );
        dialog.set_can_close(false);
        let weak_dialog = dialog.downgrade();
        let this = self.clone();
        let tab = tab.clone();
        dialogs::choose(&dialog, &self.window, move |response| {
            if matches!(response, "keep" | "reload")
                && let Some(dialog) = weak_dialog.upgrade()
            {
                dialog.force_close();
            }
            match response {
                "reload" => this.reload_from_disk_for(&tab, after),
                "keep" => {
                    tab.flags.external_dialog_open.set(false);
                    this.run_after_check_for(&tab, after);
                }
                _ => tab.flags.external_dialog_open.set(false),
            }
        });
    }

    fn run_after_check_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, after: ExternalCheck) {
        match after {
            ExternalCheck::Focus => {}
            ExternalCheck::EnterDiff => self.start_diff_session_for(tab),
        }
    }

    fn reload_from_disk_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, after: ExternalCheck) {
        let disk = tab.doc.borrow().read_disk();
        match disk {
            Err(err) => {
                tab.flags.external_dialog_open.set(false);
                self.show_error("Could not reload file", &err.to_string());
            }
            Ok(text) if !tabs::contains_tab(&text) => {
                self.finish_reload_for(tab, OpenMode::Normal, after);
            }
            Ok(_) => {
                let this = self.clone();
                let target_tab = tab.clone();
                let declined_mtime = tab.doc.borrow().disk_mtime();
                self.prompt_convert_tabs(move |mode| match mode {
                    Some(mode) => this.finish_reload_for(&target_tab, mode, after),
                    None => {
                        target_tab.flags.declined_reload_mtime.set(declined_mtime);
                        target_tab.flags.external_dialog_open.set(false);
                    }
                });
            }
        }
    }

    fn finish_reload_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        mode: OpenMode,
        after: ExternalCheck,
    ) {
        tab.flags.external_dialog_open.set(false);
        let reloaded = tab.doc.borrow_mut().reload();
        if let Err(err) = reloaded {
            self.show_error("Could not reload file", &err.to_string());
            return;
        }
        if tab.diff_active() {
            *tab.diff_state.borrow_mut() = None;
            tab.stack.set_visible_child_name("editor");
        }
        self.show_document_text_for(tab, mode);
        tab.reset_cursor_to_top();
        if tab.doc.borrow().text().len() as u64 > LARGE_FILE_WARNING_BYTES {
            self.toast(
                ToastKind::Warning,
                "Large file: diffing runs in-process and may be slow",
            );
        }
        self.update_title_for(tab);
        if self.is_active_tab(tab) {
            self.update_diff_button();
        }
        self.run_after_check_for(tab, after);
        if self.is_active_tab(tab) && !tab.diff_active() {
            tab.editor_view.grab_focus();
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum LocationKind {
    Folder,
    Device,
    Other,
    Regular,
}

fn location_kind(metadata: &std::fs::Metadata) -> LocationKind {
    if metadata.is_dir() {
        LocationKind::Folder
    } else if is_device(metadata) {
        LocationKind::Device
    } else if metadata.is_file() {
        LocationKind::Regular
    } else {
        LocationKind::Other
    }
}

#[cfg(unix)]
fn is_device(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    let kind = metadata.file_type();
    kind.is_block_device() || kind.is_char_device()
}

#[cfg(not(unix))]
fn is_device(_: &std::fs::Metadata) -> bool {
    false
}

/// Resolve a path typed into the Open menu. Surrounding quotes and whitespace
/// are ignored; `~` and `~/...` expand to the home folder, and relative paths
/// resolve from the current document's folder, falling back to the open Folder
/// Sidebar root, then home.
fn resolve_open_location(
    text: &str,
    current: Option<&Path>,
    sidebar_root: Option<&Path>,
) -> Option<PathBuf> {
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            text.strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })
        .unwrap_or(text);
    if text.is_empty() {
        return None;
    }

    let home = glib::home_dir();
    let path = if text == "~" {
        home.clone()
    } else if let Some(rest) = text.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(text)
    };
    if path.is_absolute() {
        Some(path)
    } else {
        let base = current
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| sidebar_root.map(Path::to_path_buf))
            .unwrap_or(home);
        Some(base.join(path))
    }
}

#[cfg(test)]
mod tests {
    use super::{LocationKind, location_kind, resolve_open_location};
    use gtk::glib;
    use std::path::{Path, PathBuf};

    #[test]
    fn open_location_paths_resolve_from_the_document_folder() {
        let current = Path::new("/home/you/notes/todo.md");
        let sidebar = Path::new("/home/you/project");
        assert_eq!(
            resolve_open_location(" other.md ", Some(current), Some(sidebar)),
            Some(PathBuf::from("/home/you/notes/other.md"))
        );
        assert_eq!(
            resolve_open_location("src/main.rs", None, Some(sidebar)),
            Some(PathBuf::from("/home/you/project/src/main.rs"))
        );
        assert_eq!(
            resolve_open_location("\"/tmp/x.md\"", Some(current), None),
            Some(PathBuf::from("/tmp/x.md"))
        );
        assert_eq!(
            resolve_open_location("'/tmp/y.md'", Some(current), None),
            Some(PathBuf::from("/tmp/y.md"))
        );
        let home = glib::home_dir();
        assert_eq!(
            resolve_open_location("~/notes/z.md", Some(current), None),
            Some(home.join("notes/z.md"))
        );
        assert_eq!(
            resolve_open_location("~", Some(current), None),
            Some(home.clone())
        );
        assert_eq!(
            resolve_open_location("a.md", None, None),
            Some(home.join("a.md"))
        );
    }

    #[test]
    fn blank_open_locations_are_ignored() {
        for text in ["", "   ", "\"\"", "''"] {
            assert_eq!(resolve_open_location(text, None, None), None, "{text:?}");
        }
    }

    #[test]
    fn typed_paths_are_classified_before_opening() {
        let dir = std::env::temp_dir().join(format!("based-open-kind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file.txt");
        std::fs::write(&file, "text\n").unwrap();
        assert_eq!(
            location_kind(&std::fs::metadata(&file).unwrap()),
            LocationKind::Regular
        );
        assert_eq!(
            location_kind(&std::fs::metadata(&dir).unwrap()),
            LocationKind::Folder
        );
        #[cfg(unix)]
        {
            if let Ok(device) = std::fs::metadata("/dev/null") {
                assert_eq!(location_kind(&device), LocationKind::Device);
            }
            let socket = dir.join("socket");
            let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            assert_eq!(
                location_kind(&std::fs::metadata(&socket).unwrap()),
                LocationKind::Other
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
