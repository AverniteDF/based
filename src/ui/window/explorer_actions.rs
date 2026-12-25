//! Folder Sidebar item and container actions: create, rename/move, copy and
//! move to Trash, keeping open tabs and baselines synchronized.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::core::baseline_batch;
use crate::core::explorer;
use crate::core::rename::{MoveKind, MovePlan, RenameError};
use crate::ui::create_baselines_dialog;
use crate::ui::dialogs::{self, Response};
use crate::ui::explorer::ExplorerAction;
use crate::ui::find_in_files_dialog;
use crate::ui::toast::ToastKind;

use super::AppWindow;
use super::tab::DocumentTab;

impl AppWindow {
    pub(super) fn handle_explorer_action(self: &Rc<Self>, action: ExplorerAction) {
        match action {
            ExplorerAction::OpenFiles(paths) => {
                for path in paths {
                    self.open_path_in_tab_then(&path, false, |this, _| {
                        this.explorer.focus_tree();
                    });
                }
            }
            ExplorerAction::OpenAsRoot(dir) => {
                self.navigate_explorer_folder_first_row(&dir);
            }
            ExplorerAction::OpenParentFolder => self.move_explorer_to_parent(),
            ExplorerAction::FindInFolder(dir) => self.open_find_in_folder(dir),
            ExplorerAction::NewFile { parent_dir } => self.show_new_entry_dialog(parent_dir, false),
            ExplorerAction::NewFolder { parent_dir } => {
                self.show_new_entry_dialog(parent_dir, true)
            }
            ExplorerAction::Rename { path, is_dir } => {
                if is_dir {
                    self.show_rename_explorer_folder(path);
                } else {
                    self.show_rename_explorer_file(path);
                }
            }
            ExplorerAction::MoveEntries { entries, dest_dir } => {
                self.move_explorer_entries(&entries, &dest_dir);
            }
            ExplorerAction::CopyEntries { sources, dest_dir } => {
                self.copy_explorer_entries(&sources, &dest_dir);
            }
            ExplorerAction::CopyName(path) => self.copy_explorer_name(&path),
            ExplorerAction::CopyFullPath(path) => self.copy_explorer_full_path(&path, false),
            ExplorerAction::CopyFullPathWithToast(path) => {
                self.copy_explorer_full_path(&path, true)
            }
            ExplorerAction::DeleteEntries(entries) => {
                self.trash_explorer_entries(&entries);
            }
            ExplorerAction::CreateBaselines(paths) => {
                self.open_create_baselines_dialog(paths);
            }
            ExplorerAction::TrashOpenFile(path) => self.open_path_in_tab(&path, false),
            ExplorerAction::TrashRestoreEntries(entries) => self.restore_trash_entries(&entries),
            ExplorerAction::TrashDeleteEntries(entries) => self.delete_trash_entries(&entries),
            ExplorerAction::TrashEmpty => self.empty_trash(),
            ExplorerAction::OpenTrashFolder => self.open_trash_folder(),
            ExplorerAction::OpenTerminal(dir) => self.open_terminal_in(&dir),
            ExplorerAction::ListingError(err) => self.show_error("Could not open folder", &err),
            ExplorerAction::ReturnFocus => self.restore_content_focus(),
        }
    }

    pub(super) fn open_terminal_in(&self, dir: &Path) {
        if let Err(err) = explorer::open_terminal_in(dir) {
            self.toast(ToastKind::Warning, &err);
        }
    }

    pub(super) fn restore_trash_entries(&self, entries: &[crate::core::trash::TrashEntry]) {
        if entries.len() == 1 {
            self.restore_trash_entry(&entries[0]);
            return;
        }
        let mut restored_count = 0usize;
        let mut needs_refresh = false;
        let mut errors = Vec::new();
        for entry in entries {
            match self.trash_store.restore(entry) {
                Ok(restored) => {
                    restored_count += 1;
                    if self.explorer.contains_path(&restored)
                        || self.explorer.contains_path(&entry.trashed_path)
                    {
                        needs_refresh = true;
                    }
                }
                Err(err) => errors.push(format!("{}: {err}", entry.display_name())),
            }
        }
        if needs_refresh {
            self.explorer.refresh();
        }
        if restored_count > 0 {
            self.toast(
                ToastKind::Success,
                &format!("Restored {restored_count} items"),
            );
        }
        if !errors.is_empty() {
            self.show_error("Could not restore some items", &errors.join("\n"));
        }
    }

    pub(super) fn delete_trash_entries(&self, entries: &[crate::core::trash::TrashEntry]) {
        if entries.len() == 1 {
            self.delete_trash_entry(&entries[0]);
            return;
        }
        let mut deleted_count = 0usize;
        let mut needs_refresh = false;
        let mut errors = Vec::new();
        for entry in entries {
            match self.trash_store.delete_permanently(entry) {
                Ok(()) => {
                    deleted_count += 1;
                    if self.explorer.contains_path(&entry.trashed_path) {
                        needs_refresh = true;
                    }
                }
                Err(err) => errors.push(format!("{}: {err}", entry.display_name())),
            }
        }
        if needs_refresh {
            self.explorer.refresh();
        }
        if deleted_count > 0 {
            self.toast(
                ToastKind::Info,
                &format!("Permanently deleted {deleted_count} items"),
            );
        }
        if !errors.is_empty() {
            self.show_error(
                "Could not delete some items permanently",
                &errors.join("\n"),
            );
        }
    }

    pub(super) fn restore_trash_entry(&self, entry: &crate::core::trash::TrashEntry) {
        let name = entry.display_name();
        match self.trash_store.restore(entry) {
            Ok(restored) => {
                if self.explorer.contains_path(&restored)
                    || self.explorer.contains_path(&entry.trashed_path)
                {
                    self.explorer.refresh();
                }
                self.toast(ToastKind::Success, &format!("Restored \"{name}\""));
            }
            Err(err) => self.show_error("Could not restore from Trash", &err),
        }
    }

    pub(super) fn delete_trash_entry(&self, entry: &crate::core::trash::TrashEntry) {
        let name = entry.display_name();
        match self.trash_store.delete_permanently(entry) {
            Ok(()) => {
                if self.explorer.contains_path(&entry.trashed_path) {
                    self.explorer.refresh();
                }
                self.toast(ToastKind::Info, &format!("Permanently deleted \"{name}\""));
            }
            Err(err) => self.show_error("Could not delete permanently", &err),
        }
    }

    pub(super) fn empty_trash(&self) {
        let files_dir = self.trash_store.files_dir();
        match self.trash_store.empty() {
            Ok(count) => {
                if self.explorer.root_folder().as_deref() == Some(files_dir.as_path()) {
                    self.explorer.refresh();
                }
                let msg = if count == 1 {
                    "Emptied Trash (1 item)".to_string()
                } else {
                    format!("Emptied Trash ({count} items)")
                };
                self.toast(ToastKind::Info, &msg);
            }
            Err(err) => self.show_error("Could not empty Trash", &err),
        }
    }

    fn open_trash_folder(&self) {
        match self.trash_store.ensure_files_dir() {
            Ok(dir) => {
                self.set_explorer_folder(&dir);
            }
            Err(err) => self.show_error("Could not open Trash folder", &err.to_string()),
        }
    }

    fn open_find_in_folder(self: &Rc<Self>, folder: PathBuf) {
        let query = self.short_editor_selection();
        let weak = Rc::downgrade(self);
        find_in_files_dialog::present(
            &self.window,
            folder,
            false,
            self.behavior.borrow().clone().remember_recent,
            query,
            super::dirty_open_buffers,
            move |path, jump| {
                weak.upgrade()
                    .is_some_and(|this| this.open_search_match(path, jump))
            },
        );
    }

    pub(super) fn copy_explorer_entries(&self, sources: &[PathBuf], dest_dir: &Path) {
        if dest_dir
            .canonicalize()
            .is_ok_and(|dir| self.is_scratchpad_storage(&dir))
        {
            self.show_error(
                "Could not copy items",
                &RenameError::ScratchpadDestination.to_string(),
            );
            return;
        }
        if sources.len() == 1 {
            self.copy_explorer_entry(&sources[0], dest_dir);
            return;
        }
        let mut copied = 0usize;
        let mut errors = Vec::new();
        for source in sources {
            match explorer::copy_entry(source, dest_dir) {
                Ok(_) => copied += 1,
                Err(err) => errors.push(err),
            }
        }
        if copied > 0 {
            self.explorer.refresh_and_expand(dest_dir);
            self.toast(ToastKind::Success, &format!("Copied {copied} items"));
        }
        if !errors.is_empty() {
            self.show_error("Could not copy some items", &errors.join("\n"));
        }
    }

    pub(super) fn copy_explorer_entry(&self, source: &Path, dest_dir: &Path) {
        match explorer::copy_entry(source, dest_dir) {
            Ok(target) => {
                self.explorer.refresh_and_expand(dest_dir);
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.toast(ToastKind::Success, &format!("Copied to {name}"));
            }
            Err(err) => self.show_error("Could not copy item", &err),
        }
    }

    fn copy_explorer_name(self: &Rc<Self>, path: &Path) {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            return;
        };
        self.window.clipboard().set_text(&name);
        self.flash_copy_button();
    }

    fn copy_explorer_full_path(self: &Rc<Self>, path: &Path, show_toast: bool) {
        let full = path
            .canonicalize()
            .unwrap_or_else(|_| path.to_path_buf())
            .display()
            .to_string();
        self.window.clipboard().set_text(&full);
        self.flash_copy_button();
        if show_toast {
            self.toast(ToastKind::Success, "Copied full path");
        }
    }

    fn show_new_entry_dialog(self: &Rc<Self>, parent_dir: PathBuf, is_dir: bool) {
        let (heading, body) = if is_dir {
            ("New Folder", "Enter a name for the new folder.")
        } else {
            ("New File", "Enter a name for the new file.")
        };

        let entry = gtk::Entry::new();
        entry.set_activates_default(true);
        entry.set_hexpand(true);

        let dialog = dialogs::build(
            heading,
            body,
            &[
                Response::new("cancel", "Cancel"),
                Response::suggested("create", "Create"),
            ],
            "create",
            "cancel",
        );
        dialog.set_extra_child(Some(&entry));
        dialog.set_focus(Some(&entry));
        {
            let entry_weak = entry.downgrade();
            dialog.connect_map(move |_| {
                if let Some(e) = entry_weak.upgrade() {
                    e.grab_focus();
                }
            });
        }

        let this = self.clone();
        dialogs::choose(&dialog, &self.window, move |response| {
            if response == "create" {
                if is_dir {
                    this.create_explorer_folder(&parent_dir, &entry.text());
                } else {
                    this.create_explorer_file(&parent_dir, &entry.text());
                }
            }
        });
    }

    pub(super) fn create_explorer_file(self: &Rc<Self>, parent_dir: &Path, input: &str) {
        let result = self
            .check_explorer_create(parent_dir, input)
            .and_then(|()| explorer::create_file(parent_dir, input));
        match result {
            Ok(path) => {
                self.explorer.refresh_and_expand(parent_dir);
                self.open_path_in_tab(&path, false);
            }
            Err(err) => self.show_error("Could not create file", &err),
        }
    }

    pub(super) fn create_explorer_folder(&self, parent_dir: &Path, input: &str) {
        let result = self
            .check_explorer_create(parent_dir, input)
            .and_then(|()| explorer::create_folder(parent_dir, input));
        match result {
            Ok(path) => {
                self.explorer.refresh_and_expand(parent_dir);
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.toast(ToastKind::Success, &format!("Created folder {name}"));
            }
            Err(err) => self.show_error("Could not create folder", &err),
        }
    }

    fn check_explorer_create(&self, parent: &Path, input: &str) -> Result<(), String> {
        let name = explorer::validate_new_entry_name(input)?;
        let parent = parent.canonicalize().map_err(|err| err.to_string())?;
        if self.is_scratchpad_storage(&parent.join(name)) {
            return Err(RenameError::ScratchpadDestination.to_string());
        }
        Ok(())
    }

    fn show_rename_explorer_file(self: &Rc<Self>, path: PathBuf) {
        let is_symlink = fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if !is_symlink
            && let Ok(canonical) = path.canonicalize()
            && let Some(tab) = self.tab_for_canonical_path(&canonical)
        {
            if tab.diff_active() {
                self.show_error(
                    "Could not rename or move file",
                    "Leave Diff Mode before renaming or moving this file.",
                );
                return;
            }
            self.show_rename_for(&tab);
            return;
        }

        let current = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();

        let entry = gtk::Entry::new();
        entry.set_text(&current);
        entry.set_activates_default(true);
        entry.set_hexpand(true);

        let browse = gtk::Button::with_label("...");
        {
            let weak = Rc::downgrade(self);
            let entry = entry.clone();
            let path_for_browse = path.clone();
            browse.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.browse_rename_path(&path_for_browse, &entry);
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
        dialogs::choose(&dialog, &self.window, move |response| {
            if response == "rename" {
                this.rename_explorer_file(&path, &entry.text());
            }
        });
    }

    fn browse_rename_path(&self, current: &Path, entry: &gtk::Entry) {
        let request =
            crate::ui::file_chooser_dialog::ChooserRequest::save_file("Choose New Location", false)
                .accept_label("Select")
                .initial_folder(current.parent().map(Path::to_path_buf))
                .initial_name(
                    current
                        .file_name()
                        .and_then(|n| n.to_str())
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

    pub(super) fn rename_explorer_file(&self, path: &Path, input: &str) {
        self.report_single_move(MovePlan::from_input(path, input), false);
    }

    fn report_single_move(&self, plan: Result<MovePlan, RenameError>, is_dir: bool) {
        let result = plan.and_then(|plan| {
            let failures = self.execute_move(&plan, true)?;
            if plan.kind != MoveKind::Directory {
                self.refresh_explorer_if_affected(Some(&plan.source), Some(&plan.destination));
            }
            Ok((plan, failures))
        });
        match result {
            Ok((plan, failures)) => {
                let new_path = &plan.destination;
                let name = new_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let what = if new_path.parent() != plan.source.parent() {
                    format!("Moved to {}", new_path.display())
                } else {
                    format!("Renamed to {name}")
                };
                if failures.is_empty() {
                    self.toast(ToastKind::Success, &what);
                } else if plan.kind == MoveKind::Directory {
                    self.show_error(
                        "Some baselines were not moved",
                        &format!(
                            "The folder is now at {}, but {} baseline(s) could not be moved.\n\n\
                             The old baselines remain in the baseline store and can be linked \
                             from Manage App… → Baselines.",
                            new_path.display(),
                            failures.len()
                        ),
                    );
                } else {
                    let (_, err) = &failures[0];
                    self.show_error(
                        "Baseline not moved",
                        &format!(
                            "The file is now at {}, but its baseline could not be moved: \
                             {err}\n\nThe old baseline is still in the baseline store. \
                             Manage App… → Baselines can link it to this \
                             document.",
                            new_path.display()
                        ),
                    );
                }
            }
            Err(RenameError::Unchanged) => {}
            Err(
                err @ (RenameError::Empty
                | RenameError::InvalidName
                | RenameError::MissingFolder(_)
                | RenameError::IntoSelf),
            ) => {
                self.toast(ToastKind::Error, &err.to_string());
            }
            Err(err) => self.show_error(
                if is_dir {
                    "Could not rename or move folder"
                } else {
                    "Could not rename or move file"
                },
                &err.to_string(),
            ),
        }
    }

    fn show_rename_explorer_folder(self: &Rc<Self>, path: PathBuf) {
        if let Some(reason) = self.folder_mutation_block_reason(&path, "renaming or moving") {
            self.show_error("Could not rename or move folder", &reason);
            return;
        }

        let current = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();

        let entry = gtk::Entry::new();
        entry.set_text(&current);
        entry.set_activates_default(true);
        entry.set_hexpand(true);

        let dialog = dialogs::build(
            "Rename or Move Folder",
            "Enter a new name and/or path.",
            &[
                Response::new("cancel", "Cancel"),
                Response::suggested("rename", "Rename"),
            ],
            "rename",
            "cancel",
        );
        dialog.set_extra_child(Some(&entry));
        dialog.set_focus(Some(&entry));

        let this = self.clone();
        dialogs::choose(&dialog, &self.window, move |response| {
            if response == "rename" {
                this.rename_explorer_folder(&path, &entry.text());
            }
        });
    }

    pub(super) fn rename_explorer_folder(&self, path: &Path, input: &str) {
        self.report_single_move(MovePlan::from_input(path, input), true);
    }

    fn execute_move(
        &self,
        plan: &MovePlan,
        record_recent: bool,
    ) -> Result<Vec<(PathBuf, io::Error)>, RenameError> {
        if self.affects_scratchpad_storage(&plan.source) {
            return Err(RenameError::ScratchpadSource);
        }
        if self.is_scratchpad_storage(&plan.destination) {
            return Err(RenameError::ScratchpadDestination);
        }
        let tabs = match plan.kind {
            MoveKind::Directory => self.tabs_under_dir(&plan.source),
            MoveKind::File => self
                .tab_for_canonical_path(&plan.source)
                .into_iter()
                .collect(),
            MoveKind::Symlink => Vec::new(),
        };
        let shells = match plan.kind {
            MoveKind::Directory => self.shells_under_dir(&plan.source),
            MoveKind::File => self
                .shell_for_canonical_path(&plan.source)
                .into_iter()
                .collect(),
            MoveKind::Symlink => Vec::new(),
        };
        if tabs
            .iter()
            .any(|tab| tab.diff_active() || tab.has_accepted_diff())
        {
            return Err(if plan.kind == MoveKind::Directory {
                RenameError::ReviewingFolder
            } else {
                RenameError::ReviewingFile
            });
        }
        // An open draft or dormant restored tab can own a destination even
        // after its file goes missing.
        let destination_open = match plan.kind {
            MoveKind::Directory => {
                !self.tabs_under_dir(&plan.destination).is_empty()
                    || !self.shells_under_dir(&plan.destination).is_empty()
            }
            MoveKind::File | MoveKind::Symlink => self
                .workspace
                .borrow()
                .tab_for_path(&plan.destination)
                .is_some(),
        };
        if destination_open {
            return Err(RenameError::OpenDestination);
        }
        let outcome = plan.execute(&self.store)?;
        if self.persist_settings && plan.kind != MoveKind::Symlink {
            match crate::core::script_state::ScriptStateStore::default().transfer_path(
                &plan.source,
                &plan.destination,
                plan.kind == MoveKind::Directory,
            ) {
                Ok(true) => self.refresh_pinned_scripts(),
                Ok(false) => {}
                Err(err) => self.toast(
                    ToastKind::Warning,
                    &format!("Moved, but could not update script presets: {err}"),
                ),
            }
        }
        for tab in &tabs {
            let path = tab.canonical_path().expect("a moved tab has a path");
            let destination = if plan.kind == MoveKind::Directory {
                plan.destination.join(
                    path.strip_prefix(&plan.source)
                        .expect("a tab under the moved folder"),
                )
            } else {
                plan.destination.clone()
            };
            tab.doc
                .borrow_mut()
                .retarget_path(destination, outcome.copied.as_ref());
        }
        for shell in &shells {
            let path = shell.canonical_path().expect("a moved shell has a path");
            let destination = if plan.kind == MoveKind::Directory {
                plan.destination.join(
                    path.strip_prefix(&plan.source)
                        .expect("a shell under the moved folder"),
                )
            } else {
                plan.destination.clone()
            };
            shell.retarget_file_path(destination);
        }
        self.sync_tab_and_shell_paths(&tabs, &shells);
        for tab in tabs {
            if record_recent && plan.kind == MoveKind::File {
                self.record_recent_path(&plan.destination);
            }
            tab.invalidate_baseline_cache();
            tab.refresh_baseline_differs(&self.store);
            self.reconcile_tab_chrome(&tab);
        }
        if !shells.is_empty() {
            if record_recent && plan.kind == MoveKind::File {
                self.record_recent_path(&plan.destination);
            }
            self.sort_tabs_if_enabled();
        }
        if plan.kind == MoveKind::Directory {
            self.explorer
                .refresh_after_dir_rename(&plan.source, &plan.destination);
        }
        Ok(outcome.baseline_failures)
    }

    pub(super) fn move_explorer_entries(
        &self,
        entries: &[explorer::ExplorerEntry],
        dest_dir: &Path,
    ) {
        let pruned = explorer::prune_nested_entries(entries);
        if pruned.is_empty() {
            return;
        }
        if pruned.len() == 1 {
            let entry = &pruned[0];
            self.report_single_move(MovePlan::into_folder(&entry.path, dest_dir), entry.is_dir);
            return;
        }

        let mut moved = 0usize;
        let mut errors = Vec::new();
        let mut baseline_failures = 0usize;
        for entry in &pruned {
            match MovePlan::into_folder(&entry.path, dest_dir)
                .and_then(|plan| self.execute_move(&plan, false))
            {
                Ok(failures) => {
                    moved += 1;
                    baseline_failures += failures.len();
                }
                Err(RenameError::Unchanged) => {}
                Err(err) => errors.push(format!("{}: {err}", entry.name)),
            }
        }

        if moved > 0 {
            self.explorer.refresh_and_expand(dest_dir);
            let dest_name = explorer::folder_display_name(dest_dir);
            if baseline_failures == 0 {
                self.toast(
                    ToastKind::Success,
                    &format!("Moved {moved} items to \"{dest_name}\""),
                );
            } else {
                self.toast(
                    ToastKind::Warning,
                    &format!(
                        "Moved {moved} items to \"{dest_name}\", but {baseline_failures} baseline(s) could not be moved"
                    ),
                );
            }
        }
        if !errors.is_empty() {
            self.show_error("Could not move some items", &errors.join("\n"));
        }
    }

    pub(super) fn trash_explorer_entries(&self, entries: &[explorer::ExplorerEntry]) {
        let pruned = explorer::prune_nested_entries(entries);
        if pruned.is_empty() {
            return;
        }
        if pruned.len() == 1 {
            let entry = &pruned[0];
            self.trash_explorer_entry(&entry.path);
            return;
        }

        let mut trashed = 0usize;
        let mut baseline_errors = 0usize;
        let mut errors = Vec::new();
        for entry in &pruned {
            match self.trash_single_entry_quiet(&entry.path) {
                Ok(bl_errs) => {
                    trashed += 1;
                    baseline_errors += bl_errs;
                }
                Err(Some(err)) => errors.push(format!("{}: {err}", entry.name)),
                Err(None) => {}
            }
        }
        self.explorer.refresh();
        if trashed > 0 {
            if baseline_errors == 0 {
                self.toast(ToastKind::Info, &format!("Moved {trashed} items to Trash"));
            } else {
                self.toast(
                    ToastKind::Warning,
                    &format!(
                        "Moved {trashed} items to Trash, but could not remove {baseline_errors} baseline(s)"
                    ),
                );
            }
        }
        if !errors.is_empty() {
            self.show_error("Could not move some items to Trash", &errors.join("\n"));
        }
    }

    /// Move one item to Trash without refreshing or toasting. Returns the
    /// number of baseline removal errors on success, or `Err(None)` if the
    /// path was already missing.
    fn trash_single_entry_quiet(&self, path: &Path) -> Result<usize, Option<String>> {
        if self.affects_scratchpad_storage(path) {
            return Err(Some(RenameError::ScratchpadSource.to_string()));
        }
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(None),
            Err(err) => return Err(Some(err.to_string())),
        };
        let is_dir = meta.is_dir();
        let is_symlink = meta.file_type().is_symlink();
        let canonical = if is_symlink {
            None
        } else {
            path.canonicalize().ok()
        };
        let affected_tabs = if let Some(canon) = canonical.as_deref() {
            if is_dir {
                self.tabs_under_dir(canon)
            } else {
                self.tab_for_canonical_path(canon).into_iter().collect()
            }
        } else {
            Vec::new()
        };
        if affected_tabs
            .iter()
            .any(|tab| tab.diff_active() || tab.has_accepted_diff())
        {
            return Err(Some(
                "Leave Diff Mode on open files before deleting them.".into(),
            ));
        }
        if let Err(err) = gio::File::for_path(path).trash(None::<&gio::Cancellable>) {
            return Err(Some(err.to_string()));
        }
        let mut baseline_errors = 0usize;
        if let Some(canon) = canonical.as_deref() {
            if is_dir {
                let (_, errors) = self.store.delete_baselines_under(canon);
                baseline_errors = errors.len();
            } else {
                match self.store.delete_for_canonical(canon) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => baseline_errors = 1,
                }
            }
        }
        let affected_shells = if let Some(canon) = canonical.as_deref() {
            if is_dir {
                self.shells_under_dir(canon)
            } else {
                self.shell_for_canonical_path(canon).into_iter().collect()
            }
        } else {
            Vec::new()
        };
        for shell in affected_shells {
            self.close_page_immediately(&shell.page);
        }
        for tab in affected_tabs {
            if !tab.flags.dirty.get() {
                self.close_tab_immediately(&tab);
            } else {
                tab.invalidate_baseline_cache();
                tab.refresh_baseline_differs(&self.store);
                self.update_title_for(&tab);
                if self.is_active_tab(&tab) {
                    self.update_diff_button();
                }
            }
        }
        Ok(baseline_errors)
    }

    pub(super) fn trash_explorer_entry(&self, path: &Path) {
        let result = self.trash_single_entry_quiet(path);
        self.explorer.refresh();
        let baseline_errors = match result {
            Ok(count) => count,
            Err(None) => return,
            Err(Some(err)) => {
                self.show_error("Could not move to Trash", &err);
                return;
            }
        };

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        if baseline_errors == 0 {
            self.toast(ToastKind::Info, &format!("Moved \"{name}\" to Trash"));
        } else {
            self.toast(
                ToastKind::Warning,
                &format!("Moved \"{name}\" to Trash, but could not remove its baseline"),
            );
        }
    }

    fn folder_mutation_block_reason(&self, path: &Path, verb: &str) -> Option<String> {
        let is_symlink = fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if is_symlink {
            return None;
        }
        let canonical = path.canonicalize().ok()?;
        let affected = self.tabs_under_dir(&canonical);
        if affected
            .iter()
            .any(|tab| tab.diff_active() || tab.has_accepted_diff())
        {
            return Some(format!(
                "Leave Diff Mode on open files inside this folder before {verb} it."
            ));
        }
        None
    }

    fn tabs_under_dir(&self, canonical_dir: &Path) -> Vec<Rc<DocumentTab>> {
        self.tabs
            .borrow()
            .iter()
            .filter(|tab| {
                tab.canonical_path()
                    .is_some_and(|path| path.starts_with(canonical_dir))
            })
            .cloned()
            .collect()
    }

    fn shells_under_dir(&self, canonical_dir: &Path) -> Vec<Rc<super::tab::TabShell>> {
        self.shells
            .borrow()
            .values()
            .filter(|shell| {
                shell
                    .canonical_path()
                    .is_some_and(|path| path.starts_with(canonical_dir))
            })
            .cloned()
            .collect()
    }

    pub(super) fn baseline_excluded_roots(&self) -> Vec<PathBuf> {
        vec![
            self.scratchpad_root.clone(),
            self.store.root().to_path_buf(),
            self.trash_store.root().to_path_buf(),
        ]
    }

    pub(super) fn open_create_baselines_dialog(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let weak = Rc::downgrade(self);
        create_baselines_dialog::present(
            &self.window,
            self.store.clone(),
            paths,
            self.baseline_excluded_roots(),
            move |files| {
                if let Some(this) = weak.upgrade() {
                    this.write_batch_baselines(files);
                }
            },
        );
    }

    pub(super) fn write_batch_baselines(self: &Rc<Self>, files: Vec<(PathBuf, PathBuf)>) {
        if files.is_empty() {
            return;
        }
        let store = self.store.clone();
        let sidebar_root = self.explorer.root_folder();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let cancel = Arc::new(AtomicBool::new(false));
            let report = baseline_batch::write_baselines(&store, &files, &cancel);
            let _ = tx.send(report);
        });

        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(15), move || match rx.try_recv() {
            Ok(report) => {
                if let Some(this) = weak.upgrade() {
                    this.finish_batch_baselines(report, sidebar_root.as_deref());
                }
                glib::ControlFlow::Break
            }
            Err(TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => glib::ControlFlow::Break,
        });
    }

    fn finish_batch_baselines(
        &self,
        report: baseline_batch::WriteReport,
        sidebar_root: Option<&Path>,
    ) {
        if !report.created.is_empty() {
            if report.created.len() == 1 {
                let name = report.created[0]
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| report.created[0].display().to_string());
                self.toast(
                    ToastKind::Success,
                    &format!("Created baseline for \"{name}\""),
                );
            } else {
                self.toast(
                    ToastKind::Success,
                    &format!("Created {} baselines", report.created.len()),
                );
            }
            self.refresh_after_baselines_created(&report.created);
        }
        if !report.failed.is_empty() {
            let lines: Vec<String> = report
                .failed
                .iter()
                .map(|(path, err)| {
                    let display = sidebar_root
                        .and_then(|root| path.strip_prefix(root).ok())
                        .unwrap_or(path.as_path());
                    format!("{}: {err}", display.display())
                })
                .collect();
            self.show_error("Could not create some baselines", &lines.join("\n"));
        }
    }

    pub(super) fn refresh_after_baselines_created(&self, created_canonicals: &[PathBuf]) {
        if created_canonicals.is_empty() {
            return;
        }
        let created_set: HashSet<&Path> = created_canonicals.iter().map(PathBuf::as_path).collect();
        let tabs: Vec<Rc<DocumentTab>> = self.tabs.borrow().clone();
        for tab in tabs {
            if tab
                .canonical_path()
                .is_some_and(|path| created_set.contains(path.as_path()))
            {
                tab.invalidate_baseline_cache();
                tab.refresh_baseline_differs(&self.store);
                self.update_title_for(&tab);
                if self.is_active_tab(&tab) {
                    self.update_diff_button();
                }
            }
        }
        self.explorer.refresh_diffs();
    }
}
