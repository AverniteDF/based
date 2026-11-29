//! Folder Sidebar item and container actions: create, rename/move, copy and
//! move to Trash, keeping open tabs and baseline snapshots synchronized.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;

use crate::core::explorer;
use crate::core::rename::{self, BaselineMove, RenameError};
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
            ExplorerAction::OpenAsRoot(dir) => self.set_explorer_folder(&dir),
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
            ExplorerAction::TrashOpenFile(path) => self.open_path_in_tab(&path, false),
            ExplorerAction::TrashRestoreEntries(entries) => self.restore_trash_entries(&entries),
            ExplorerAction::TrashDeleteEntries(entries) => self.delete_trash_entries(&entries),
            ExplorerAction::TrashEmpty => self.empty_trash(),
            ExplorerAction::OpenTrashFolder => self.open_trash_folder(),
            ExplorerAction::OpenTerminal(dir) => self.open_terminal_in(&dir),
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
            Ok(dir) => self.set_explorer_folder(&dir),
            Err(err) => self.show_error("Could not open Trash folder", &err.to_string()),
        }
    }

    fn open_find_in_folder(self: &Rc<Self>, folder: PathBuf) {
        let query = self.short_editor_selection();
        let weak = Rc::downgrade(self);
        find_in_files_dialog::present(
            &self.window,
            folder,
            query,
            super::dirty_open_buffers,
            move |path, jump| {
                weak.upgrade()
                    .is_some_and(|this| this.open_search_match(path, jump))
            },
        );
    }

    pub(super) fn copy_explorer_entries(&self, sources: &[PathBuf], dest_dir: &Path) {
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
        match explorer::create_file(parent_dir, input) {
            Ok(path) => {
                self.explorer.refresh_and_expand(parent_dir);
                self.open_path_in_tab(&path, false);
            }
            Err(err) => self.show_error("Could not create file", &err),
        }
    }

    pub(super) fn create_explorer_folder(&self, parent_dir: &Path, input: &str) {
        match explorer::create_folder(parent_dir, input) {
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
        let dialog = gtk::FileDialog::builder()
            .title("Choose New Location")
            .accept_label("Select")
            .modal(true)
            .build();
        if let Some(folder) = current.parent() {
            dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        if let Some(name) = current.file_name().and_then(|n| n.to_str()) {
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

    pub(super) fn rename_explorer_file(&self, path: &Path, input: &str) {
        let is_symlink = fs::symlink_metadata(path)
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
            self.rename_file_for(&tab, input);
            return;
        }

        let old_folder = path.parent().map(Path::to_path_buf);
        if !is_symlink
            && let Ok(canonical) = path.canonicalize()
            && let Ok(planned) = rename::plan(&canonical, input)
            && self.tab_for_canonical_path(&planned).is_some()
        {
            self.show_error(
                "Could not rename or move file",
                "That file is already open in another tab.",
            );
            return;
        }

        match rename::rename_file_path(path, &self.store, input) {
            Ok((new_path, baseline)) => {
                self.explorer.refresh();
                let name = new_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let moved = new_path.parent().map(Path::to_path_buf) != old_folder;
                let what = if moved {
                    format!("Moved to {}", new_path.display())
                } else {
                    format!("Renamed to {name}")
                };
                match baseline {
                    BaselineMove::None | BaselineMove::Moved => {
                        self.toast(ToastKind::Success, &what);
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
        if let Some(reason) = self.folder_mutation_block_reason(path, "renaming or moving") {
            self.show_error("Could not rename or move folder", &reason);
            return;
        }

        let is_symlink = fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let old_canonical = if is_symlink {
            None
        } else {
            path.canonicalize().ok()
        };
        let old_folder = old_canonical
            .as_deref()
            .unwrap_or(path)
            .parent()
            .map(Path::to_path_buf);

        match rename::rename_directory_path(path, &self.store, input) {
            Ok((new_dir, baseline_move)) => {
                if let Some(old_dir) = old_canonical.as_deref() {
                    let affected = self.tabs_under_dir(old_dir);
                    for tab in affected {
                        if let Some(old_tab_path) = tab.path_for_snapshot()
                            && let Ok(rel) = old_tab_path.strip_prefix(old_dir)
                        {
                            let new_tab_path = new_dir.join(rel);
                            tab.doc.borrow_mut().retarget_path(new_tab_path);
                            tab.invalidate_baseline_cache();
                            tab.refresh_baseline_differs(&self.store);
                            self.update_title_for(&tab);
                            if self.is_active_tab(&tab) {
                                self.update_diff_button();
                            }
                        }
                    }
                    self.explorer.refresh_after_dir_rename(old_dir, &new_dir);
                } else {
                    self.explorer.refresh();
                }

                let name = new_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let moved = new_dir.parent().map(Path::to_path_buf) != old_folder;
                let what = if moved {
                    format!("Moved to {}", new_dir.display())
                } else {
                    format!("Renamed to {name}")
                };
                if baseline_move.failed.is_empty() {
                    self.toast(ToastKind::Success, &what);
                } else {
                    self.show_error(
                        "Some baselines were not moved",
                        &format!(
                            "The folder is now at {}, but {} baseline(s) could not be moved.\n\n\
                             The old baselines remain in the snapshot store and can be linked \
                             from Manage App… → Baseline Snapshots.",
                            new_dir.display(),
                            baseline_move.failed.len()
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
            Err(err) => self.show_error("Could not rename or move folder", &err.to_string()),
        }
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
        let dest_input = format!("{}/", dest_dir.display());
        if pruned.len() == 1 {
            let entry = &pruned[0];
            if entry.is_dir {
                self.rename_explorer_folder(&entry.path, &dest_input);
            } else {
                self.rename_explorer_file(&entry.path, &dest_input);
            }
            return;
        }

        let mut moved = 0usize;
        let mut errors = Vec::new();
        let mut baseline_failures = 0usize;
        for entry in &pruned {
            let path = &entry.path;
            if entry.is_dir {
                if let Some(reason) = self.folder_mutation_block_reason(path, "moving") {
                    errors.push(format!("{}: {reason}", entry.name));
                    continue;
                }
                let is_symlink = fs::symlink_metadata(path)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                let old_canonical = if is_symlink {
                    None
                } else {
                    path.canonicalize().ok()
                };
                match rename::rename_directory_path(path, &self.store, &dest_input) {
                    Ok((new_dir, baseline_move)) => {
                        moved += 1;
                        baseline_failures += baseline_move.failed.len();
                        if let Some(old_dir) = old_canonical.as_deref() {
                            for tab in self.tabs_under_dir(old_dir) {
                                if let Some(old_tab_path) = tab.path_for_snapshot()
                                    && let Ok(rel) = old_tab_path.strip_prefix(old_dir)
                                {
                                    let new_tab_path = new_dir.join(rel);
                                    tab.doc.borrow_mut().retarget_path(new_tab_path);
                                    tab.invalidate_baseline_cache();
                                    tab.refresh_baseline_differs(&self.store);
                                    self.update_title_for(&tab);
                                    if self.is_active_tab(&tab) {
                                        self.update_diff_button();
                                    }
                                }
                            }
                            self.explorer.refresh_after_dir_rename(old_dir, &new_dir);
                        }
                    }
                    Err(RenameError::Unchanged) => {}
                    Err(err) => errors.push(format!("{}: {err}", entry.name)),
                }
            } else {
                let is_symlink = fs::symlink_metadata(path)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                if !is_symlink
                    && let Ok(canonical) = path.canonicalize()
                    && let Some(tab) = self.tab_for_canonical_path(&canonical)
                {
                    if tab.diff_active() {
                        errors.push(format!(
                            "{}: Leave Diff Mode before moving this file.",
                            entry.name
                        ));
                        continue;
                    }
                    match rename::rename_file_path(path, &self.store, &dest_input) {
                        Ok((new_path, baseline)) => {
                            moved += 1;
                            if matches!(baseline, BaselineMove::Failed(_)) {
                                baseline_failures += 1;
                            }
                            tab.doc.borrow_mut().retarget_path(new_path);
                            tab.invalidate_baseline_cache();
                            tab.refresh_baseline_differs(&self.store);
                            self.update_title_for(&tab);
                            if self.is_active_tab(&tab) {
                                self.update_diff_button();
                            }
                        }
                        Err(RenameError::Unchanged) => {}
                        Err(err) => errors.push(format!("{}: {err}", entry.name)),
                    }
                    continue;
                }
                match rename::rename_file_path(path, &self.store, &dest_input) {
                    Ok((_, baseline)) => {
                        moved += 1;
                        if matches!(baseline, BaselineMove::Failed(_)) {
                            baseline_failures += 1;
                        }
                    }
                    Err(RenameError::Unchanged) => {}
                    Err(err) => errors.push(format!("{}: {err}", entry.name)),
                }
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
            self.trash_explorer_entry(&entry.path, entry.is_dir);
            return;
        }

        let mut trashed = 0usize;
        let mut baseline_errors = 0usize;
        let mut errors = Vec::new();
        for entry in &pruned {
            match self.trash_single_entry_quiet(&entry.path, entry.is_dir) {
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
    fn trash_single_entry_quiet(&self, path: &Path, is_dir: bool) -> Result<usize, Option<String>> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(None),
            Err(err) => return Err(Some(err.to_string())),
        };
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
        if let Some(canon) = canonical.as_deref()
            && self.has_pending_open_under(canon, is_dir)
        {
            return Err(Some(
                "Finish the open prompt before deleting this item.".into(),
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

    pub(super) fn trash_explorer_entry(&self, path: &Path, is_dir: bool) {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.explorer.refresh();
                return;
            }
            Err(err) => {
                self.show_error("Could not move to Trash", &err.to_string());
                return;
            }
        };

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
            self.show_error(
                "Could not move to Trash",
                "Leave Diff Mode on open files before deleting them.",
            );
            return;
        }
        if let Some(canon) = canonical.as_deref()
            && self.has_pending_open_under(canon, is_dir)
        {
            self.show_error(
                "Could not move to Trash",
                "Finish the open prompt before deleting this item.",
            );
            return;
        }

        if let Err(err) = gio::File::for_path(path).trash(None::<&gio::Cancellable>) {
            self.show_error("Could not move to Trash", &err.to_string());
            return;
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

        self.explorer.refresh();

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
        if self.has_pending_open_under(&canonical, true) {
            return Some(format!(
                "Finish the open prompt for files inside this folder before {verb} it."
            ));
        }
        None
    }

    fn tabs_under_dir(&self, canonical_dir: &Path) -> Vec<Rc<DocumentTab>> {
        self.tabs
            .borrow()
            .iter()
            .filter(|tab| {
                tab.path_for_snapshot()
                    .is_some_and(|path| path.starts_with(canonical_dir))
            })
            .cloned()
            .collect()
    }

    fn has_pending_open_under(&self, canonical: &Path, is_dir: bool) -> bool {
        self.tabs.borrow().iter().any(|tab| {
            tab.pending_open.borrow().as_deref().is_some_and(|pending| {
                if is_dir {
                    pending.starts_with(canonical)
                } else {
                    pending == canonical
                }
            })
        })
    }
}
