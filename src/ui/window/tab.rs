//! Per-tab document state and widgets.
//!
//! Each open document lives in a `DocumentTab` owned by the single `AppWindow`.
//! Its `gtk::Stack` starts with only the `"editor"` page; the `"diff"` page
//! (`DiffPage`) is instantiated lazily the first time that tab enters Diff Mode.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use adw::prelude::*;
use gtk::{gio, glib};
use sourceview5::prelude::*;

use crate::core::MAX_OPEN_BYTES;
use crate::core::baseline_store::BaselineStore;
use crate::core::behavior::Behavior;
use crate::core::document::Document;
use crate::core::edit_history::HistoryPool;
use crate::core::folder_compare::{CompareTree, RowSideActions};
use crate::core::indent::IndentStyle;
use crate::core::process_stream;
use crate::core::review_target::ReviewTarget;
use crate::core::scratchpads::Scratchpad;
use crate::core::scripts::CancelHandle;
use crate::core::session::DiffSession;
use crate::core::session_layout::{FolderCompareViewState, SessionTab, TabViewState};
use crate::core::textstats;
use crate::ui::diff_page::DiffPage;
use crate::ui::folder_compare_page::FolderComparePage;
use crate::ui::folder_compare_summary::FolderCompareSummaryPage;
use crate::ui::gutter_selection;
use crate::ui::line_numbers::LineNumberRenderer;
use crate::ui::markdown_page::MarkdownPage;
use crate::ui::run_script_dialog::StreamingScriptLaunch;
use crate::ui::status_bar::{EditMode, PROCESS_LOG_ICON_NAME, ProcessLogSeverity, StatusBar};
use crate::ui::theme;

use super::{AppWindow, flags, history, menus, search, status};

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_tab_id() -> u64 {
    NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed)
}

/// Source identity and saved view state for a dormant restored tab shell.
#[derive(Clone, Debug)]
pub(super) enum ShellKind {
    File {
        canonical: PathBuf,
        view: TabViewState,
    },
    Scratchpad {
        pad: Scratchpad,
        view: TabViewState,
    },
    CompareFile {
        left: PathBuf,
        right: PathBuf,
    },
    CompareFolder {
        left: PathBuf,
        right: PathBuf,
        folder_view: FolderCompareViewState,
    },
}

pub(super) fn compare_pair_display_name(left: &Path, right: &Path) -> String {
    let left_name = left
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| left.display().to_string());
    let right_name = right
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| right.display().to_string());
    format!("{left_name} | {right_name}")
}

fn compare_pair_tooltip(left: &Path, right: &Path) -> String {
    format!("{}\n{}", left.display(), right.display())
}

/// A dormant restored tab whose editor or comparison page has not been built
/// yet. It owns only an empty placeholder container (`host`) inside its
/// `adw::TabPage`, plus enough identity and view metadata to sort, render tab
/// chrome, enforce workspace uniqueness, and save the session without reading
/// document contents.
pub(super) struct TabShell {
    pub(super) id: u64,
    pub(super) page: adw::TabPage,
    pub(super) host: gtk::Box,
    pub(super) kind: RefCell<ShellKind>,
}

impl TabShell {
    pub(super) fn canonical_path(&self) -> Option<PathBuf> {
        match &*self.kind.borrow() {
            ShellKind::File { canonical, .. } => Some(canonical.clone()),
            _ => None,
        }
    }

    pub(super) fn scratchpad(&self) -> Option<Scratchpad> {
        match &*self.kind.borrow() {
            ShellKind::Scratchpad { pad, .. } => Some(*pad),
            _ => None,
        }
    }

    pub(super) fn is_clean_saved_tab(&self) -> bool {
        matches!(*self.kind.borrow(), ShellKind::File { .. })
    }

    pub(super) fn is_read_only_file(&self) -> bool {
        matches!(
            *self.kind.borrow(),
            ShellKind::File {
                view: TabViewState {
                    read_only: true,
                    ..
                },
                ..
            }
        )
    }

    pub(super) fn display_name(&self) -> String {
        match &*self.kind.borrow() {
            ShellKind::File { canonical, .. } => canonical
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled".to_string()),
            ShellKind::Scratchpad { pad, .. } => pad.name().to_string(),
            ShellKind::CompareFile { left, right }
            | ShellKind::CompareFolder { left, right, .. } => {
                compare_pair_display_name(left, right)
            }
        }
    }

    pub(super) fn sort_key(&self) -> TabSortKey {
        match &*self.kind.borrow() {
            ShellKind::File { canonical, .. } => TabSortKey::for_path(canonical, self.id),
            ShellKind::Scratchpad { pad, .. } => TabSortKey::Scratchpad(*pad),
            ShellKind::CompareFile { left, right }
            | ShellKind::CompareFolder { left, right, .. } => {
                TabSortKey::for_name(&compare_pair_display_name(left, right), self.id)
            }
        }
    }

    pub(super) fn session_tab(&self) -> SessionTab {
        match &*self.kind.borrow() {
            ShellKind::File { canonical, view } => SessionTab::File {
                path: canonical.clone(),
                view: *view,
            },
            ShellKind::Scratchpad { pad, view } => SessionTab::Scratchpad {
                pad: *pad,
                view: TabViewState {
                    markdown_preview: false,
                    ..*view
                },
            },
            ShellKind::CompareFile { left, right } => SessionTab::Compare {
                left: left.clone(),
                right: right.clone(),
                folder_view: None,
            },
            ShellKind::CompareFolder {
                left,
                right,
                folder_view,
            } => SessionTab::Compare {
                left: left.clone(),
                right: right.clone(),
                folder_view: Some(*folder_view),
            },
        }
    }

    /// Update the dormant tab's `adw::TabPage` title, icon, and tooltip to
    /// match what its materialized `DocumentTab` would show.
    pub(super) fn apply_tab_page(&self) {
        match &*self.kind.borrow() {
            ShellKind::File { canonical, view } => {
                if view.read_only {
                    self.page
                        .set_icon(Some(&gio::ThemedIcon::new(READ_ONLY_ICON_NAME)));
                } else {
                    self.page.set_icon(None::<&gio::Icon>);
                }
                let name = canonical
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Untitled".to_string());
                self.page.set_title(&name);
                self.page.set_tooltip(&canonical.display().to_string());
            }
            ShellKind::Scratchpad { pad, .. } => {
                self.page.set_icon(Some(&super::swatch_icon(*pad)));
                self.page.set_title("");
                self.page.set_tooltip("");
            }
            ShellKind::CompareFile { left, right } => {
                self.page
                    .set_icon(Some(&gio::ThemedIcon::new("text-x-generic-symbolic")));
                self.page
                    .set_title(&format!("⇄  {}", compare_pair_display_name(left, right)));
                self.page.set_tooltip(&compare_pair_tooltip(left, right));
            }
            ShellKind::CompareFolder { left, right, .. } => {
                self.page
                    .set_icon(Some(&gio::ThemedIcon::new("folder-symbolic")));
                self.page.set_title(&compare_pair_display_name(left, right));
                self.page.set_tooltip(&compare_pair_tooltip(left, right));
            }
        }
    }

    /// Retarget a dormant file shell after a sidebar move/rename without
    /// materializing it.
    pub(super) fn retarget_file_path(&self, new_canonical: PathBuf) {
        if let ShellKind::File { canonical, .. } = &mut *self.kind.borrow_mut() {
            *canonical = new_canonical;
        }
        self.apply_tab_page();
    }
}

/// Uniform handle to either a live [`DocumentTab`] or a dormant [`TabShell`]
/// for tab-strip operations that must not materialize unrelated tabs.
#[derive(Clone)]
pub(super) enum TabEntryRef {
    Live(Rc<DocumentTab>),
    Shell(Rc<TabShell>),
}

impl TabEntryRef {
    pub(super) fn id(&self) -> u64 {
        match self {
            Self::Live(tab) => tab.id,
            Self::Shell(shell) => shell.id,
        }
    }

    pub(super) fn page(&self) -> &adw::TabPage {
        match self {
            Self::Live(tab) => tab.page(),
            Self::Shell(shell) => &shell.page,
        }
    }

    pub(super) fn canonical_path(&self) -> Option<PathBuf> {
        match self {
            Self::Live(tab) => tab.canonical_path(),
            Self::Shell(shell) => shell.canonical_path(),
        }
    }

    pub(super) fn scratchpad(&self) -> Option<Scratchpad> {
        match self {
            Self::Live(tab) => tab.scratchpad.get(),
            Self::Shell(shell) => shell.scratchpad(),
        }
    }

    pub(super) fn display_name(&self) -> String {
        match self {
            Self::Live(tab) => tab.display_name(),
            Self::Shell(shell) => shell.display_name(),
        }
    }

    pub(super) fn sort_key(&self) -> TabSortKey {
        match self {
            Self::Live(tab) => tab.sort_key(),
            Self::Shell(shell) => shell.sort_key(),
        }
    }

    pub(super) fn is_clean_saved_tab(&self) -> bool {
        match self {
            Self::Live(tab) => tab.is_clean_saved_tab(),
            Self::Shell(shell) => shell.is_clean_saved_tab(),
        }
    }

    pub(super) fn can_close_as_saved_tab(&self) -> bool {
        match self {
            Self::Live(tab) => tab.can_close_as_saved_tab(),
            Self::Shell(shell) => shell.is_clean_saved_tab(),
        }
    }

    pub(super) fn has_accepted_diff(&self) -> bool {
        match self {
            Self::Live(tab) => tab.has_accepted_diff(),
            Self::Shell(_) => false,
        }
    }
}

/// Symbolic padlock shown for a read-only document in its tab and in the
/// header bar. Process tabs show their play/log/gear icon instead (see
/// `DocumentTab::tab_icon_name`); scratchpads keep their colour swatch in
/// the tab but use this in the header bar when read-only.
pub(super) const READ_ONLY_ICON_NAME: &str = "system-lock-screen-symbolic";

/// Top and end insets shared by the F12 **Spelling** popover and the
/// Alt-revealed Back/Forward overlay so their top-right corners line up; the
/// active tab's vertical scrollbar is kept thin while either is showing.
pub(super) const EDITOR_TOP_INSET: i32 = 8;
pub(super) const EDITOR_END_INSET: i32 = 11;
const SEARCH_BAR_FALLBACK_HEIGHT: i32 = 42;

/// Vertical offset from the top of a tab's editing area for transient
/// top-right controls (the F12 **Spelling** popover and the Alt-revealed
/// Back/Forward overlay), clearing the Find/Replace search bar while it is
/// open.
pub(super) fn editor_top_offset(search_bar: &gtk::SearchBar) -> i32 {
    if !search_bar.is_search_mode() {
        return 0;
    }
    let height = search_bar.height();
    if height > 0 {
        height
    } else {
        SEARCH_BAR_FALLBACK_HEIGHT
    }
}

/// Baseline text of the tab's document, cached so buffer changes can compare
/// against it without reading the baseline file. `key` is the baseline path
/// and its modification time; `None` means there is no readable baseline.
/// `unreadable` is true when a baseline file exists on disk but failed to read,
/// so the Review button stays enabled and clicking it surfaces the read error.
#[derive(Default)]
pub(super) struct BaselineCache {
    pub(super) key: Option<(PathBuf, Option<SystemTime>)>,
    pub(super) text: String,
    pub(super) unreadable: bool,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TabSortKey {
    Scratchpad(Scratchpad),
    Named {
        folded_name: String,
        folded_path: String,
        name: String,
        path: String,
        id: u64,
    },
    Untitled(u64),
}

impl TabSortKey {
    pub(super) fn for_path(path: &Path, id: u64) -> Self {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_string());
        let path_str = path.to_string_lossy().into_owned();
        Self::Named {
            folded_name: glib::casefold(&name).into(),
            folded_path: glib::casefold(&path_str).into(),
            name,
            path: path_str,
            id,
        }
    }

    pub(super) fn for_name(name: &str, id: u64) -> Self {
        Self::Named {
            folded_name: glib::casefold(name).into(),
            folded_path: String::new(),
            name: name.to_owned(),
            path: String::new(),
            id,
        }
    }
}

/// Visual style for text appended to a process output tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProcessTextStyle {
    Stdout,
    Stderr,
    Status,
}

const TAG_PROCESS_STDERR: &str = "based-process-stderr";
const TAG_PROCESS_STATUS: &str = "based-process-status";

/// Lazily instantiated strictly read-only log view for an `output = stdout`
/// process tab, shown inside `editor_content_stack` when the user toggles
/// **Log**.
pub(super) struct ProcessLogView {
    pub(super) root: gtk::Box,
    pub(super) scroller: gtk::ScrolledWindow,
    pub(super) view: sourceview5::View,
    pub(super) buffer: sourceview5::Buffer,
    pub(super) search_context: sourceview5::SearchContext,
    pub(super) context_menus: OnceCell<[gtk::PopoverMenu; 2]>,
    pub(super) signals_connected: Cell<bool>,
    _line_numbers: Rc<LineNumberRenderer>,
}

impl ProcessLogView {
    fn new(search_settings: &sourceview5::SearchSettings) -> Rc<Self> {
        let buffer = make_editor_buffer();
        let search_context = sourceview5::SearchContext::new(&buffer, Some(search_settings));
        search_context.set_highlight(false);
        let view = sourceview5::View::with_buffer(&buffer);
        view.set_editable(false);
        view.set_cursor_visible(true);
        view.set_monospace(true);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        theme::apply_content_view(&view);
        install_process_output_tags(&buffer, &view);
        let line_numbers = LineNumberRenderer::install_for_editor(&view, &buffer);
        gutter_selection::install_line_selection(&view);
        view.set_highlight_current_line(theme::appearance().highlight_current_line());
        theme::apply_editor_margins(&view);
        {
            let weak_view = view.downgrade();
            theme::on_appearance(move || {
                let Some(view) = weak_view.upgrade() else {
                    return false;
                };
                theme::apply_editor_margins(&view);
                view.set_highlight_current_line(theme::appearance().highlight_current_line());
                true
            });
        }

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("based-plain-scroll");
        scroller.set_child(Some(&view));
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&scroller);
        root.set_hexpand(true);
        root.set_vexpand(true);

        Rc::new(Self {
            root,
            scroller,
            view,
            buffer,
            search_context,
            context_menus: OnceCell::new(),
            signals_connected: Cell::new(false),
            _line_numbers: line_numbers,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContextMenuMode {
    EditorSingleLine,
    EditorMultiLine,
    ProcessReadOnly,
    ProcessClearable,
}

impl ContextMenuMode {
    fn is_editor(self) -> bool {
        matches!(self, Self::EditorSingleLine | Self::EditorMultiLine)
    }
}

/// Live or finished streaming script attached to a strictly read-only output tab.
pub(super) struct ProcessTabState {
    pub(super) launch: StreamingScriptLaunch,
    pub(super) started_at: String,
    pub(super) is_stderr_view: bool,
    pub(super) running: bool,
    pub(super) has_log: bool,
    pub(super) log_severity: ProcessLogSeverity,
    pub(super) cancel: Option<CancelHandle>,
    pub(super) poll_source: Option<glib::SourceId>,
}

impl ProcessTabState {
    pub(super) fn stop_and_cleanup(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        if let Some(source) = self.poll_source.take() {
            source.remove();
        }
        self.running = false;
    }

    pub(super) fn working_dir(&self) -> Option<PathBuf> {
        self.launch.context.current_dir.clone()
    }

    pub(super) fn tooltip(&self) -> String {
        self.launch.script_path.display().to_string()
    }

    pub(super) fn script_preset_key(&self) -> Option<(PathBuf, String)> {
        self.launch
            .preset_name
            .as_ref()
            .map(|preset| (self.launch.script_path.clone(), preset.clone()))
    }
}

/// Active read-only row summary view metadata.
pub(super) struct RowViewState {
    pub(super) rel_path: PathBuf,
    pub(super) actions: RowSideActions,
}

/// Tracks an active sequential batch copy so reserved paths can be attributed
/// to the batch that owns them.
#[derive(Clone, Debug)]
pub(super) struct ActiveBatchCopy {
    pub(super) id: u64,
    pub(super) paths: Vec<PathBuf>,
}

/// Per-tab state for a Compare Files or Folder Compare tab.
pub(super) struct CompareTabState {
    pub(super) left: RefCell<PathBuf>,
    pub(super) right: RefCell<PathBuf>,
    pub(super) left_mtime: Cell<Option<SystemTime>>,
    pub(super) right_mtime: Cell<Option<SystemTime>>,
    pub(super) original_left_text: RefCell<String>,
    pub(super) review_target: RefCell<Option<ReviewTarget>>,
    pub(super) session: RefCell<Option<DiffSession>>,
    pub(super) diff_page: RefCell<Option<Rc<DiffPage>>>,
    pub(super) summary_page: RefCell<Option<Rc<FolderCompareSummaryPage>>>,
    pub(super) row_view: RefCell<Option<RowViewState>>,
    pub(super) stack: gtk::Stack,
    pub(super) folder_page: RefCell<Option<Rc<FolderComparePage>>>,
    pub(super) tree: RefCell<Option<CompareTree>>,
    pub(super) active_rel_path: RefCell<Option<PathBuf>>,
    pub(super) show_hidden: Cell<bool>,
    pub(super) scan_cancel: RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    pub(super) count_cancel: RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    pub(super) copy_in_flight: RefCell<std::collections::HashSet<PathBuf>>,
    pub(super) next_batch_id: Cell<u64>,
    pub(super) active_batch: RefCell<Option<ActiveBatchCopy>>,
    pub(super) stale_next_check: Cell<std::time::Instant>,
}

impl CompareTabState {
    pub(super) fn display_name(&self) -> String {
        let left_name = self
            .left
            .borrow()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.left.borrow().display().to_string());
        let right_name = self
            .right
            .borrow()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.right.borrow().display().to_string());
        format!("{left_name} | {right_name}")
    }

    pub(super) fn title_prefix(&self) -> &'static str {
        if self.has_accepted_diff() {
            "▲  "
        } else if self.review_active() || self.summary_active() {
            "⇄  "
        } else {
            ""
        }
    }

    pub(super) fn tooltip(&self) -> String {
        format!(
            "{}\n{}",
            self.left.borrow().display(),
            self.right.borrow().display()
        )
    }

    pub(super) fn review_active(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("review")
    }

    pub(super) fn summary_active(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("summary")
    }

    pub(super) fn is_inspecting(&self) -> bool {
        self.review_active()
            && self
                .session
                .borrow()
                .as_ref()
                .is_some_and(DiffSession::is_inspecting)
    }

    pub(super) fn has_accepted_diff(&self) -> bool {
        self.review_active()
            && self
                .session
                .borrow()
                .as_ref()
                .is_some_and(DiffSession::baseline_changed)
    }
}

pub(super) struct ContextMenuWidgets {
    pub(super) popover: gtk::PopoverMenu,
    pub(super) wrap_width_row: menus::WrapWidthRow,
}

pub(super) struct FormatMenuWidgets {
    pub(super) popover: gtk::PopoverMenu,
    pub(super) wrap_width_row: menus::WrapWidthRow,
}

pub(super) struct WrapMenuWidgets {
    pub(super) popover: gtk::PopoverMenu,
    pub(super) wrap_width_row: menus::WrapWidthRow,
}

pub(super) struct DocumentTab {
    pub(super) id: u64,
    window: OnceCell<Weak<AppWindow>>,
    page: OnceCell<adw::TabPage>,
    pub(super) stack: gtk::Stack,
    pub(super) editor_page: gtk::Box,
    pub(super) editor_content_stack: gtk::Stack,
    pub(super) editor_scroller: gtk::ScrolledWindow,
    pub(super) editor_view: sourceview5::View,
    pub(super) editor_buffer: sourceview5::Buffer,
    pub(super) process: RefCell<Option<ProcessTabState>>,
    /// Lazily instantiated read-only `Log` view for `output = stdout` tabs.
    pub(super) process_log: RefCell<Option<Rc<ProcessLogView>>>,
    pub(super) _editor_line_numbers: Rc<LineNumberRenderer>,
    lazy_popovers: Rc<RefCell<Vec<gtk::PopoverMenu>>>,
    /// Custom right-click context menu parented to `editor_page`, built on first use.
    pub(super) editor_context_menu: OnceCell<ContextMenuWidgets>,
    /// Standalone Insert menu parented to `editor_page` (`Alt+I`), built on first use.
    pub(super) editor_insert_menu: OnceCell<gtk::PopoverMenu>,
    /// Standalone Format menu parented to `editor_page` (`Alt+F`), built on first use.
    pub(super) editor_format_menu: OnceCell<FormatMenuWidgets>,
    /// Standalone Trim Whitespace menu parented to `editor_page` (`Alt+Del`), built on first use.
    pub(super) editor_trim_menu: OnceCell<gtk::PopoverMenu>,
    /// Standalone Change Case menu parented to `editor_page` (`Alt+C`), built on first use.
    pub(super) editor_change_case_menu: OnceCell<gtk::PopoverMenu>,
    /// Standalone Wrap Lines menu parented to `editor_page` (`Alt+Enter`), built on first use.
    pub(super) editor_wrap_menu: OnceCell<WrapMenuWidgets>,
    /// Standalone Sort menu parented to `editor_page` (`Alt+S`), built on first use.
    pub(super) editor_sort_menu: OnceCell<gtk::PopoverMenu>,
    /// Standalone top-right Spelling menu reused across `F12` / `Shift+F12`, built on first use.
    pub(super) editor_spelling_menu: OnceCell<gtk::PopoverMenu>,
    spelling_menu_state: RefCell<(String, Vec<String>)>,
    /// Direction of the most recent `F12` (`true`) / `Shift+F12` (`false`) step.
    pub(super) last_spell_nav_forward: Cell<bool>,
    /// Whitespace range `(start_offset, end_offset)` added by the most recent
    /// auto-indented `Enter`, erasable by an immediate plain `BackSpace`.
    pub(super) pending_auto_indent: Cell<Option<(i32, i32)>>,
    /// Set while a plain `Enter` key press is in flight so `insert-text` can
    /// record auto-inserted indentation without affecting typing or paste.
    pub(super) awaiting_auto_indent: Cell<bool>,
    pub(super) editor_context_actions: gio::SimpleActionGroup,
    context_menu_mode: Cell<ContextMenuMode>,
    /// Suggestions currently shown in the context menu's **Spelling** submenu.
    context_menu_spelling: RefCell<Vec<String>>,
    /// The trimmed selection targeted by the next spelling suggestion action.
    pub(super) spelling_target: RefCell<Option<crate::core::spelling::WordSelection>>,
    /// Shared libspelling checker driven by the Behavior language setting.
    pub(super) speller: Rc<RefCell<crate::ui::spelling::Speller>>,
    format_menu_multiline: Cell<bool>,
    pub(super) status: StatusBar,
    pub(super) status_state: status::StatusState,
    pub(super) search_bar: gtk::SearchBar,
    pub(super) search_entry: gtk::SearchEntry,
    pub(super) search_controls: search::SearchControls,
    editor_scrollbar_thin: Cell<bool>,
    pub(super) word_wrap: Cell<bool>,
    pub(super) doc: RefCell<Document>,
    pub(super) scratchpad: Cell<Option<Scratchpad>>,
    pub(super) scratchpad_save_timer: RefCell<Option<glib::SourceId>>,
    pub(super) scratchpad_save_failed: Cell<bool>,
    /// Optional display/suggested name for an untitled document (e.g., timestamped
    /// script output). Cleared when a real file is loaded or saved.
    pub(super) untitled_name: RefCell<Option<String>>,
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
    /// Lazily instantiated read-only Markdown Preview view for this tab.
    pub(super) markdown: RefCell<Option<Rc<MarkdownPage>>>,
    /// Optional Compare Files / Folder Compare state for this tab.
    pub(super) compare: RefCell<Option<Rc<CompareTabState>>>,
    /// Remote `--wait` CLI handles held open until this tab closes or resets.
    pub(super) wait_handles: RefCell<Vec<Rc<super::WaitHandle>>>,
    pub(super) last_copy_view: glib::WeakRef<sourceview5::View>,
}

impl DocumentTab {
    pub(super) fn new(
        pool: Rc<RefCell<HistoryPool>>,
        behavior: Behavior,
        speller: Rc<RefCell<crate::ui::spelling::Speller>>,
    ) -> Rc<Self> {
        Self::new_with_id(next_tab_id(), pool, behavior, speller)
    }

    pub(super) fn new_with_id(
        id: u64,
        pool: Rc<RefCell<HistoryPool>>,
        behavior: Behavior,
        speller: Rc<RefCell<crate::ui::spelling::Speller>>,
    ) -> Rc<Self> {
        let editor_buffer = make_editor_buffer();
        let editor_view = history::editor_view(&editor_buffer);
        theme::apply_content_view(&editor_view);
        install_process_output_tags(&editor_buffer, &editor_view);
        editor_view.set_monospace(true);
        let editor_line_numbers =
            LineNumberRenderer::install_for_editor(&editor_view, &editor_buffer);
        gutter_selection::install_line_selection(&editor_view);
        editor_view.set_highlight_current_line(theme::appearance().highlight_current_line());
        editor_view.set_auto_indent(behavior.auto_indentation);
        // The Tab key is handled by `press_tab_for`.
        editor_view.set_insert_spaces_instead_of_tabs(
            behavior.indentation_character == IndentStyle::Spaces,
        );
        editor_view.set_indent_on_tab(false);
        editor_view.set_tab_width(behavior.tab_width);
        editor_view.set_wrap_mode(gtk::WrapMode::WordChar);
        theme::apply_editor_margins(&editor_view);
        {
            let weak_view = editor_view.downgrade();
            theme::on_appearance(move || {
                let Some(view) = weak_view.upgrade() else {
                    return false;
                };
                theme::apply_editor_margins(&view);
                view.set_highlight_current_line(theme::appearance().highlight_current_line());
                true
            });
        }

        let editor_scroller = gtk::ScrolledWindow::new();
        editor_scroller.add_css_class("based-plain-scroll");
        editor_scroller.set_child(Some(&editor_view));
        editor_scroller.set_hexpand(true);
        editor_scroller.set_vexpand(true);
        editor_scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let status = StatusBar::editor();
        status.enable_ending_menu(menus::build_eol_menu);
        status.enable_mode_menu(menus::build_mode_menu);
        status.set_baseline_diff_action("win.enter-diff");

        let (search_bar, search_entry, search_controls) = search::build_search_bar(&editor_buffer);

        let editor_content_stack = gtk::Stack::new();
        editor_content_stack.set_transition_type(gtk::StackTransitionType::None);
        editor_content_stack.add_named(&editor_scroller, Some("editor"));
        editor_content_stack.set_visible_child_name("editor");
        editor_content_stack.set_hexpand(true);
        editor_content_stack.set_vexpand(true);

        let editor_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        editor_page.append(&search_bar);
        editor_page.append(&editor_content_stack);
        editor_page.append(&status.root);
        editor_page.set_hexpand(true);
        editor_page.set_vexpand(true);

        let editor_context_actions = gio::SimpleActionGroup::new();
        for (name, target) in [
            ("undo", "text.undo"),
            ("redo", "text.redo"),
            ("cut", "clipboard.cut"),
            ("copy", "clipboard.copy"),
            ("paste", "clipboard.paste"),
            ("delete", "selection.delete"),
            ("select-all", "selection.select-all"),
            ("insert-emoji", "misc.insert-emoji"),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let view = editor_view.downgrade();
            action.connect_activate(move |_, _| {
                if let Some(view) = view.upgrade() {
                    let _ = view.activate_action(target, None);
                }
            });
            editor_context_actions.add_action(&action);
        }

        let lazy_popovers: Rc<RefCell<Vec<gtk::PopoverMenu>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let popovers = lazy_popovers.clone();
            editor_page.connect_destroy(move |_| {
                for popover in popovers.borrow_mut().drain(..) {
                    if popover.parent().is_some() {
                        popover.unparent();
                    }
                }
            });
        }

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.add_named(&editor_page, Some("editor"));
        stack.set_visible_child_name("editor");
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let last_copy_view = glib::WeakRef::new();
        last_copy_view.set(Some(&editor_view));

        Rc::new(Self {
            id,
            window: OnceCell::new(),
            page: OnceCell::new(),
            stack,
            editor_page,
            editor_content_stack,
            editor_scroller,
            editor_view,
            editor_buffer,
            process: RefCell::new(None),
            process_log: RefCell::new(None),
            _editor_line_numbers: editor_line_numbers,
            lazy_popovers,
            editor_context_menu: OnceCell::new(),
            editor_insert_menu: OnceCell::new(),
            editor_format_menu: OnceCell::new(),
            editor_trim_menu: OnceCell::new(),
            editor_change_case_menu: OnceCell::new(),
            editor_wrap_menu: OnceCell::new(),
            editor_sort_menu: OnceCell::new(),
            editor_spelling_menu: OnceCell::new(),
            spelling_menu_state: RefCell::new((String::new(), Vec::new())),
            last_spell_nav_forward: Cell::new(true),
            pending_auto_indent: Cell::new(None),
            awaiting_auto_indent: Cell::new(false),
            editor_context_actions,
            context_menu_mode: Cell::new(ContextMenuMode::EditorSingleLine),
            context_menu_spelling: RefCell::new(Vec::new()),
            spelling_target: RefCell::new(None),
            speller,
            format_menu_multiline: Cell::new(false),
            status,
            status_state: status::StatusState::default(),
            search_bar,
            search_entry,
            search_controls,
            editor_scrollbar_thin: Cell::new(false),
            word_wrap: Cell::new(true),
            doc: RefCell::new(Document::new()),
            untitled_name: RefCell::new(None),
            scratchpad: Cell::new(None),
            scratchpad_save_timer: RefCell::new(None),
            scratchpad_save_failed: Cell::new(false),
            baseline: RefCell::new(BaselineCache::default()),
            baseline_differs: Cell::new(false),
            flags: flags::DocumentFlags::default(),
            history: history::EditorHistory::new(pool),
            diff: RefCell::new(None),
            diff_state: RefCell::new(None),
            markdown: RefCell::new(None),
            compare: RefCell::new(None),
            wait_handles: RefCell::new(Vec::new()),
            last_copy_view,
        })
    }

    pub(super) fn attach_wait_handle(&self, handle: Rc<super::WaitHandle>) {
        handle.mark_attached();
        self.wait_handles.borrow_mut().push(handle);
    }

    pub(super) fn set_window(&self, window: Weak<AppWindow>) {
        let _ = self.window.set(window);
    }

    fn window(&self) -> Option<Rc<AppWindow>> {
        self.window.get().and_then(Weak::upgrade)
    }

    fn register_lazy_popover(&self, popover: &gtk::PopoverMenu) {
        popover.set_parent(&self.editor_page);
        self.lazy_popovers.borrow_mut().push(popover.clone());
    }

    pub(super) fn ensure_context_menu(self: &Rc<Self>) -> &ContextMenuWidgets {
        self.editor_context_menu.get_or_init(|| {
            let popover = gtk::PopoverMenu::from_model(Some(&menus::build_context_menu(false)));
            popover.set_widget_name("based-editor-context-menu");
            let width = self
                .window()
                .map_or(crate::core::wrap::DEFAULT_MAX_WIDTH, |w| {
                    w.wrap_max_width.get()
                });
            let wrap_width_row = menus::build_wrap_width_row(width);
            popover.add_child(&wrap_width_row.root, menus::WRAP_MAX_WIDTH_ID);
            menus::decorate_context_submenu_headers(&popover);
            popover.insert_action_group("ctx", Some(&self.editor_context_actions));
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            self.register_lazy_popover(&popover);
            crate::ui::install_popover_menu_navigation(&popover, Some("based-editor-menu-keys"));
            let widgets = ContextMenuWidgets {
                popover,
                wrap_width_row,
            };
            if let Some(window) = self.window() {
                AppWindow::wire_editor_context_menu(&window, self, &widgets);
            }
            widgets
        })
    }

    pub(super) fn ensure_insert_menu(self: &Rc<Self>) -> &gtk::PopoverMenu {
        self.editor_insert_menu.get_or_init(|| {
            let popover = gtk::PopoverMenu::from_model(Some(&menus::build_standalone_menu(
                &menus::build_insert_menu(),
            )));
            popover.add_child(
                &menus::build_standalone_header("Insert"),
                menus::STANDALONE_HEADER_ID,
            );
            popover.insert_action_group("ctx", Some(&self.editor_context_actions));
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            self.register_lazy_popover(&popover);
            crate::ui::install_popover_menu_navigation(&popover, Some("based-insert-menu-keys"));
            if let Some(window) = self.window() {
                AppWindow::wire_editor_insert_menu(&window, self, &popover);
            }
            popover
        })
    }

    pub(super) fn ensure_format_menu(self: &Rc<Self>) -> &FormatMenuWidgets {
        self.editor_format_menu.get_or_init(|| {
            let popover = gtk::PopoverMenu::from_model(Some(&menus::build_standalone_menu(
                &menus::build_format_menu(false),
            )));
            popover.add_child(
                &menus::build_standalone_header("Format"),
                menus::STANDALONE_HEADER_ID,
            );
            let width = self
                .window()
                .map_or(crate::core::wrap::DEFAULT_MAX_WIDTH, |w| {
                    w.wrap_max_width.get()
                });
            let wrap_width_row = menus::build_wrap_width_row(width);
            popover.add_child(&wrap_width_row.root, menus::WRAP_MAX_WIDTH_ID);
            menus::decorate_context_submenu_headers(&popover);
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            self.register_lazy_popover(&popover);
            crate::ui::install_popover_menu_navigation(&popover, Some("based-format-menu-keys"));
            let widgets = FormatMenuWidgets {
                popover,
                wrap_width_row,
            };
            if let Some(window) = self.window() {
                AppWindow::wire_editor_format_menu(&window, self, &widgets);
            }
            widgets
        })
    }

    pub(super) fn ensure_trim_menu(self: &Rc<Self>) -> &gtk::PopoverMenu {
        self.editor_trim_menu.get_or_init(|| {
            let popover = gtk::PopoverMenu::from_model(Some(&menus::build_standalone_menu(
                &menus::build_trim_whitespace_menu(),
            )));
            popover.add_child(
                &menus::build_standalone_header("Trim Whitespace"),
                menus::STANDALONE_HEADER_ID,
            );
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            self.register_lazy_popover(&popover);
            crate::ui::install_popover_menu_navigation(&popover, Some("based-trim-menu-keys"));
            if let Some(window) = self.window() {
                AppWindow::wire_editor_submenu(&window, &popover, None);
            }
            popover
        })
    }

    pub(super) fn ensure_change_case_menu(self: &Rc<Self>) -> &gtk::PopoverMenu {
        self.editor_change_case_menu.get_or_init(|| {
            let popover = gtk::PopoverMenu::from_model(Some(&menus::build_standalone_menu(
                &menus::build_change_case_menu(),
            )));
            popover.add_child(
                &menus::build_standalone_header("Change Case"),
                menus::STANDALONE_HEADER_ID,
            );
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            self.register_lazy_popover(&popover);
            crate::ui::install_popover_menu_navigation(
                &popover,
                Some("based-change-case-menu-keys"),
            );
            if let Some(window) = self.window() {
                AppWindow::wire_editor_submenu(&window, &popover, None);
            }
            popover
        })
    }

    pub(super) fn ensure_wrap_menu(self: &Rc<Self>) -> &WrapMenuWidgets {
        self.editor_wrap_menu.get_or_init(|| {
            let popover = gtk::PopoverMenu::from_model(Some(&menus::build_standalone_menu(
                &menus::build_wrap_lines_menu(),
            )));
            popover.add_child(
                &menus::build_standalone_header("Wrap Lines"),
                menus::STANDALONE_HEADER_ID,
            );
            let width = self
                .window()
                .map_or(crate::core::wrap::DEFAULT_MAX_WIDTH, |w| {
                    w.wrap_max_width.get()
                });
            let wrap_width_row = menus::build_wrap_width_row(width);
            popover.add_child(&wrap_width_row.root, menus::WRAP_MAX_WIDTH_ID);
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            self.register_lazy_popover(&popover);
            crate::ui::install_popover_menu_navigation(&popover, Some("based-wrap-menu-keys"));
            let widgets = WrapMenuWidgets {
                popover,
                wrap_width_row,
            };
            if let Some(window) = self.window() {
                AppWindow::wire_editor_submenu(
                    &window,
                    &widgets.popover,
                    Some(&widgets.wrap_width_row),
                );
            }
            widgets
        })
    }

    pub(super) fn ensure_sort_menu(self: &Rc<Self>) -> &gtk::PopoverMenu {
        self.editor_sort_menu.get_or_init(|| {
            let popover = gtk::PopoverMenu::from_model(Some(&menus::build_standalone_menu(
                &menus::build_sort_menu(),
            )));
            popover.add_child(
                &menus::build_standalone_header("Sort"),
                menus::STANDALONE_HEADER_ID,
            );
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::Start);
            self.register_lazy_popover(&popover);
            crate::ui::install_popover_menu_navigation(&popover, Some("based-sort-menu-keys"));
            if let Some(window) = self.window() {
                AppWindow::wire_editor_submenu(&window, &popover, None);
            }
            popover
        })
    }

    pub(super) fn ensure_spelling_menu(self: &Rc<Self>) -> &gtk::PopoverMenu {
        self.editor_spelling_menu.get_or_init(|| {
            let popover = gtk::PopoverMenu::from_model(Some(&menus::build_spelling_menu(&[])));
            popover.add_child(
                &menus::build_standalone_spelling_header(),
                menus::STANDALONE_HEADER_ID,
            );
            popover.add_child(&menus::build_spelling_word_row(""), menus::SPELLING_WORD_ID);
            popover.set_has_arrow(false);
            popover.set_halign(gtk::Align::End);
            self.register_lazy_popover(&popover);
            crate::ui::install_popover_menu_navigation(&popover, Some("based-spelling-menu-keys"));
            if let Some(window) = self.window() {
                AppWindow::wire_editor_spelling_menu(&window, self, &popover);
            }
            popover
        })
    }

    pub(super) fn is_spelling_menu_visible(&self) -> bool {
        self.editor_spelling_menu
            .get()
            .is_some_and(WidgetExt::is_visible)
    }

    pub(super) fn sync_wrap_width_rows(&self, width: u32, sensitive: bool) {
        if let Some(menu) = self.editor_context_menu.get() {
            menu.wrap_width_row.set_width(width);
            menu.wrap_width_row.root.set_sensitive(sensitive);
        }
        if let Some(menu) = self.editor_format_menu.get() {
            menu.wrap_width_row.set_width(width);
            menu.wrap_width_row.root.set_sensitive(sensitive);
        }
        if let Some(menu) = self.editor_wrap_menu.get() {
            menu.wrap_width_row.set_width(width);
            menu.wrap_width_row.root.set_sensitive(sensitive);
        }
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

    pub(super) fn compare_active(&self) -> bool {
        self.compare.borrow().is_some()
    }

    pub(super) fn compare_review_active(&self) -> bool {
        self.compare
            .borrow()
            .as_ref()
            .is_some_and(|c| c.review_active())
    }

    pub(super) fn clear_compare_state(&self) {
        let compare = self.compare.borrow_mut().take();
        if let Some(compare) = compare {
            if let Some(cancel) = compare.scan_cancel.borrow_mut().take() {
                cancel.store(true, Ordering::Relaxed);
            }
            if let Some(cancel) = compare.count_cancel.borrow_mut().take() {
                cancel.store(true, Ordering::Relaxed);
            }
            compare.session.borrow_mut().take();
            compare.review_target.borrow_mut().take();
            compare.diff_page.borrow_mut().take();
            compare.summary_page.borrow_mut().take();
            compare.row_view.borrow_mut().take();
            compare.folder_page.borrow_mut().take();
            compare.tree.borrow_mut().take();
            self.stack.set_visible_child_name("editor");
            self.stack.remove(&compare.stack);
        }
    }

    pub(super) fn diff_page(&self) -> Option<Rc<DiffPage>> {
        self.diff.borrow().clone()
    }

    pub(super) fn markdown_active(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("markdown")
    }

    pub(super) fn markdown_page(&self) -> Option<Rc<MarkdownPage>> {
        self.markdown.borrow().clone()
    }

    pub(super) fn is_markdown(&self) -> bool {
        self.scratchpad.get().is_none()
            && crate::core::markdown::is_markdown_name(&self.display_name())
    }

    /// Whether Markdown Preview may be shown on this tab. A running
    /// command is excluded: preview is a snapshot that would hide the
    /// live editor (and its Stop/Rerun controls) while output streams.
    /// Once the process finishes, its output is static text like any
    /// other document — including commands whose primary output is
    /// Markdown — so preview is available again.
    pub(super) fn markdown_eligible(&self) -> bool {
        !self.diff_active() && !self.is_process_running() && !self.process_log_active()
    }

    pub(super) fn process_log_active(&self) -> bool {
        self.editor_content_stack.visible_child_name().as_deref() == Some("log")
    }

    pub(super) fn process_log_view(&self) -> Option<Rc<ProcessLogView>> {
        self.process_log.borrow().clone()
    }

    pub(super) fn ensure_process_log_view(&self) -> Rc<ProcessLogView> {
        if let Some(existing) = self.process_log.borrow().clone() {
            return existing;
        }
        let log_view = ProcessLogView::new(&self.search_controls.settings);
        self.editor_content_stack
            .add_named(&log_view.root, Some("log"));
        *self.process_log.borrow_mut() = Some(Rc::clone(&log_view));
        self.apply_editor_scrollbar_thin();
        log_view
    }

    pub(super) fn set_process_log_active(&self, active: bool) {
        self.search_bar.set_search_mode(false);
        if active {
            let _ = self.ensure_process_log_view();
            self.editor_content_stack.set_visible_child_name("log");
        } else {
            self.editor_content_stack.set_visible_child_name("editor");
        }
    }

    pub(super) fn clear_process_log(&self) {
        self.editor_content_stack.set_visible_child_name("editor");
        if let Some(log) = self.process_log.borrow().as_ref() {
            log.buffer.set_text("");
        }
    }

    pub(super) fn process_log_text(&self) -> String {
        let Some(log) = self.process_log.borrow().as_ref().cloned() else {
            return String::new();
        };
        let start = log.buffer.start_iter();
        let end = log.buffer.end_iter();
        log.buffer.text(&start, &end, true).to_string()
    }

    /// Sync this tab's status-bar mode popover rows to its Markdown
    /// Preview eligibility and state.
    pub(super) fn sync_mode_menu(&self) {
        let eligible = self.markdown_eligible();
        let active = eligible && self.markdown_active();
        self.status.set_markdown_preview(active, eligible);
        self.status
            .set_locked_read_only(self.flags.locked_read_only.get());
    }

    pub(super) fn is_process_tab(&self) -> bool {
        self.process.borrow().is_some()
    }

    /// Leading icon for this tab, shared by the tab header and the window
    /// header bar so the two never disagree. Precedence: a running process
    /// Icon shown on the tab header and mirrored in the header bar. Compare
    /// tabs show a folder or file icon depending on kind. A process tab shows
    /// play, then the log view, then the idle gear; any other read-only
    /// document shows the padlock. Scratchpads are intercepted by
    /// `update_tab_page` (their page icon is a colour swatch), so for a
    /// read-only scratchpad this padlock reaches only the header bar.
    /// Writable documents have no icon.
    pub(super) fn tab_icon_name(&self) -> Option<&'static str> {
        if let Some(compare) = self.compare.borrow().as_ref() {
            return Some(if compare.folder_page.borrow().is_some() {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            });
        }
        if self.process.borrow().is_some() {
            return Some(if self.is_process_running() {
                "media-playback-start-symbolic"
            } else if self.process_log_active() {
                PROCESS_LOG_ICON_NAME
            } else {
                "emblem-system-symbolic"
            });
        }
        if self.flags.read_only.get() {
            Some(READ_ONLY_ICON_NAME)
        } else {
            None
        }
    }

    pub(super) fn is_process_running(&self) -> bool {
        self.process
            .borrow()
            .as_ref()
            .is_some_and(|proc| proc.running)
    }

    /// Working directory of the attached command or script, if any: the base
    /// for relative links in a preview of its output.
    pub(super) fn process_working_dir(&self) -> Option<PathBuf> {
        self.process
            .borrow()
            .as_ref()
            .and_then(ProcessTabState::working_dir)
    }

    pub(super) fn process_script_preset_key(&self) -> Option<(PathBuf, String)> {
        self.process
            .borrow()
            .as_ref()
            .and_then(ProcessTabState::script_preset_key)
    }

    pub(super) fn is_process_stderr_view(&self) -> bool {
        self.process
            .borrow()
            .as_ref()
            .is_some_and(|proc| proc.is_stderr_view)
    }

    pub(super) fn process_save_filename(&self) -> Option<String> {
        let ext = self.process_save_ext();
        let proc = self.process.borrow();
        let proc = proc.as_ref()?;
        Some(crate::core::scripts::format_output_filename(
            &proc.launch.script_path,
            &ext,
            &proc.started_at,
        ))
    }

    pub(super) fn process_save_ext(&self) -> String {
        let proc = self.process.borrow();
        let Some(proc) = proc.as_ref() else {
            return "log".to_string();
        };
        if proc.is_stderr_view {
            return "log".to_string();
        }
        if let Some(ref ext) = proc.launch.output_ext {
            return ext.clone();
        }
        match proc.launch.context.output {
            crate::core::scripts::OutputMode::Stdout => "txt".to_string(),
            crate::core::scripts::OutputMode::Mixed | crate::core::scripts::OutputMode::Stderr => {
                "log".to_string()
            }
        }
    }

    pub(super) fn clear_process_state(&self) {
        if let Some(mut proc) = self.process.borrow_mut().take() {
            proc.stop_and_cleanup();
        }
        self.clear_process_log();
        self.flags.locked_read_only.set(false);
        self.status
            .set_process_log_state(false, false, ProcessLogSeverity::Normal);
        self.status.set_process_controls(false, false, false);
        self.status.set_locked_read_only(false);
    }

    /// Append live process output to the buffer inside `with_programmatic_load`,
    /// applying display-only tags for `stderr` (bold) and exit status (dimmed),
    /// enforcing the 16 MiB cap by trimming oldest lines, and auto-scrolling
    /// only when the viewport is already following the bottom.
    pub(super) fn append_process_text(&self, chunk: &str, style: ProcessTextStyle) {
        if chunk.is_empty() {
            return;
        }
        let vadj = self.editor_scroller.vadjustment();
        let at_bottom = vadj.value() + vadj.page_size() >= vadj.upper() - 24.0;

        self.flags.with_programmatic_load(|| {
            append_styled_buffer_text(&self.editor_buffer, chunk, style);
        });

        if at_bottom {
            scroll_view_to_end(&self.editor_view, &self.editor_buffer);
        }
    }

    /// Append live `stderr` / `[log]` output to this tab's lazy read-only
    /// `Log` view, applying display-only tags, 16 MiB head-trimming, and
    /// tail-following scroll.
    pub(super) fn append_process_log_text(&self, chunk: &str, style: ProcessTextStyle) {
        if chunk.is_empty() {
            return;
        }
        let log = self.ensure_process_log_view();
        let vadj = log.scroller.vadjustment();
        let at_bottom = vadj.value() + vadj.page_size() >= vadj.upper() - 24.0;

        append_styled_buffer_text(&log.buffer, chunk, style);

        if at_bottom {
            scroll_view_to_end(&log.view, &log.buffer);
        }
    }

    pub(super) fn buffer_text(&self) -> glib::GString {
        let start = self.editor_buffer.start_iter();
        let end = self.editor_buffer.end_iter();
        self.editor_buffer.text(&start, &end, true)
    }

    pub(super) fn current_text(&self) -> String {
        self.buffer_text().as_str().to_owned()
    }

    pub(super) fn canonical_path(&self) -> Option<PathBuf> {
        self.doc.borrow().path().map(Path::to_path_buf)
    }

    /// True when this tab holds an untouched, empty, untitled document outside
    /// Diff Mode and can be reused directly for an opened file or script output.
    pub(super) fn is_empty_untitled(&self) -> bool {
        self.scratchpad.get().is_none()
            && !self.is_process_tab()
            && !self.compare_active()
            && self.doc.borrow().path().is_none()
            && self.untitled_name.borrow().is_none()
            && self.editor_buffer.char_count() == 0
            && !self.flags.dirty.get()
            && !self.flags.read_only.get()
            && !self.diff_active()
            && !self.markdown_active()
    }

    pub(super) fn display_name(&self) -> String {
        if let Some(compare) = self.compare.borrow().as_ref() {
            return compare.display_name();
        }
        if let Some(pad) = self.scratchpad.get() {
            return pad.name().to_string();
        }
        if let Some(proc) = self.process.borrow().as_ref() {
            return proc.launch.display_name.clone();
        }
        self.doc
            .borrow()
            .path()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .or_else(|| self.untitled_name.borrow().clone())
            .unwrap_or_else(|| "Untitled".to_string())
    }

    /// Sort key for alphabetical tab ordering: scratchpads first in fixed color
    /// order, then named tabs (case-insensitive by display name, tie-broken by
    /// path), then plain untitled tabs in creation order.
    pub(super) fn sort_key(&self) -> TabSortKey {
        if let Some(compare) = self.compare.borrow().as_ref() {
            return TabSortKey::for_name(&compare.display_name(), self.id);
        }
        if let Some(pad) = self.scratchpad.get() {
            return TabSortKey::Scratchpad(pad);
        }
        if let Some(proc) = self.process.borrow().as_ref() {
            return TabSortKey::for_name(&proc.launch.display_name, self.id);
        }
        if let Some(path) = self.doc.borrow().path() {
            return TabSortKey::for_path(path, self.id);
        }
        if let Some(name) = self.untitled_name.borrow().as_deref() {
            return TabSortKey::for_name(name, self.id);
        }
        TabSortKey::Untitled(self.id)
    }

    /// Leading diff marker for a document tab (`▲` for uncommitted accepted
    /// changes, overriding `⇄` for active Diff Mode).
    pub(super) fn diff_title_marker(&self) -> Option<char> {
        if self.has_accepted_diff() {
            Some('▲')
        } else if self.diff_active() {
            Some('⇄')
        } else {
            None
        }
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
        if let Some(compare) = self.compare.borrow().as_ref() {
            let icon_name = self
                .tab_icon_name()
                .expect("a compare tab always has a file or folder icon");
            page.set_icon(Some(&gio::ThemedIcon::new(icon_name)));
            page.set_title(&format!(
                "{}{}",
                compare.title_prefix(),
                compare.display_name()
            ));
            page.set_tooltip(&compare.tooltip());
            return;
        }
        if let Some(proc) = self.process.borrow().as_ref() {
            // Process state icons (play/log/gear) take precedence over the
            // read-only padlock; `tab_icon_name` encodes that ordering.
            let icon_name = self
                .tab_icon_name()
                .expect("a process tab always has an icon");
            page.set_icon(Some(&gio::ThemedIcon::new(icon_name)));
            page.set_title(&proc.launch.display_name);
            page.set_tooltip(&proc.tooltip());
            return;
        }
        // Read-only documents show the padlock icon rather than a
        // `(Read-Only)` suffix on the title text.
        match self.tab_icon_name() {
            Some(icon_name) => page.set_icon(Some(&gio::ThemedIcon::new(icon_name))),
            None => page.set_icon(None::<&gio::Icon>),
        }
        let name = self.display_name();
        let prefix = match (
            self.has_accepted_diff(),
            self.diff_active(),
            self.flags.dirty.get(),
        ) {
            (true, _, true) => "▲ ●  ",
            (true, _, false) => "▲  ",
            (false, true, true) => "⇄ ●  ",
            (false, true, false) => "⇄  ",
            (false, false, true) => "●  ",
            (false, false, false) => "",
        };
        page.set_title(&format!("{prefix}{name}"));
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
    pub(super) fn refresh_baseline_differs(&self, store: &BaselineStore) -> bool {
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

    pub(super) fn mode_state(&self) -> crate::core::workspace::TabModeState {
        crate::core::workspace::TabModeState {
            has_path: self.doc.borrow().path().is_some(),
            is_scratchpad: self.scratchpad.get().is_some(),
            diff_active: self.diff_active(),
            compare_active: self.compare_active(),
            compare_review_active: self.compare_review_active(),
            is_process: self.is_process_tab(),
            process_running: self.is_process_running(),
            process_log_active: self.process_log_active(),
            markdown_eligible: self.markdown_eligible(),
            markdown_active: self.markdown_active(),
            read_only: self.flags.read_only.get(),
            locked_read_only: self.flags.locked_read_only.get(),
        }
    }

    pub(super) fn capabilities(&self) -> crate::core::workspace::TabCapabilities {
        crate::core::workspace::TabCapabilities::from_state(self.mode_state())
    }

    /// Character offsets (start <= end) of a non-empty selection.
    pub(super) fn selection_offsets(&self) -> Option<(usize, usize)> {
        let (start, end) = self.editor_buffer.selection_bounds()?;
        Some((start.offset().max(0) as usize, end.offset().max(0) as usize))
    }

    pub(super) fn is_inspecting(&self) -> bool {
        if let Some(compare) = self.compare.borrow().as_ref() {
            return compare.is_inspecting();
        }
        self.diff_state
            .borrow()
            .as_ref()
            .is_some_and(DiffSession::is_inspecting)
    }

    pub(super) fn has_accepted_diff(&self) -> bool {
        if let Some(compare) = self.compare.borrow().as_ref() {
            return compare.has_accepted_diff();
        }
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

    /// Forget the cached baseline so the next update reads the baseline again.
    pub(super) fn invalidate_baseline_cache(&self) {
        let mut cache = self.baseline.borrow_mut();
        cache.key = None;
        cache.text.clear();
        cache.unreadable = false;
    }

    /// Reload the cached baseline when this tab's baseline path or modification
    /// time changed.
    pub(super) fn refresh_baseline_cache(&self, store: &BaselineStore) {
        let path = self.doc.borrow().path().map(Path::to_path_buf);
        let key = path.as_ref().and_then(|path| {
            let baseline = store.baseline_path_for_canonical(path);
            let metadata = std::fs::metadata(&baseline).ok()?;
            metadata
                .is_file()
                .then(|| (baseline, metadata.modified().ok()))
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

    pub(super) fn baseline_exists(&self, store: &BaselineStore) -> bool {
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

    /// Whether the current editor selection touches more than one line.
    pub(super) fn has_multiline_selection(&self) -> bool {
        let Some((start, end)) = self.selection_offsets() else {
            return false;
        };
        let text = self.current_text();
        textstats::selection_stats(&text, start, end)
            .is_some_and(|selection| selection.line_range().start() != selection.line_range().end())
    }

    /// Whether the main output pane on this process tab currently supports
    /// **Clear** (live `output = mixed` or live promoted `stderr`).
    pub(super) fn can_clear_process_output(&self) -> bool {
        self.process.borrow().as_ref().is_some_and(|p| {
            p.running
                && (p.is_stderr_view
                    || p.launch.context.output != crate::core::scripts::OutputMode::Stdout)
        })
    }

    /// Sync the enabled state of the editor context menu's `ctx.*` actions and
    /// update the menu model for process tabs or **Edit Indentation** selection.
    pub(super) fn sync_context_menu_actions(&self) {
        let next_mode = if self.is_process_tab() {
            if self.can_clear_process_output() {
                ContextMenuMode::ProcessClearable
            } else {
                ContextMenuMode::ProcessReadOnly
            }
        } else if self.has_multiline_selection() {
            ContextMenuMode::EditorMultiLine
        } else {
            ContextMenuMode::EditorSingleLine
        };
        let prev_mode = self.context_menu_mode.get();
        if prev_mode != next_mode {
            self.context_menu_mode.set(next_mode);
            self.spelling_target.replace(None);
            self.rebuild_context_menu(prev_mode, next_mode, &[]);
        }
        let editable =
            self.editor_view.is_editable() && !self.diff_active() && !self.markdown_active();
        let has_selection = self.editor_buffer.has_selection();
        let all_selected = self
            .editor_buffer
            .selection_bounds()
            .is_some_and(|(start, end)| start.is_start() && end.is_end());
        let can_select_all = self.editor_buffer.char_count() > 0 && !all_selected;
        let (can_undo, can_redo) = self.editor_history_availability();
        let can_paste = editable
            && self
                .editor_view
                .clipboard()
                .formats()
                .contains_type(glib::Type::STRING);
        let can_clear =
            next_mode == ContextMenuMode::ProcessClearable && self.editor_buffer.char_count() > 0;

        for (name, enabled) in [
            ("undo", editable && can_undo),
            ("redo", editable && can_redo),
            ("cut", editable && has_selection),
            ("copy", has_selection),
            ("paste", can_paste),
            ("delete", editable && has_selection),
            ("select-all", can_select_all),
            ("insert-emoji", editable),
            ("clear", can_clear),
        ] {
            if let Some(action) = self
                .editor_context_actions
                .lookup_action(name)
                .and_then(|action| action.downcast::<gio::SimpleAction>().ok())
            {
                action.set_enabled(enabled);
            }
        }
    }

    /// Update the standalone Format menu's **Edit Indentation** submenu for
    /// the current selection.
    pub(super) fn sync_format_menu(&self) {
        let Some(menu) = self.editor_format_menu.get() else {
            return;
        };
        let multiline = self.has_multiline_selection();
        if self.format_menu_multiline.replace(multiline) != multiline {
            menu.popover.remove_child(&menu.wrap_width_row.root);
            menu.popover
                .set_menu_model(Some(&menus::build_standalone_menu(
                    &menus::build_format_menu(multiline),
                )));
            menu.popover.add_child(
                &menus::build_standalone_header("Format"),
                menus::STANDALONE_HEADER_ID,
            );
            menu.popover
                .add_child(&menu.wrap_width_row.root, menus::WRAP_MAX_WIDTH_ID);
            menus::decorate_context_submenu_headers(&menu.popover);
        }
    }

    /// Rebuild the editor context menu for `mode` and the given spelling
    /// suggestions, managing the inline **Max Width** child row.
    fn rebuild_context_menu(
        &self,
        previous: ContextMenuMode,
        mode: ContextMenuMode,
        spelling_suggestions: &[String],
    ) {
        let Some(menu) = self.editor_context_menu.get() else {
            return;
        };
        if previous.is_editor() {
            menu.popover.remove_child(&menu.wrap_width_row.root);
        }
        let model =
            match mode {
                ContextMenuMode::EditorSingleLine => {
                    menus::build_context_menu_with_spelling(false, spelling_suggestions)
                }
                ContextMenuMode::EditorMultiLine => {
                    menus::build_context_menu_with_spelling(true, spelling_suggestions)
                }
                ContextMenuMode::ProcessReadOnly => crate::ui::build_readonly_context_menu(None),
                ContextMenuMode::ProcessClearable => crate::ui::build_readonly_context_menu(Some(
                    ("Clear", "ctx.clear", Some("<Control>Delete")),
                )),
            };
        menu.popover.set_menu_model(Some(&model));
        if mode.is_editor() {
            menu.popover
                .add_child(&menu.wrap_width_row.root, menus::WRAP_MAX_WIDTH_ID);
            menus::decorate_context_submenu_headers(&menu.popover);
        }
        self.context_menu_spelling
            .replace(spelling_suggestions.to_vec());
    }

    /// The trimmed single word currently selected in an editable editor tab
    /// with a spelling language selected.
    pub(super) fn spelling_candidate(&self) -> Option<crate::core::spelling::WordSelection> {
        let enabled = self.speller.borrow().is_enabled();
        let editable = self.editor_view.is_editable()
            && !self.flags.read_only.get()
            && !self.diff_active()
            && !self.markdown_active()
            && !self.is_process_tab();
        if !enabled || !editable {
            return None;
        }
        let (start, end) = self.editor_buffer.selection_bounds()?;
        let start_offset = start.offset().max(0) as usize;
        let end_offset = end.offset().max(0) as usize;
        let selected = self.editor_buffer.slice(&start, &end, true);
        let mut word = crate::ui::spelling::selected_word(
            enabled,
            editable,
            selected.as_str(),
            0,
            end_offset.saturating_sub(start_offset),
        )?;
        word.start += start_offset;
        word.end += start_offset;
        Some(word)
    }

    /// Compute suggestions for the current selection and rebuild the editor
    /// context menu's **Spelling** submenu when the list changed.
    fn refresh_spelling_menu(&self) {
        let mode = self.context_menu_mode.get();
        if !mode.is_editor() {
            return;
        }
        let target = self.spelling_candidate();
        let suggestions = match &target {
            Some(target) => self.speller.borrow_mut().suggestions(&target.word),
            None => Vec::new(),
        };
        if suggestions.is_empty() {
            self.spelling_target.replace(None);
        } else {
            self.spelling_target.replace(target);
        }
        if *self.context_menu_spelling.borrow() != suggestions {
            self.rebuild_context_menu(mode, mode, &suggestions);
        }
    }

    fn editor_menu_anchor_rect(&self, at: Option<(f64, f64)>) -> gtk::gdk::Rectangle {
        let (vx, vy) = if let Some((x, y)) = at {
            (x as f32, y as f32)
        } else {
            let iter = self
                .editor_buffer
                .iter_at_mark(&self.editor_buffer.get_insert());
            let loc = self.editor_view.iter_location(&iter);
            let (wx, wy) = self.editor_view.buffer_to_window_coords(
                gtk::TextWindowType::Widget,
                loc.x(),
                loc.y() + loc.height(),
            );
            (wx as f32, wy as f32)
        };
        let point = self
            .editor_view
            .compute_point(&self.editor_page, &gtk::graphene::Point::new(vx, vy));
        let (px, py) = point.map_or((vx as i32, vy as i32), |p| (p.x() as i32, p.y() as i32));
        gtk::gdk::Rectangle::new(px, py, 1, 1)
    }

    /// Open the custom editor context menu at `editor_view` pointer coordinates
    /// `at`, or at the current caret location when triggered from the keyboard.
    pub(super) fn popup_context_menu(self: &Rc<Self>, at: Option<(f64, f64)>) {
        let popover = self.ensure_context_menu().popover.clone();
        self.sync_context_menu_actions();
        self.refresh_spelling_menu();
        let rect = self.editor_menu_anchor_rect(at);
        popover.set_pointing_to(Some(&rect));
        crate::ui::popup_menu_popover(&popover, None);
    }

    /// Open the standalone Insert menu (`Alt+I`) at the current caret location.
    pub(super) fn popup_insert_menu(self: &Rc<Self>) {
        let popover = self.ensure_insert_menu().clone();
        self.sync_context_menu_actions();
        let rect = self.editor_menu_anchor_rect(None);
        popover.set_pointing_to(Some(&rect));
        crate::ui::popup_menu_popover(&popover, None);
    }

    /// Open the standalone Format menu (`Alt+F`) at the current caret location.
    pub(super) fn popup_format_menu(self: &Rc<Self>) {
        let popover = self.ensure_format_menu().popover.clone();
        self.sync_format_menu();
        let rect = self.editor_menu_anchor_rect(None);
        popover.set_pointing_to(Some(&rect));
        crate::ui::popup_menu_popover(&popover, None);
    }

    /// Open a standalone submenu popover (`Trim Whitespace`, `Change Case`, or
    /// `Wrap Lines`) at the current caret location.
    pub(super) fn popup_editor_submenu(&self, popover: &gtk::PopoverMenu) {
        let rect = self.editor_menu_anchor_rect(None);
        popover.set_pointing_to(Some(&rect));
        crate::ui::popup_menu_popover(popover, None);
    }

    /// Show or update the standalone **Spelling** popover in the top-right
    /// corner of `editor_page`, reusing the visible popover to avoid flicker
    /// when stepping with `F12` / `Shift+F12`.
    pub(super) fn show_spelling_menu(self: &Rc<Self>, word: &str, suggestions: &[String]) {
        let popover = self.ensure_spelling_menu().clone();
        let mut state = self.spelling_menu_state.borrow_mut();
        if state.0 != word || state.1 != suggestions {
            let model = menus::build_spelling_menu(suggestions);
            popover.set_menu_model(Some(&model));
            popover.add_child(
                &menus::build_standalone_spelling_header(),
                menus::STANDALONE_HEADER_ID,
            );
            popover.add_child(
                &menus::build_spelling_word_row(word),
                menus::SPELLING_WORD_ID,
            );
            state.0.clear();
            state.0.push_str(word);
            state.1 = suggestions.to_vec();
        }
        drop(state);
        self.sync_spelling_menu_anchor();
        if popover.is_visible() {
            focus_first_spelling_item(&popover);
        } else {
            let initial_target = crate::ui::enabled_popover_menu_items(&popover)
                .into_iter()
                .find(|item| item.css_name() == "modelbutton");
            crate::ui::popup_menu_popover(&popover, initial_target.as_ref());
            let weak = popover.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(popover) = weak.upgrade()
                    && popover.is_visible()
                {
                    focus_first_spelling_item(&popover);
                }
            });
        }
    }

    /// Re-apply the top-right anchor rect for the F12 **Spelling** popover,
    /// keeping it aligned with the Alt-revealed Back/Forward overlay as the
    /// search bar height changes.
    pub(super) fn sync_spelling_menu_anchor(&self) {
        let Some(popover) = self.editor_spelling_menu.get() else {
            return;
        };
        // With `halign = End` and the default `Bottom` position, GTK aligns
        // the popover surface's top-right (including its 1 px shadow margin)
        // to the bottom-right of this 1x1 rect, so the visible top-right lands
        // at `(rect.x, rect.y + 2)`. Offset y by two to match the shared
        // top-right inset used by the Back/Forward overlay.
        let top = editor_top_offset(&self.search_bar);
        let rect = gtk::gdk::Rectangle::new(
            (self.editor_page.width() - EDITOR_END_INSET).max(0),
            (top + EDITOR_TOP_INSET - 2).max(0),
            1,
            1,
        );
        popover.set_pointing_to(Some(&rect));
    }

    /// Keep the vertical scrollbars of this tab's editor, process log, and
    /// Markdown Preview in their thin overlay-indicator form while a top-right
    /// overlay or popover occupies the corner.
    pub(super) fn set_editor_scrollbar_thin(&self, thin: bool) {
        if self.editor_scrollbar_thin.replace(thin) == thin {
            return;
        }
        self.apply_editor_scrollbar_thin();
    }

    /// Apply the current thin state to every scrollbar this tab has created,
    /// including lazily instantiated process-log and Markdown Preview views.
    pub(super) fn apply_editor_scrollbar_thin(&self) {
        let thin = self.editor_scrollbar_thin.get();
        let mut scrollbars = vec![self.editor_scroller.vscrollbar()];
        if let Some(log) = self.process_log.borrow().as_ref() {
            scrollbars.push(log.scroller.vscrollbar());
        }
        if let Some(page) = self.markdown.borrow().as_ref() {
            scrollbars.push(page.scroller().vscrollbar());
        }
        for scrollbar in scrollbars {
            if thin {
                scrollbar.add_css_class("based-thin-scrollbar");
            } else {
                scrollbar.remove_css_class("based-thin-scrollbar");
            }
        }
    }

    /// Close the standalone **Spelling** popover if it is currently visible.
    pub(super) fn hide_spelling_menu(&self) {
        if let Some(popover) = self.editor_spelling_menu.get()
            && popover.is_visible()
        {
            popover.popdown();
        }
    }
}

fn focus_first_spelling_item(popover: &gtk::PopoverMenu) {
    let items = crate::ui::enabled_popover_menu_items(popover);
    let target = items
        .iter()
        .find(|item| item.css_name() == "modelbutton")
        .or_else(|| items.first());
    if let Some(target) = target {
        target.grab_focus();
        if let Some(window) = target.root().and_downcast::<gtk::Window>() {
            window.set_focus_visible(true);
        }
    }
}

impl Drop for DocumentTab {
    fn drop(&mut self) {
        if let Some(mut proc) = self.process.borrow_mut().take() {
            proc.stop_and_cleanup();
        }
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

fn install_process_output_tags(buffer: &sourceview5::Buffer, view: &sourceview5::View) {
    let table = buffer.tag_table();

    let stderr_tag = gtk::TextTag::new(Some(TAG_PROCESS_STDERR));
    stderr_tag.set_weight(glib::translate::IntoGlib::into_glib(
        gtk::pango::Weight::Bold,
    ));
    table.add(&stderr_tag);

    let status_tag = gtk::TextTag::new(Some(TAG_PROCESS_STATUS));
    apply_dimmed_status_color(&status_tag, view);
    table.add(&status_tag);

    let weak_tag = status_tag.downgrade();
    let weak_view = view.downgrade();
    theme::on_change(move || {
        let (Some(tag), Some(view)) = (weak_tag.upgrade(), weak_view.upgrade()) else {
            return false;
        };
        apply_dimmed_status_color(&tag, &view);
        true
    });
}

fn apply_dimmed_status_color(tag: &gtk::TextTag, view: &sourceview5::View) {
    let mut color = view.color();
    color.set_alpha(0.55);
    tag.set_foreground_rgba(Some(&color));
}

fn append_styled_buffer_text(buffer: &sourceview5::Buffer, chunk: &str, style: ProcessTextStyle) {
    let start_offset = buffer.char_count();
    let mut end = buffer.end_iter();
    buffer.insert(&mut end, chunk);

    let tag_name = match style {
        ProcessTextStyle::Stdout => None,
        ProcessTextStyle::Stderr => Some(TAG_PROCESS_STDERR),
        ProcessTextStyle::Status => Some(TAG_PROCESS_STATUS),
    };
    if let Some(tag_name) = tag_name {
        let start_iter = buffer.iter_at_offset(start_offset);
        let end_iter = buffer.end_iter();
        buffer.apply_tag_by_name(tag_name, &start_iter, &end_iter);
    }

    let start = buffer.start_iter();
    let end = buffer.end_iter();
    let full = buffer.text(&start, &end, true);
    if let Some(cut_bytes) =
        process_stream::trim_head_to_limit(full.as_str(), MAX_OPEN_BYTES as usize)
    {
        let cut_chars = full.as_str()[..cut_bytes].chars().count() as i32;
        let mut start = buffer.start_iter();
        let mut cut_iter = buffer.iter_at_offset(cut_chars);
        buffer.delete(&mut start, &mut cut_iter);
    }
}

fn scroll_view_to_end(view: &sourceview5::View, buffer: &sourceview5::Buffer) {
    let weak_view = view.downgrade();
    let weak_buf = buffer.downgrade();
    glib::idle_add_local_once(move || {
        if let (Some(view), Some(buf)) = (weak_view.upgrade(), weak_buf.upgrade()) {
            let mut end = buf.end_iter();
            view.scroll_to_iter(&mut end, 0.0, false, 0.0, 1.0);
        }
    });
}
