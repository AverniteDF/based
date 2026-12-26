//! File handling of the main window: new tab, open in tab (with duplicate-tab
//! focusing and same-tab reload), save with an external-change overwrite guard,
//! save as (with baseline carry-over), rename or move,
//! external-change handling, save-then-continue flow and sequential tab/window
//! close confirmation.

use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;

use crate::core::LARGE_FILE_WARNING_BYTES;
use crate::core::baseline_store::LinkMode;
use crate::core::document::{DiskChange, Document};
use crate::core::fsutil;
use crate::core::pending::{
    CloseStep, CloseTarget, ExternalCheck, PendingAction, SaveRoute, TabCloseObs,
    WindowCloseCommand, next_window_close_command, save_route,
};
use crate::core::workspace::OpenPathDecision;
use crate::ui::dialogs::{self, Response};
use crate::ui::toast::ToastKind;

use super::diff_actions::AfterDiscardReview;
use super::scratchpad_actions::SAVE_COPY_LABEL;
use super::tab::DocumentTab;
use super::{AppWindow, add_action, add_string_action, connect_button};

/// Label for the save action in the unsaved-changes prompt. An untitled
/// document can only be saved through the file chooser, which is Save As.
pub(super) fn save_action_label(has_path: bool) -> &'static str {
    if has_path { "Save" } else { "Save As" }
}

impl AppWindow {
    /// Save As, Rename or Move, and Reload are unavailable while the active tab
    /// is in Diff Mode. Reload also requires a non-scratchpad file-backed tab.
    /// New File and Open File remain enabled because they open tabs.
    pub(super) fn update_file_actions(&self) {
        let state = self
            .try_active_tab()
            .map_or_else(crate::core::workspace::TabModeState::default, |tab| {
                tab.mode_state()
            });
        let caps = crate::core::workspace::TabCapabilities::from_state(state);
        self.set_action_enabled("save", caps.can_save);
        self.set_action_enabled("save-as", caps.can_save_as);
        self.set_action_enabled("rename", caps.can_rename);
        self.set_action_enabled("reload", caps.can_reload);
        self.update_open_tooltip();
    }

    /// The Open button keeps its shortcut tooltip while its menu is not showing.
    pub(super) fn update_open_tooltip(&self) {
        let tooltip = (!self.open_popover.is_visible()).then_some("Open File (Alt+O)");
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
            if tab.is_process_tab() {
                return;
            }
            this.save_then_for(&tab, None);
        });
        add_action(window, this, "save-as", |this| {
            let tab = this.active_tab();
            this.save_as_then_for(&tab, None);
        });
        add_action(window, this, "rename", |this| {
            this.rename_for_focus();
        });
        add_action(window, this, "reload", |this| {
            let tab = this.active_tab();
            if tab.doc.borrow().path().is_some() && tab.scratchpad.get().is_none() {
                this.request_reload_for(&tab);
            }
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
                if this.close_state.get().is_close_allowed() {
                    return glib::Propagation::Proceed;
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
                if !this.close_state.get().is_closing_window()
                    && let Some(tab) = this.try_active_tab()
                    && !tab.flags.external_dialog_open.get()
                {
                    this.check_external_for(&tab, ExternalCheck::Focus);
                }
            });
        }
    }

    /// Put the saved text into the editor verbatim.
    fn show_document_text_for(&self, tab: &DocumentTab) {
        self.clear_edit_for(tab);
        // Setting the buffer emits signals that can borrow the document.
        let text = tab.doc.borrow().text().to_owned();
        tab.set_editor_text(&text);
        tab.flags.dirty.set(false);
    }

    fn load_document_into(&self, tab: &DocumentTab, document: Document) {
        tab.clear_process_state();
        *tab.doc.borrow_mut() = document;
        self.sync_tab_path(tab);
        *tab.untitled_name.borrow_mut() = None;
        self.show_document_text_for(tab);
        self.set_read_only_for(tab, false);
        tab.reset_cursor_to_top();
        tab.stack.set_visible_child_name("editor");
        *tab.diff_state.borrow_mut() = None;
        if let Some(md) = tab.markdown_page() {
            md.reset();
        }
        tab.search_bar.set_search_mode(false);
        self.reconcile_tab_chrome(tab);
        if self.is_active_tab(tab) {
            tab.editor_view.grab_focus();
        }
    }

    /// Materialize a dormant restored file shell into a live [`DocumentTab`],
    /// validating and reading the file before constructing editor widgets so
    /// a failure never leaves an empty untitled buffer.
    pub(super) fn materialize_file_shell(
        self: &Rc<Self>,
        shell: Rc<super::tab::TabShell>,
        canonical: &Path,
        view: crate::core::session_layout::TabViewState,
    ) -> Result<Rc<DocumentTab>, (String, String)> {
        let document = Document::open(canonical)
            .map_err(|err| ("Could not open file".to_string(), err.open_message()))?;
        if document
            .path()
            .is_some_and(|path| self.is_scratchpad_storage(path))
        {
            return Err((
                "Could not open file".to_string(),
                "Open scratchpads from the Open File menu.".to_string(),
            ));
        }
        let new_canonical = document.path().map(Path::to_path_buf);
        if new_canonical.as_deref() != Some(canonical)
            && self
                .workspace
                .borrow_mut()
                .set_path(shell.id, new_canonical)
                .is_err()
        {
            return Err((
                "Could not open file".to_string(),
                "That file is already open in another tab.".to_string(),
            ));
        }
        self.shells.borrow_mut().remove(&shell.page);
        let tab = self.create_live_tab_for_shell(&shell);
        self.load_document_into(&tab, document);
        self.refresh_pinned_scripts_for(&tab);
        self.set_word_wrap_for(&tab, view.word_wrap);
        self.set_read_only_for(&tab, view.read_only);
        if view.markdown_preview {
            self.enter_markdown_preview_for(&tab);
        }
        // Attach `tab.stack` after loading text and selecting any restored
        // Markdown Preview so GTK maps the final child directly without
        // crossfading from an empty editor surface.
        shell.host.append(&tab.stack);
        if self.is_active_tab(&tab) {
            if let Some(page) = tab.markdown_page().filter(|_| tab.markdown_active()) {
                page.view.grab_focus();
            } else {
                tab.editor_view.grab_focus();
            }
        }
        Ok(tab)
    }

    /// Open `path` in a tab: focus its existing tab if already open (reloading
    /// if `reload_if_active` and it is already the active tab), otherwise reuse
    /// an untouched empty untitled active tab or spawn a new tab.
    pub(super) fn open_path_in_tab(self: &Rc<Self>, path: &Path, reload_if_active: bool) {
        self.open_path_in_tab_then(path, reload_if_active, |_, _| {});
    }

    /// Open Enchant-2's personal dictionary for `language` in a normal tab,
    /// creating the parent directory and an empty file if it does not exist yet.
    pub(super) fn edit_personal_dictionary(self: &Rc<Self>, language: &str) {
        let Some(path) = crate::core::spelling::personal_dictionary_path(language) else {
            self.toast(
                ToastKind::Warning,
                "Could not locate the personal dictionary file",
            );
            return;
        };
        if !path.exists() {
            let create_result = (|| -> std::io::Result<()> {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                {
                    Ok(_) => Ok(()),
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(err) => Err(err),
                }
            })();
            if let Err(err) = create_result {
                self.show_error(
                    "Could not open personal dictionary",
                    &format!("Could not create {}: {err}", path.display()),
                );
                return;
            }
        }
        self.open_path_in_tab(&path, false);
    }

    /// Reload the shared Enchant checker when saving the active language's
    /// personal dictionary so removals take effect without restarting Based.
    fn maybe_reload_speller_for_path(&self, tab: &DocumentTab, saved: &Path) {
        let matches = {
            let speller = tab.speller.borrow();
            speller
                .language()
                .and_then(crate::core::spelling::personal_dictionary_path)
                .is_some_and(|dict_path| {
                    dict_path == saved
                        || dict_path
                            .canonicalize()
                            .ok()
                            .is_some_and(|canonical| canonical == saved)
                })
        };
        if matches {
            tab.speller.borrow_mut().reload();
        }
    }

    /// Open `path` in a tab and invoke `on_loaded` once the buffer is ready.
    pub(super) fn open_path_in_tab_then(
        self: &Rc<Self>,
        path: &Path,
        reload_if_active: bool,
        on_loaded: impl FnOnce(&Rc<Self>, &Rc<DocumentTab>) + 'static,
    ) {
        if let Ok(canonical) = path.canonicalize() {
            let decision = self.workspace.borrow().open_path_decision(&canonical);
            match decision {
                OpenPathDecision::ReloadActive(id) if reload_if_active => {
                    if let Some(existing) = self.tab_by_id(id) {
                        self.record_recent_path(&canonical);
                        self.request_reload_for(&existing);
                        return;
                    }
                }
                OpenPathDecision::ReloadActive(id) | OpenPathDecision::FocusExisting(id) => {
                    if let Some(existing) = self.tab_by_id(id) {
                        self.record_recent_path(&canonical);
                        self.tab_view.set_selected_page(existing.page());
                        if existing.doc.borrow().path().is_some() {
                            on_loaded(self, &existing);
                        }
                        return;
                    }
                    if let Some(shell) = self.shell_by_id(id) {
                        self.record_recent_path(&canonical);
                        self.tab_view.set_selected_page(&shell.page);
                        self.materialize_selected();
                        if let Some(live) = self.tab_by_id(id)
                            && live.doc.borrow().path().is_some()
                        {
                            on_loaded(self, &live);
                        }
                        return;
                    }
                }
                OpenPathDecision::OpenNew => {}
            }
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

        let (tab, is_new) = match self.try_active_tab() {
            Some(tab) if tab.is_empty_untitled() => (tab, false),
            _ => {
                let tab = match document.path() {
                    Some(canonical) => self
                        .create_tab_with_key(|id| super::tab::TabSortKey::for_path(canonical, id)),
                    None => self.create_tab(),
                };
                (tab, true)
            }
        };
        let large = document.text().len() as u64 > LARGE_FILE_WARNING_BYTES;
        if let Some(canonical) = document.path() {
            self.record_recent_path(canonical);
        }
        self.load_document_into(&tab, document);
        if is_new {
            self.tab_view.set_selected_page(tab.page());
        }
        if large {
            self.toast(
                ToastKind::Warning,
                "Large file: diffing runs in-process and may be slow",
            );
        }
        on_loaded(self, &tab);
    }

    pub(super) fn request_open_dialog(self: &Rc<Self>) {
        self.show_open_dialog_with(None, None);
    }

    /// Open a path typed into the Open menu's path field. Relative paths
    /// resolve from the active tab's folder, falling back to the open Folder
    /// Sidebar root, then home.
    pub(super) fn request_open_location(self: &Rc<Self>, text: &str) {
        let current = self.try_active_tab().and_then(|t| t.canonical_path());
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
                "Reload from disk?",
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

        let disk = tab.doc.borrow().read_disk_with_meta();
        match disk {
            Ok((text, observed, version)) if text == tab.current_text() => {
                tab.doc.borrow_mut().adopt_disk_version(observed, version);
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
        let initial_folder = folder
            .map(Path::to_path_buf)
            .or_else(|| file.and_then(|f| f.parent().map(Path::to_path_buf)))
            .or_else(|| {
                self.try_active_tab()
                    .and_then(|t| t.canonical_path())
                    .and_then(|p| p.parent().map(Path::to_path_buf))
            })
            .or_else(|| self.explorer.root_folder());
        let request = crate::ui::file_chooser_dialog::ChooserRequest::open_file("Open File")
            .initial_folder(initial_folder)
            .initial_file(file.map(Path::to_path_buf))
            .context_folders(self.chooser_context_folders())
            .show_recent_folders(self.behavior.borrow().clone().remember_recent);
        let this = self.clone();
        crate::ui::file_chooser_dialog::choose_file(&self.window, request, move |result| {
            Self::finish_open_dialog(&this, result)
        });
    }

    pub(super) fn finish_open_dialog(this: &Rc<Self>, result: Option<PathBuf>) {
        if let Some(path) = result {
            this.open_path_in_tab(&path, true);
        } else {
            this.restore_content_focus();
        }
    }

    pub(super) fn persist_for(
        &self,
        tab: &DocumentTab,
        destination: Option<&fsutil::SaveTarget>,
    ) -> Result<(), String> {
        self.persist_with_expected_for(tab, destination, None)
    }

    fn persist_with_expected_for(
        &self,
        tab: &DocumentTab,
        destination: Option<&fsutil::SaveTarget>,
        expected_override: Option<fsutil::FileVersion>,
    ) -> Result<(), String> {
        let text = tab.current_text();
        let mut doc = tab.doc.borrow_mut();
        let result = match (destination, expected_override) {
            (Some(destination), _) => doc.save_to(destination, text),
            (None, Some(expected)) => doc.save_live_expected(text, Some(expected)),
            (None, None) => doc.save_live(text),
        };
        match result {
            Ok(()) => {
                drop(doc);
                self.sync_tab_path(tab);
                tab.break_editor_group();
                if destination.is_some()
                    && let Some(saved) = tab.canonical_path()
                {
                    self.record_recent_path(&saved);
                }
                if let Some(saved) = tab.canonical_path() {
                    self.maybe_reload_speller_for_path(tab, &saved);
                }
                tab.flags.dirty.set(false);
                self.clear_edit_for(tab);
                self.reconcile_tab_chrome(tab);
                self.refresh_explorer_diffs();
                Ok(())
            }
            Err(err) => Err(err.to_string()),
        }
    }

    /// RAII guard for an optional [`PendingAction`] threaded across save and
    /// Save As callbacks. Dropping it unconsumed automatically cancels any
    /// pending close transaction.
    pub(super) fn save_then_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        then: Option<PendingAction>,
    ) {
        self.save_flow_for(tab, PendingFlow::new(self, then));
    }

    fn save_flow_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, mut flow: PendingFlow) {
        let route = save_route(
            tab.scratchpad.get().is_some(),
            tab.doc.borrow().path().is_some(),
        );
        match route {
            SaveRoute::Scratchpad => {
                match (self.save_scratchpad(tab), flow.take()) {
                    (Ok(()), Some(action)) => self.run_pending_for(tab, action),
                    (Ok(()), None) => {}
                    (Err(err), Some(PendingAction::Close(target))) => {
                        self.confirm_scratchpad_close_failure(tab, target, &err);
                    }
                    (Err(err), _) => self.show_error("Could not save scratchpad", &err),
                }
                return;
            }
            SaveRoute::SaveAs => {
                self.save_as_flow_for(tab, flow);
                return;
            }
            SaveRoute::WriteCurrent => {}
        }

        let change = tab.doc.borrow_mut().disk_change();
        match change {
            DiskChange::Unchanged => self.save_now_for(tab, None, flow),
            DiskChange::Modified(version) => self.confirm_overwrite_save_for(tab, version, flow),
            DiskChange::Unavailable(err) => {
                self.show_error(
                    "Could not save",
                    &format!("The current file is unavailable: {err}\n\nUse Save As to save to a different path."),
                );
            }
        }
    }

    fn save_now_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        expected_override: Option<fsutil::FileVersion>,
        flow: PendingFlow,
    ) {
        match self.persist_with_expected_for(tab, None, expected_override) {
            Ok(()) => {
                if tab.diff_active() {
                    self.update_diff_timestamps_for(tab);
                }
                flow.complete(self, tab);
            }
            Err(err) => {
                self.show_error("Could not save", &err);
            }
        }
    }

    fn confirm_overwrite_save_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        observed: fsutil::FileVersion,
        flow: PendingFlow,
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
                let current = tab.doc.borrow_mut().disk_change();
                match current {
                    DiskChange::Modified(version) if version == observed => {
                        this.save_now_for(&tab, Some(version), flow);
                    }
                    DiskChange::Unchanged => {
                        this.save_now_for(&tab, None, flow);
                    }
                    _ => {
                        glib::idle_add_local_once(move || this.save_flow_for(&tab, flow));
                    }
                }
            }
        });
    }

    pub(super) fn save_as_then_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        then: Option<PendingAction>,
    ) {
        self.save_as_flow_for(tab, PendingFlow::new(self, then));
    }

    fn save_as_flow_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, flow: PendingFlow) {
        if tab.diff_active() || tab.is_process_running() {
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
            .or_else(|| tab.process_save_filename())
            .or_else(|| tab.untitled_name.borrow().clone())
            .unwrap_or_else(|| "untitled.md".to_string());

        let initial_folder = tab
            .doc
            .borrow()
            .path()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| self.explorer.root_folder());
        let title = if scratchpad.is_some() {
            SAVE_COPY_LABEL
        } else {
            "Save As"
        };
        let request = crate::ui::file_chooser_dialog::ChooserRequest::save_file(title, true)
            .initial_folder(initial_folder)
            .initial_name(Some(initial_name))
            .context_folders(self.chooser_context_folders())
            .show_recent_folders(self.behavior.borrow().clone().remember_recent);

        let this = self.clone();
        let tab = tab.clone();
        crate::ui::file_chooser_dialog::choose_save(&self.window, request, move |result| {
            let Some(destination) = result else {
                tab.editor_view.grab_focus();
                return;
            };
            this.save_as_destination_for(&tab, &destination, flow);
        });
    }

    #[cfg(test)]
    pub(super) fn save_as_path_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        path: &Path,
        then: Option<PendingAction>,
    ) {
        let destination = fsutil::SaveTarget::observe(path).unwrap();
        self.save_as_destination_for(tab, &destination, PendingFlow::new(self, then));
    }

    fn save_as_destination_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        destination: &fsutil::SaveTarget,
        flow: PendingFlow,
    ) {
        if tab.diff_active() || tab.is_process_running() {
            return;
        }

        if let Err(err) = destination.verify() {
            self.show_error("Could not save", &err.to_string());
            return;
        }
        let canonical = destination.path();
        if self.is_scratchpad_storage(canonical) {
            self.show_error(
                "Could not save",
                "Choose a location outside Based’s scratchpad storage.",
            );
            return;
        }
        if self
            .workspace
            .borrow()
            .tab_for_path(canonical)
            .is_some_and(|owner_id| owner_id != tab.id)
        {
            self.show_error(
                "Could not save",
                "That file is already open in another tab.",
            );
            return;
        }

        if tab.scratchpad.get().is_some() {
            match Document::new().save_to(destination, tab.current_text()) {
                Ok(()) => {
                    self.refresh_explorer_if_affected(None, Some(canonical));
                    self.refresh_explorer_diffs();
                    self.toast(ToastKind::Success, "Saved a copy");
                }
                Err(err) => self.show_error("Could not save a copy", &err.to_string()),
            }
            return;
        }

        let previous = tab.canonical_path();
        if previous.as_deref() == Some(canonical) {
            self.save_flow_for(tab, flow);
            return;
        }
        let was_process = tab.is_process_tab();
        match self.persist_for(tab, Some(destination)) {
            Ok(()) => {
                *tab.untitled_name.borrow_mut() = None;
                // Saving a strictly read-only reference or process output tab
                // to a file turns it into an ordinary editable document.
                if was_process {
                    tab.clear_process_state();
                    let (start, end) = tab.editor_buffer.bounds();
                    tab.editor_buffer.remove_all_tags(&start, &end);
                    let text = tab.current_text();
                    tab.doc
                        .borrow_mut()
                        .set_line_ending(crate::core::textstats::detect_line_ending(&text));
                    self.clear_edit_for(tab);
                    self.refresh_pinned_scripts();
                }
                if was_process || tab.flags.locked_read_only.get() {
                    tab.flags.locked_read_only.set(false);
                    self.set_read_only_for(tab, false);
                    tab.sync_mode_menu();
                    tab.update_tab_page();
                    self.reconcile_tab_chrome(tab);
                }
                self.refresh_explorer_if_affected(
                    previous.as_deref(),
                    tab.canonical_path().as_deref(),
                );
                self.finish_save_as_for(tab, previous, flow);
            }
            Err(err) => {
                self.show_error("Could not save", &err);
            }
        }
    }

    fn finish_save_as_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        previous: Option<PathBuf>,
        flow: PendingFlow,
    ) {
        let current = tab.canonical_path();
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
            flow.complete(self, tab);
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
                flow.complete(&this, &tab);
            },
        );
    }

    pub(super) fn copy_baseline_from_for(&self, tab: &DocumentTab, previous: &Path) {
        let Some(target) = tab.canonical_path() else {
            return;
        };
        let source = self.store.baseline_path_for_canonical(previous);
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
            PendingAction::Close(target) => self.advance_close_for(
                tab,
                target,
                CloseStep::after_draft_resolved(tab.has_accepted_diff()),
            ),
        }
    }

    fn cancel_pending_close(&self, action: Option<&PendingAction>) {
        if let Some(PendingAction::Close(target)) = action {
            self.cancel_close_for(*target);
        }
    }

    fn confirm_scratchpad_close_failure(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        target: CloseTarget,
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
                    this.run_pending_for(&tab, PendingAction::Close(target));
                } else {
                    this.cancel_close_for(target);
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
        if self.window.visible_dialog().is_some() {
            return false;
        }
        let mut close_state = self.close_state.get();
        if !close_state.begin_window_close() {
            return false;
        }
        self.close_state.set(close_state);
        self.capture_quitting_session();
        self.continue_window_close_inner()
    }

    pub(super) fn continue_window_close(self: &Rc<Self>) {
        if !self.close_state.get().is_closing_window() {
            return;
        }
        if self.continue_window_close_inner() {
            self.window.close();
        }
    }

    fn continue_window_close_inner(self: &Rc<Self>) -> bool {
        let tabs = self.ordered_tabs();
        let observations: Vec<TabCloseObs> = tabs
            .iter()
            .map(|tab| TabCloseObs {
                id: tab.id,
                dirty: tab.flags.dirty.get(),
                scratchpad: tab.scratchpad.get().is_some(),
                accepted_review: tab.has_accepted_diff(),
                running_process: tab.is_process_running(),
            })
            .collect();
        let has_running_bg_script = self.first_running_bg_script_name().is_some();

        match next_window_close_command(&observations, has_running_bg_script) {
            WindowCloseCommand::FlushScratchpad { tab_id } => {
                if let Some(tab) = tabs.iter().find(|tab| tab.id == tab_id) {
                    match self.save_scratchpad(tab) {
                        Ok(()) => self.continue_window_close_inner(),
                        Err(err) => {
                            self.select_tab_for_close(tab);
                            self.confirm_scratchpad_close_failure(tab, CloseTarget::Window, &err);
                            false
                        }
                    }
                } else {
                    self.continue_window_close_inner()
                }
            }
            WindowCloseCommand::PromptTab { tab_id, step } => {
                if let Some(tab) = tabs.iter().find(|tab| tab.id == tab_id) {
                    self.select_tab_for_close(tab);
                    self.advance_close_for(tab, CloseTarget::Window, step);
                }
                false
            }
            WindowCloseCommand::AskStopBackgroundScripts => {
                let name = self.first_running_bg_script_name().unwrap_or_default();
                let this = self.clone();
                dialogs::ask(
                    &self.window,
                    "Stop running script?",
                    &format!("“{name}” is still running. Closing Based will stop the process."),
                    &[
                        Response::new("cancel", "Cancel"),
                        Response::destructive("stop", "Stop and Close"),
                    ],
                    "cancel",
                    "cancel",
                    move |response| {
                        if response == "stop" {
                            this.stop_all_background_scripts();
                            this.continue_window_close();
                        } else {
                            this.cancel_close_for(CloseTarget::Window);
                        }
                    },
                );
                false
            }
            WindowCloseCommand::FinishWindowClose => {
                self.save_quitting_session();
                let mut close_state = self.close_state.get();
                close_state.allow_window_close();
                self.close_state.set(close_state);
                true
            }
        }
    }

    pub(super) fn select_tab_for_close(&self, tab: &DocumentTab) {
        let mut close_state = self.close_state.get();
        let previous = close_state.replace_selecting_for_close(true);
        self.close_state.set(close_state);
        self.tab_view.set_selected_page(tab.page());
        let mut close_state = self.close_state.get();
        close_state.replace_selecting_for_close(previous);
        self.close_state.set(close_state);
    }

    pub(super) fn close_step_for(&self, tab: &DocumentTab) -> CloseStep {
        CloseStep::for_tab(
            tab.flags.dirty.get(),
            tab.scratchpad.get().is_some(),
            tab.has_accepted_diff(),
            tab.is_process_running(),
        )
    }

    pub(super) fn advance_close_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        target: CloseTarget,
        step: CloseStep,
    ) {
        match step {
            CloseStep::AskToSave => self.require_saved_for(tab, PendingAction::Close(target)),
            CloseStep::FlushScratchpad => {
                self.save_then_for(tab, Some(PendingAction::Close(target)))
            }
            CloseStep::AskToDiscardReview => {
                self.confirm_discard_review_for(tab, AfterDiscardReview::Close(target));
            }
            CloseStep::AskToStopProcess => {
                self.confirm_stop_process_for(tab, target);
            }
            CloseStep::Finish => self.finish_close_for(tab, target),
        }
    }

    fn confirm_stop_process_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, target: CloseTarget) {
        let name = tab.display_name();
        let this = self.clone();
        let tab = tab.clone();
        dialogs::ask(
            &self.window,
            "Stop running command?",
            &format!("“{name}” is still running. Closing this tab will stop the process."),
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("stop", "Stop and Close"),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response == "stop" {
                    tab.clear_process_state();
                    this.refresh_pinned_scripts();
                    this.finish_close_for(&tab, target);
                } else {
                    this.cancel_close_for(target);
                }
            },
        );
    }

    pub(super) fn finish_close_for(self: &Rc<Self>, tab: &DocumentTab, target: CloseTarget) {
        match target {
            CloseTarget::Tab(id) => self.finish_close_tab(id, true),
            CloseTarget::Window => {
                // Already resolved tabs stay closed if a later prompt cancels quit.
                self.close_tab_immediately(tab);
                self.continue_window_close();
            }
        }
    }

    pub(super) fn cancel_close_for(&self, target: CloseTarget) {
        match target {
            CloseTarget::Tab(id) => self.finish_close_tab(id, false),
            CloseTarget::Window => {
                self.quitting_session.borrow_mut().take();
                let mut close_state = self.close_state.get();
                close_state.cancel_window_close();
                self.close_state.set(close_state);
            }
        }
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

    pub(super) fn close_tab_immediately(&self, tab: &DocumentTab) {
        self.close_page_immediately(tab.page());
    }

    pub(super) fn close_page_immediately(&self, page: &adw::TabPage) {
        let mut close_state = self.close_state.get();
        let prev = close_state.replace_force_closing_tab(true);
        self.close_state.set(close_state);
        self.tab_view.close_page(page);
        let mut close_state = self.close_state.get();
        close_state.replace_force_closing_tab(prev);
        self.close_state.set(close_state);
    }

    /// Rename or Move for the current keyboard focus: the Folder Sidebar's
    /// selected row when focus is in its tree, otherwise the active tab.
    /// The F2 accelerator reaches this action before the tree's own key
    /// handler; when the action is disabled (Diff Mode or a scratchpad
    /// active tab), the tree handler still receives F2 directly, so
    /// sidebar rename keeps working there too.
    pub(super) fn rename_for_focus(self: &Rc<Self>) {
        if let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window)
            && self.explorer.is_tree_widget(&focus)
        {
            self.explorer.rename_selected();
            return;
        }
        let tab = self.active_tab();
        self.show_rename_for(&tab);
    }

    /// Ask for a new name or path for `tab`. Does nothing in Diff Mode.
    pub(super) fn show_rename_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if tab.diff_active() || tab.scratchpad.get().is_some() || tab.is_process_tab() {
            return;
        }
        let Some(path) = tab.canonical_path() else {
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
        let Some(current) = tab.canonical_path() else {
            return;
        };
        let request =
            crate::ui::file_chooser_dialog::ChooserRequest::save_file("Choose New Location", false)
                .accept_label("Select")
                .initial_folder(current.parent().map(Path::to_path_buf))
                .initial_name(
                    current
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(ToOwned::to_owned),
                )
                .context_folders(self.chooser_context_folders())
                .show_recent_folders(self.behavior.borrow().clone().remember_recent);

        let entry = entry.clone();
        crate::ui::file_chooser_dialog::choose_file(&self.window, request, move |result| {
            if let Some(path) = result {
                entry.set_text(&path.display().to_string());
                entry.set_position(-1);
                entry.grab_focus();
            }
        });
    }

    pub(super) fn rename_file_for(&self, tab: &DocumentTab, input: &str) {
        if let Some(path) = tab.canonical_path() {
            self.rename_explorer_file(&path, input);
        }
    }

    pub(super) fn check_external_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, after: ExternalCheck) {
        if tab.flags.external_dialog_open.get() {
            return;
        }
        if let Some(compare) = tab.compare.borrow().clone() {
            if compare.review_active() {
                self.check_compare_external_for(tab, &compare);
            }
            return;
        }

        let change = tab.doc.borrow_mut().disk_change();
        match change {
            DiskChange::Modified(_) => {}
            DiskChange::Unchanged => {
                self.run_after_check_for(tab, after);
                return;
            }
            DiskChange::Unavailable(_) => {
                self.toast(ToastKind::Warning, "The current file is unavailable");
                self.run_after_check_for(tab, after);
                return;
            }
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
        self.show_document_text_for(tab);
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

/// RAII guard for an optional [`PendingAction`] threaded across save and Save As
/// callbacks. Dropping it without calling `complete` or `take` automatically
/// cancels any pending close transaction.
struct PendingFlow {
    window: Weak<AppWindow>,
    action: Option<PendingAction>,
}

impl PendingFlow {
    fn new(window: &Rc<AppWindow>, action: Option<PendingAction>) -> Self {
        Self {
            window: Rc::downgrade(window),
            action,
        }
    }

    fn take(&mut self) -> Option<PendingAction> {
        self.action.take()
    }

    fn complete(mut self, window: &Rc<AppWindow>, tab: &Rc<DocumentTab>) {
        if let Some(action) = self.action.take() {
            window.run_pending_for(tab, action);
        }
    }
}

impl Drop for PendingFlow {
    fn drop(&mut self) {
        if let Some(action) = self.action.take()
            && let Some(window) = self.window.upgrade()
        {
            window.cancel_pending_close(Some(&action));
        }
    }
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
