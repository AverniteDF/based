//! Apply Behavior preferences and remember the layout of a completed session.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use sourceview5::prelude::*;

use crate::core::MAX_OPEN_BYTES;
use crate::core::behavior::Behavior;
use crate::core::indent::IndentStyle;
use crate::core::session_layout::{SessionLayout, SessionTab, SidebarLayout, TabViewState};
use crate::ui::toast::ToastKind;

use super::tab::{ShellKind, TabEntryRef, next_tab_id};
use super::{AppWindow, DocumentTab};

pub(super) struct QuittingSession {
    tabs: Vec<(u64, Option<SessionTab>)>,
    active_id: Option<u64>,
    sidebar: Option<SidebarLayout>,
}

fn tab_identity(tab: &DocumentTab) -> Option<SessionTab> {
    let view = TabViewState {
        read_only: tab.flags.read_only.get(),
        word_wrap: tab.word_wrap.get(),
        markdown_preview: tab.markdown_active(),
    };
    if let Some(compare) = tab.compare.borrow().as_ref() {
        let folder_view = compare
            .folder_page
            .borrow()
            .as_ref()
            .map(|p| p.view_state());
        Some(SessionTab::Compare {
            left: compare.left.borrow().clone(),
            right: compare.right.borrow().clone(),
            folder_view,
        })
    } else if let Some(pad) = tab.scratchpad.get() {
        Some(SessionTab::Scratchpad {
            pad,
            view: TabViewState {
                markdown_preview: false,
                ..view
            },
        })
    } else {
        tab.canonical_path()
            .map(|path| SessionTab::File { path, view })
    }
}

impl AppWindow {
    pub(super) fn record_recent_path(&self, path: &Path) {
        if self.behavior.borrow().clone().remember_recent {
            self.recent.record(path);
        }
    }

    pub(super) fn recent_entries(&self) -> Vec<PathBuf> {
        if self.behavior.borrow().clone().remember_recent {
            self.recent.pruned_entries()
        } else {
            Vec::new()
        }
    }

    pub(super) fn remove_recent_path(&self, path: &Path) {
        if self.behavior.borrow().clone().remember_recent {
            self.recent.remove(path);
        }
    }

    pub(super) fn apply_behavior(self: &Rc<Self>, settings: Behavior) -> std::io::Result<()> {
        let previous = self.behavior.replace(settings.clone());
        if previous.spell_check_language != settings.spell_check_language {
            self.spelling
                .borrow_mut()
                .set_language(settings.spell_check_language.clone());
        }
        let mut clear_error = None;
        if previous.remember_recent != settings.remember_recent {
            if !settings.remember_recent {
                if let Err(err) = self.recent.clear() {
                    clear_error = Some(err);
                }
                if let Err(err) = self.explorer.clear_recent_folders() {
                    clear_error.get_or_insert(err);
                }
                if let Err(err) = self.recent_comparisons.clear() {
                    clear_error.get_or_insert(err);
                }
            }
            self.explorer
                .set_recent_folders_enabled(settings.remember_recent);
        }
        for tab in self.tabs.borrow().iter() {
            if previous.indentation_character != settings.indentation_character {
                tab.editor_view.set_insert_spaces_instead_of_tabs(
                    settings.indentation_character == IndentStyle::Spaces,
                );
            }
            if previous.auto_indentation != settings.auto_indentation {
                tab.editor_view.set_auto_indent(settings.auto_indentation);
            }
            if previous.tab_width != settings.tab_width {
                tab.editor_view.set_tab_width(settings.tab_width);
                if let Some(diff) = tab.diff_page() {
                    diff.set_tab_width(settings.tab_width);
                }
            }
            if previous.scratchpad_autosave != settings.scratchpad_autosave
                && tab.scratchpad.get().is_some()
                && tab.flags.dirty.get()
            {
                self.schedule_scratchpad_save(tab);
            }
        }
        if previous.sort_tabs_alphabetically != settings.sort_tabs_alphabetically {
            self.sync_tab_reorder_shortcuts();
            if settings.sort_tabs_alphabetically {
                self.sort_tabs_if_enabled();
            }
        }
        if let Some(dir) = &self.behavior_dir {
            settings.save(&dir.join("behavior"))?;
        }
        if let Some(err) = clear_error {
            return Err(std::io::Error::new(
                err.kind(),
                format!("could not clear recent history: {err}"),
            ));
        }
        Ok(())
    }

    /// Validate a saved session entry cheaply (metadata and workspace
    /// reservation only — never reading document contents) and insert a
    /// dormant shell.
    fn restore_session_shell(&self, identity: SessionTab) -> Option<adw::TabPage> {
        match identity {
            SessionTab::File { path, view } => {
                let canonical = fs::canonicalize(&path).ok()?;
                let meta = fs::metadata(&canonical).ok()?;
                if !meta.is_file() || meta.len() > MAX_OPEN_BYTES {
                    return None;
                }
                if self.is_scratchpad_storage(&canonical) {
                    return None;
                }
                let id = next_tab_id();
                self.workspace
                    .borrow_mut()
                    .try_insert_with_path(id, canonical.clone())
                    .ok()?;
                let shell = self.insert_shell(id, ShellKind::File { canonical, view });
                Some(shell.page.clone())
            }
            SessionTab::Scratchpad { pad, view } => {
                if self
                    .tabs
                    .borrow()
                    .iter()
                    .any(|t| t.scratchpad.get() == Some(pad))
                    || self.shell_for_scratchpad(pad).is_some()
                {
                    return None;
                }
                let id = next_tab_id();
                self.workspace.borrow_mut().insert(id, None);
                let shell = self.insert_shell(
                    id,
                    ShellKind::Scratchpad {
                        pad,
                        view: TabViewState {
                            markdown_preview: false,
                            ..view
                        },
                    },
                );
                Some(shell.page.clone())
            }
            SessionTab::Compare {
                left,
                right,
                folder_view,
            } => {
                let left_canonical = fs::canonicalize(&left).ok()?;
                let right_canonical = fs::canonicalize(&right).ok()?;
                if left_canonical == right_canonical {
                    return None;
                }
                let left_meta = fs::metadata(&left_canonical).ok()?;
                let right_meta = fs::metadata(&right_canonical).ok()?;
                let kind = if left_meta.is_dir() && right_meta.is_dir() {
                    ShellKind::CompareFolder {
                        left: left_canonical.clone(),
                        right: right_canonical.clone(),
                        folder_view: folder_view.unwrap_or_default(),
                    }
                } else if left_meta.is_file() && right_meta.is_file() {
                    if left_meta.len() > MAX_OPEN_BYTES || right_meta.len() > MAX_OPEN_BYTES {
                        return None;
                    }
                    ShellKind::CompareFile {
                        left: left_canonical.clone(),
                        right: right_canonical.clone(),
                    }
                } else {
                    return None;
                };
                let id = next_tab_id();
                self.workspace
                    .borrow_mut()
                    .try_insert_with_pair(id, left_canonical, right_canonical)
                    .ok()?;
                let shell = self.insert_shell(id, kind);
                Some(shell.page.clone())
            }
        }
    }

    pub(super) fn restore_session(self: &Rc<Self>, explicit_folder: bool) {
        let settings = self.behavior.borrow().clone();
        let Some(dir) = &self.behavior_dir else {
            return;
        };
        if !settings.remember_session {
            return;
        }
        let layout = match SessionLayout::load(&dir.join("session")) {
            Ok(layout) => layout,
            Err(err) => {
                self.toast(
                    ToastKind::Warning,
                    &format!("Could not restore the previous session: {err}"),
                );
                return;
            }
        };

        let initial_empty = if self.tab_view.n_pages() == 1 {
            self.try_active_tab().filter(|t| t.is_empty_untitled())
        } else {
            None
        };

        let mut skipped = 0;
        let mut first = None;
        let mut active = None;
        self.restoring_session.set(true);
        self.suppress_auto_materialize.set(true);
        for (index, identity) in layout.tabs.into_iter().enumerate() {
            if let Some(page) = self.restore_session_shell(identity) {
                first.get_or_insert_with(|| page.clone());
                if layout.active == Some(index) {
                    active = Some(page);
                }
            } else {
                skipped += 1;
            }
        }
        if first.is_some()
            && let Some(empty) = initial_empty
        {
            self.close_page_immediately(empty.page());
        }
        self.sort_tabs_if_enabled();
        if let Some(page) = active.or(first) {
            self.tab_view.set_selected_page(&page);
        }
        self.suppress_auto_materialize.set(false);
        self.restoring_session.set(false);
        self.reset_tab_history_to_active();
        if let Some(sidebar) = layout.sidebar {
            self.paned.set_position(sidebar.width);
            if !explicit_folder {
                if self
                    .explorer
                    .restore_folder(&sidebar.folder, sidebar.visible)
                    .is_ok()
                {
                    self.set_explorer_visible(sidebar.visible);
                } else {
                    skipped += 1;
                }
            }
        }
        if skipped > 0 {
            let noun = if skipped == 1 { "item" } else { "items" };
            self.toast(
                ToastKind::Warning,
                &format!("Could not restore {skipped} {noun} from the previous session"),
            );
        }
    }

    // Quit prompts can select and detach tabs. Capture order and selection
    // before those prompts and update identities as tabs are detached.
    pub(super) fn capture_quitting_session(&self) {
        if self.behavior_dir.is_none() {
            return;
        }
        let settings = self.behavior.borrow().clone();
        let tabs = if settings.remember_session {
            self.ordered_tab_entries()
                .iter()
                .map(|entry| match entry {
                    TabEntryRef::Live(tab) => (tab.id, tab_identity(tab)),
                    TabEntryRef::Shell(shell) => (shell.id, Some(shell.session_tab())),
                })
                .collect()
        } else {
            Vec::new()
        };
        let sidebar = if settings.remember_session {
            self.explorer.root_folder().map(|folder| SidebarLayout {
                folder,
                visible: self.explorer.root.is_visible(),
                width: self.paned.position().max(1),
            })
        } else {
            None
        };
        *self.quitting_session.borrow_mut() = Some(QuittingSession {
            tabs,
            active_id: self.active_tab_entry_id(),
            sidebar,
        });
    }

    pub(super) fn remember_detached_tab(&self, tab: &DocumentTab) {
        if let Some(session) = self.quitting_session.borrow_mut().as_mut()
            && let Some((_, identity)) = session.tabs.iter_mut().find(|(id, _)| *id == tab.id)
        {
            *identity = tab_identity(tab);
        }
    }

    pub(super) fn save_quitting_session(&self) {
        let Some(dir) = &self.behavior_dir else {
            return;
        };
        let Some(session) = self.quitting_session.borrow_mut().take() else {
            return;
        };
        let mut layout = SessionLayout {
            sidebar: session.sidebar,
            ..SessionLayout::default()
        };
        for (id, identity) in session.tabs {
            if let Some(identity) = identity {
                if session.active_id == Some(id) {
                    layout.active = Some(layout.tabs.len());
                }
                layout.tabs.push(identity);
            }
        }
        if let Err(err) = layout.save(&dir.join("session")) {
            eprintln!("Could not remember the session: {err}");
        }
    }
}
