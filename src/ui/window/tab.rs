//! Per-tab document state and widgets.
//!
//! Each open document lives in a `DocumentTab` owned by the single `AppWindow`.
//! Its `gtk::Stack` starts with only the `"editor"` page; the `"diff"` page
//! (`DiffPage`) is instantiated lazily the first time that tab enters Diff Mode.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use adw::prelude::*;
use gtk::{gio, glib};
use sourceview5::prelude::*;

use crate::core::document::Document;
use crate::core::edit_history::HistoryPool;
use crate::core::scratchpads::Scratchpad;
use crate::core::session::DiffSession;
use crate::core::snapshot_store::SnapshotStore;
use crate::ui::diff_page::DiffPage;
use crate::ui::gutter_selection;
use crate::ui::status_bar::{EditMode, StatusBar};
use crate::ui::theme;

use super::{flags, history, menus, search, status};

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

fn next_tab_id() -> u64 {
    NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed)
}

/// Baseline text of the tab's document, cached so buffer changes can compare
/// against it without reading the snapshot file. `key` is the snapshot path
/// and its modification time; `None` means there is no readable baseline.
/// `unreadable` is true when a baseline file exists on disk but failed to read,
/// so the Review button stays enabled and clicking it surfaces the read error.
#[derive(Default)]
pub(super) struct BaselineCache {
    pub(super) key: Option<(PathBuf, Option<SystemTime>)>,
    pub(super) text: String,
    pub(super) unreadable: bool,
}

pub(super) struct DocumentTab {
    pub(super) id: u64,
    page: OnceCell<adw::TabPage>,
    pub(super) stack: gtk::Stack,
    pub(super) editor_view: sourceview5::View,
    pub(super) editor_buffer: sourceview5::Buffer,
    /// Keeps the editor view's child observer alive so the lazily created
    /// context-menu popover can be hooked for focus restoration.
    pub(super) editor_children: gio::ListModel,
    /// True once the editor's context-menu popover has been hooked.
    pub(super) context_menu_hooked: Cell<bool>,
    pub(super) status: StatusBar,
    pub(super) status_state: status::StatusState,
    pub(super) search_bar: gtk::SearchBar,
    pub(super) search_entry: gtk::SearchEntry,
    pub(super) search_controls: search::SearchControls,
    pub(super) word_wrap: Cell<bool>,
    pub(super) doc: RefCell<Document>,
    pub(super) scratchpad: Cell<Option<Scratchpad>>,
    pub(super) scratchpad_save_timer: RefCell<Option<glib::SourceId>>,
    pub(super) scratchpad_save_failed: Cell<bool>,
    /// Optional display/suggested name for an untitled document (e.g., timestamped
    /// script output). Cleared when a real file is loaded or saved.
    pub(super) untitled_name: RefCell<Option<String>>,
    /// Canonical path reserved while the asynchronous Convert Tabs prompt is
    /// open, before the document itself is loaded into `doc`.
    pub(super) pending_open: RefCell<Option<PathBuf>>,
    /// Cached baseline text of this tab's document.
    pub(super) baseline: RefCell<BaselineCache>,
    /// Whether the editor text currently differs from that baseline.
    pub(super) baseline_differs: Cell<bool>,
    /// Dirty, read-only, external-change and loading flags.
    pub(super) flags: flags::DocumentFlags,
    pub(super) history: history::EditorHistory,
    /// Lazily instantiated Diff Mode view for this tab.
    pub(super) diff: RefCell<Option<Rc<DiffPage>>>,
    pub(super) diff_state: RefCell<Option<DiffSession>>,
    pub(super) last_copy_view: glib::WeakRef<sourceview5::View>,
}

impl DocumentTab {
    pub(super) fn new(pool: Rc<RefCell<HistoryPool>>) -> Rc<Self> {
        let editor_buffer = make_editor_buffer();
        let editor_view = history::editor_view(&editor_buffer);
        theme::apply_content_view(&editor_view);
        editor_view.set_monospace(true);
        editor_view.set_show_line_numbers(true);
        gutter_selection::install_line_selection(&editor_view);
        editor_view.set_highlight_current_line(true);
        editor_view.set_auto_indent(true);
        // No-tab policy: the Tab key is handled by `press_tab`. The tab width
        // only matters for displaying read-only files that still hold tabs.
        editor_view.set_insert_spaces_instead_of_tabs(true);
        editor_view.set_indent_on_tab(false);
        editor_view.set_tab_width(4);
        editor_view.set_wrap_mode(gtk::WrapMode::WordChar);
        editor_view.set_extra_menu(Some(&menus::build_context_menu()));
        editor_view.set_left_margin(8);
        editor_view.set_top_margin(6);
        editor_view.set_bottom_margin(6);

        let editor_children = editor_view.observe_children();

        let editor_scroller = gtk::ScrolledWindow::new();
        editor_scroller.set_child(Some(&editor_view));
        editor_scroller.set_hexpand(true);
        editor_scroller.set_vexpand(true);
        editor_scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let status = StatusBar::editor();
        status.set_ending_menu(&menus::build_eol_menu());
        status.set_mode_menu(&menus::build_mode_menu());
        status.set_baseline_diff_action("win.enter-diff");
        status.set_dot_actions(
            "win.find-next-trailing-whitespace",
            "win.find-next-non-empty-blank-line",
        );

        let (search_bar, search_entry, search_controls) = search::build_search_bar(&editor_buffer);

        let editor_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        editor_page.append(&search_bar);
        editor_page.append(&editor_scroller);
        editor_page.append(&status.root);
        editor_page.set_hexpand(true);
        editor_page.set_vexpand(true);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.add_named(&editor_page, Some("editor"));
        stack.set_visible_child_name("editor");
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let last_copy_view = glib::WeakRef::new();
        last_copy_view.set(Some(&editor_view));

        Rc::new(Self {
            id: next_tab_id(),
            page: OnceCell::new(),
            stack,
            editor_view,
            editor_buffer,
            editor_children,
            context_menu_hooked: Cell::new(false),
            status,
            status_state: status::StatusState::default(),
            search_bar,
            search_entry,
            search_controls,
            word_wrap: Cell::new(true),
            doc: RefCell::new(Document::new()),
            untitled_name: RefCell::new(None),
            pending_open: RefCell::new(None),
            scratchpad: Cell::new(None),
            scratchpad_save_timer: RefCell::new(None),
            scratchpad_save_failed: Cell::new(false),
            baseline: RefCell::new(BaselineCache::default()),
            baseline_differs: Cell::new(false),
            flags: flags::DocumentFlags::default(),
            history: history::EditorHistory::new(pool),
            diff: RefCell::new(None),
            diff_state: RefCell::new(None),
            last_copy_view,
        })
    }

    pub(super) fn set_page(&self, page: adw::TabPage) {
        let _ = self.page.set(page);
    }

    pub(super) fn page(&self) -> &adw::TabPage {
        self.page
            .get()
            .expect("DocumentTab::set_page called on tab creation")
    }

    pub(super) fn diff_active(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("diff")
    }

    pub(super) fn diff_page(&self) -> Option<Rc<DiffPage>> {
        self.diff.borrow().clone()
    }

    pub(super) fn buffer_text(&self) -> glib::GString {
        let start = self.editor_buffer.start_iter();
        let end = self.editor_buffer.end_iter();
        self.editor_buffer.text(&start, &end, true)
    }

    pub(super) fn current_text(&self) -> String {
        self.buffer_text().as_str().to_owned()
    }

    pub(super) fn path_for_snapshot(&self) -> Option<PathBuf> {
        self.doc.borrow().path().map(Path::to_path_buf)
    }

    /// True when this tab owns `canonical`, either as its loaded document
    /// or as a path reserved for a pending Convert Tabs prompt.
    pub(super) fn owns_open_path(&self, canonical: &Path) -> bool {
        self.doc.borrow().path() == Some(canonical)
            || self.pending_open.borrow().as_deref() == Some(canonical)
    }

    /// True when this tab holds an untouched, empty, untitled document outside
    /// Diff Mode and can be reused directly for an opened file or script output.
    pub(super) fn is_empty_untitled(&self) -> bool {
        self.scratchpad.get().is_none()
            && self.doc.borrow().path().is_none()
            && self.untitled_name.borrow().is_none()
            && self.pending_open.borrow().is_none()
            && self.editor_buffer.char_count() == 0
            && !self.flags.dirty.get()
            && !self.flags.read_only.get()
            && !self.diff_active()
    }

    pub(super) fn display_name(&self) -> String {
        if let Some(pad) = self.scratchpad.get() {
            return pad.name().to_string();
        }
        self.doc
            .borrow()
            .path()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .or_else(|| self.untitled_name.borrow().clone())
            .unwrap_or_else(|| "Untitled".to_string())
    }

    /// Sync the `adw::TabPage` title (including change indicators) and tooltip.
    pub(super) fn update_tab_page(&self) {
        let Some(page) = self.page.get() else {
            return;
        };
        if self.scratchpad.get().is_some() {
            page.set_title("");
            page.set_tooltip("");
            return;
        }
        let name = self.display_name();
        let prefix = match (self.has_accepted_diff(), self.flags.dirty.get()) {
            (true, true) => "▲ ●  ",
            (true, false) => "▲  ",
            (false, true) => "●  ",
            (false, false) => "",
        };
        let read_only = if self.flags.read_only.get() {
            " (Read-Only)"
        } else {
            ""
        };
        page.set_title(&format!("{prefix}{name}{read_only}"));
        let tooltip = self
            .doc
            .borrow()
            .path()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        page.set_tooltip(&tooltip);
    }

    /// Update `baseline_differs` and sync the document status bar's yellow ▲
    /// indicator. Returns whether the state changed.
    pub(super) fn set_baseline_differs(&self, differs: bool) -> bool {
        let changed = self.baseline_differs.replace(differs) != differs;
        self.status.set_baseline_diff(differs);
        changed
    }

    /// Recompute `baseline_differs` for this tab and sync its status bar
    /// indicator.
    pub(super) fn refresh_baseline_differs(&self, store: &SnapshotStore) -> bool {
        self.refresh_baseline_cache(store);
        let has_baseline = self.baseline_exists(store);
        let differs = has_baseline
            && self.status_state.measure(
                || self.buffer_text(),
                |text, _| self.baseline_differs_from(text),
            );
        self.set_baseline_differs(differs);
        differs
    }

    pub(super) fn edit_mode(&self) -> EditMode {
        if self.flags.read_only.get() {
            EditMode::ReadOnly
        } else if self.editor_view.overwrites() {
            EditMode::Overwrite
        } else {
            EditMode::Insert
        }
    }

    /// Character offsets (start <= end) of a non-empty selection.
    pub(super) fn selection_offsets(&self) -> Option<(usize, usize)> {
        let (start, end) = self.editor_buffer.selection_bounds()?;
        Some((start.offset().max(0) as usize, end.offset().max(0) as usize))
    }

    pub(super) fn is_inspecting(&self) -> bool {
        self.diff_state
            .borrow()
            .as_ref()
            .is_some_and(DiffSession::is_inspecting)
    }

    pub(super) fn has_accepted_diff(&self) -> bool {
        self.diff_state
            .borrow()
            .as_ref()
            .is_some_and(DiffSession::baseline_changed)
    }

    pub(super) fn is_clean_saved_tab(&self) -> bool {
        !self.flags.dirty.get() && self.doc.borrow().path().is_some()
    }

    pub(super) fn can_close_as_saved_tab(&self) -> bool {
        self.is_clean_saved_tab() && !self.has_accepted_diff()
    }

    /// Forget the cached baseline so the next update reads the snapshot again.
    pub(super) fn invalidate_baseline_cache(&self) {
        let mut cache = self.baseline.borrow_mut();
        cache.key = None;
        cache.text.clear();
        cache.unreadable = false;
    }

    /// Reload the cached baseline when this tab's snapshot path or modification
    /// time changed.
    pub(super) fn refresh_baseline_cache(&self, store: &SnapshotStore) {
        let path = self.doc.borrow().path().map(Path::to_path_buf);
        let key = path.as_ref().and_then(|path| {
            let snapshot = store.snapshot_path_for_canonical(path);
            let metadata = std::fs::metadata(&snapshot).ok()?;
            metadata
                .is_file()
                .then(|| (snapshot, metadata.modified().ok()))
        });

        let mut cache = self.baseline.borrow_mut();
        if cache.key == key && !cache.unreadable {
            return;
        }
        let loaded = path.as_ref().map(|path| store.read_for_canonical(path));
        match loaded {
            Some(Ok(Some(text))) => {
                cache.key = key;
                cache.text = text;
                cache.unreadable = false;
            }
            Some(Err(_)) => {
                cache.key = None;
                cache.text.clear();
                cache.unreadable = true;
            }
            Some(Ok(None)) | None => {
                cache.key = None;
                cache.text.clear();
                cache.unreadable = false;
            }
        }
    }

    /// True when a readable baseline is cached and `text` differs from it, or
    /// when an existing baseline could not be read.
    pub(super) fn baseline_differs_from(&self, text: &str) -> bool {
        let cache = self.baseline.borrow();
        cache.unreadable || (cache.key.is_some() && cache.text != text)
    }

    pub(super) fn baseline_exists(&self, store: &SnapshotStore) -> bool {
        self.doc
            .borrow()
            .path()
            .is_some_and(|path| store.has_for_canonical(path))
    }

    /// Replace the whole buffer without marking the document dirty.
    pub(super) fn set_editor_text(&self, text: &str) {
        self.history.clear(self.id);
        self.flags.with_programmatic_load(|| {
            self.editor_buffer.set_text(text);
        });
        self.sync_editor_history_actions();
    }

    /// Place the cursor and scroll position at the start of the buffer.
    pub(super) fn reset_cursor_to_top(&self) {
        let mut start = self.editor_buffer.start_iter();
        self.editor_buffer.place_cursor(&start);
        self.editor_view
            .scroll_to_iter(&mut start, 0.0, true, 0.0, 0.0);
    }
}

impl Drop for DocumentTab {
    fn drop(&mut self) {
        self.history.clear(self.id);
    }
}

fn make_editor_buffer() -> sourceview5::Buffer {
    // Based renders every document as plain text: no language is attached.
    let buffer = sourceview5::Buffer::new(None);
    buffer.set_enable_undo(false);
    buffer.set_highlight_syntax(false);
    theme::apply_scheme(&buffer);
    buffer
}
