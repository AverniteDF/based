//! Compare Files tab wiring: opening two files for side-by-side review,
//! safe `ReviewTarget::FilePair` commits with open-tab conflict checks and
//! `FileVersion` external-change protection, and **Swap Sides**.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

const STALE_CHECK_BASE_INTERVAL: Duration = Duration::from_secs(1);
const STALE_CHECK_FAST_THRESHOLD: Duration = Duration::from_millis(200);
const STALE_CHECK_MAX_INTERVAL: Duration = Duration::from_secs(30);
const PROGRESS_DELAY: Duration = Duration::from_millis(150);

fn stale_check_interval(elapsed: Duration) -> Duration {
    if elapsed <= STALE_CHECK_FAST_THRESHOLD {
        STALE_CHECK_BASE_INTERVAL
    } else {
        elapsed.saturating_mul(10).min(STALE_CHECK_MAX_INTERVAL)
    }
}

use adw::prelude::*;
use gtk::glib;

use crate::core::MAX_OPEN_BYTES;
use crate::core::document::{DiskChange, check_disk_change};
use crate::core::folder_compare::{
    self, CompareStatus, CompareTree, DEFAULT_MAX_SCAN_ENTRIES, EntryKind, EntryMeta, FolderCount,
    RowSideActions, ScanError, ScanOptions, SideAction, build_entry_summary, classify_opened_pair,
    count_folder_contents, probe_entry, row_side_actions,
};
use crate::core::fsutil::{self, FileVersion};
use crate::core::recent_comparisons::CompareKind;
use crate::core::review_target::{ReviewTarget, ReviewToolbarWording};
use crate::core::session::DiffSession;
use crate::core::session_layout::FolderCompareViewState;
use crate::ui::compare_dialog::{self, CompareDialogOptions};
use crate::ui::dialogs::{self, Response};
use crate::ui::diff_page::DiffPage;
use crate::ui::diff_toolbar::DiffToolbarState;
use crate::ui::folder_compare_page::{FolderCompareEvent, FolderComparePage};
use crate::ui::folder_compare_summary::FolderCompareSummaryPage;
use crate::ui::toast::ToastKind;

use super::AppWindow;
use super::diff_actions::AfterDiscardReview;
use super::tab::{
    ActiveBatchCopy, CompareTabState, DocumentTab, RowViewState, TabSortKey,
    compare_pair_display_name,
};

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn find_node_status(
    nodes: &[folder_compare::CompareNode],
    rel_path: &Path,
) -> Option<CompareStatus> {
    for node in nodes {
        if node.rel_path == rel_path {
            return Some(node.status);
        }
        if rel_path.starts_with(&node.rel_path)
            && let Some(status) = find_node_status(&node.children, rel_path)
        {
            return Some(status);
        }
    }
    None
}

fn entry_noun(kind: Option<EntryKind>) -> &'static str {
    match kind {
        Some(EntryKind::Dir) => "folder",
        Some(EntryKind::File | EntryKind::SymlinkFile) => "file",
        _ => "item",
    }
}

fn summary_status_for_sides(left: Option<EntryMeta>, right: Option<EntryMeta>) -> CompareStatus {
    match (left, right) {
        (Some(_), None) => CompareStatus::LeftOnly,
        (None, Some(_)) => CompareStatus::RightOnly,
        (Some(l), Some(r)) => {
            if l.kind.is_file_like() && r.kind.is_file_like() {
                if l.size.is_some_and(|s| s > MAX_OPEN_BYTES)
                    || r.size.is_some_and(|s| s > MAX_OPEN_BYTES)
                {
                    CompareStatus::TooLarge
                } else {
                    CompareStatus::Different
                }
            } else if l.kind == EntryKind::Dir && r.kind == EntryKind::Dir {
                CompareStatus::Identical
            } else {
                CompareStatus::TypeDiffers
            }
        }
        (None, None) => CompareStatus::Unreadable,
    }
}

/// One planned operation in a Folder Compare batch copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PlannedBatchItem {
    pub(super) rel_path: PathBuf,
    pub(super) replace: bool,
}

fn release_batch(compare: &CompareTabState, batch_id: u64) {
    let paths = {
        let mut active = compare.active_batch.borrow_mut();
        if active.as_ref().is_some_and(|b| b.id == batch_id) {
            active.take().map(|b| b.paths).unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    let mut in_flight = compare.copy_in_flight.borrow_mut();
    for p in &paths {
        in_flight.remove(p);
    }
}

fn review_target_matches(compare: &CompareTabState, left: &Path, right: &Path) -> bool {
    matches!(
        compare.review_target.borrow().as_ref(),
        Some(ReviewTarget::FilePair {
            left: cur_left,
            right: cur_right,
            ..
        }) if cur_left == left && cur_right == right
    )
}

fn read_optional_compare_side(
    path: &Path,
) -> Result<Option<(String, std::time::SystemTime, FileVersion)>, fsutil::ReadError> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(fsutil::ReadError::Io(err)),
    }
    match fsutil::read_utf8_limited_with_meta(path, MAX_OPEN_BYTES) {
        Ok(data) => Ok(Some(data)),
        Err(fsutil::ReadError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

impl AppWindow {
    /// Present the dedicated `Compare…` dialog (`Ctrl+Alt+C`).
    pub(super) fn open_compare_dialog(self: &Rc<Self>) -> adw::Dialog {
        let current_file = self.try_active_tab().and_then(|tab| tab.canonical_path());
        let current_folder = self.explorer.root_folder();
        let remember_recent = self.behavior.borrow().remember_recent;
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let (initial_kind, prefill_left, prefill_right) =
            if let Some((kind, left, right)) = self.explorer.compare_context(focus.as_ref()) {
                (kind, Some(left), right)
            } else {
                (self.compare_dialog_kind.get(), None, None)
            };
        let options = CompareDialogOptions {
            current_file,
            current_folder,
            initial_folder: self.default_folder(),
            remember_recent,
            recent: self.recent_comparisons.clone(),
            initial_kind,
            prefill_left,
            prefill_right,
        };
        let weak_kind = Rc::downgrade(self);
        let weak_open = Rc::downgrade(self);
        compare_dialog::present(
            &self.window,
            options,
            move |kind| {
                if let Some(this) = weak_kind.upgrade() {
                    this.compare_dialog_kind.set(kind);
                }
            },
            move |kind, left, right| {
                if let Some(this) = weak_open.upgrade() {
                    match kind {
                        CompareKind::File => {
                            this.open_file_pair_compare(&left, &right);
                        }
                        CompareKind::Folder => {
                            this.open_folder_pair_compare(&left, &right);
                        }
                    }
                }
            },
        )
    }

    /// Record a comparison pair if recent history is enabled.
    fn record_recent_comparison(&self, kind: CompareKind, left: &Path, right: &Path) {
        if self.behavior.borrow().remember_recent {
            self.recent_comparisons.record(kind, left, right);
        }
    }

    /// Dispatch a `(left, right)` comparison pair by canonical path kind.
    ///
    /// CLI validation already rejects invalid/mixed/self pairs before calling
    /// `open_compare`; the error branch is a defensive fallback if called
    /// directly or if a path changes between validation and open.
    pub(super) fn open_compare_paths(
        self: &Rc<Self>,
        left: &Path,
        right: &Path,
    ) -> Option<Rc<DocumentTab>> {
        match crate::core::cli::classify_compare_pair(left, right) {
            Ok(pair) => match pair.kind {
                CompareKind::Folder => self.open_folder_pair_compare(&pair.left, &pair.right),
                CompareKind::File => self.open_file_pair_compare(&pair.left, &pair.right),
            },
            Err(err) => {
                self.show_error("Could not compare paths", &err.to_string());
                None
            }
        }
    }

    /// Open a Folder Compare tab for `(left, right)`, focusing the existing tab
    /// if the unordered canonical pair `{left, right}` is already open.
    pub(super) fn open_folder_pair_compare(
        self: &Rc<Self>,
        left: &Path,
        right: &Path,
    ) -> Option<Rc<DocumentTab>> {
        self.open_folder_pair_compare_with_view(left, right, FolderCompareViewState::default())
    }

    fn open_folder_pair_compare_with_view(
        self: &Rc<Self>,
        left: &Path,
        right: &Path,
        initial_view: FolderCompareViewState,
    ) -> Option<Rc<DocumentTab>> {
        let left_canonical = match fs::canonicalize(left) {
            Ok(path) => path,
            Err(err) => {
                self.show_error("Could not open left folder", &err.to_string());
                return None;
            }
        };
        let right_canonical = match fs::canonicalize(right) {
            Ok(path) => path,
            Err(err) => {
                self.show_error("Could not open right folder", &err.to_string());
                return None;
            }
        };
        if left_canonical == right_canonical {
            self.toast(ToastKind::Warning, "Cannot compare a folder with itself");
            return None;
        }
        let existing_id = self
            .workspace
            .borrow()
            .tab_for_pair(&left_canonical, &right_canonical);
        if let Some(id) = existing_id {
            if let Some(existing) = self.tab_by_id(id) {
                self.record_recent_comparison(
                    CompareKind::Folder,
                    &left_canonical,
                    &right_canonical,
                );
                self.tab_view.set_selected_page(existing.page());
                self.schedule_focus_compare_tab(&existing);
                return Some(existing);
            }
            if let Some(shell) = self.shell_by_id(id) {
                self.record_recent_comparison(
                    CompareKind::Folder,
                    &left_canonical,
                    &right_canonical,
                );
                self.tab_view.set_selected_page(&shell.page);
                self.materialize_selected();
                if let Some(live) = self.tab_by_id(id) {
                    self.schedule_focus_compare_tab(&live);
                    return Some(live);
                }
                return None;
            }
        }

        let tab = if let Some(empty) = self
            .tabs
            .borrow()
            .iter()
            .find(|t| t.is_empty_untitled())
            .cloned()
        {
            empty
        } else {
            let sort_name = compare_pair_display_name(&left_canonical, &right_canonical);
            self.create_tab_with_key(|id| TabSortKey::for_name(&sort_name, id))
        };

        let pair_result = self.workspace.borrow_mut().set_pair(
            tab.id,
            Some((left_canonical.clone(), right_canonical.clone())),
        );
        if let Err(owner) = pair_result {
            if let Some(existing) = self.tab_by_id(owner) {
                self.tab_view.set_selected_page(existing.page());
                self.schedule_focus_compare_tab(&existing);
                return Some(existing);
            }
            return None;
        }

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::None);
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(&tab);
        let folder_page = FolderComparePage::new(
            &left_canonical,
            &right_canonical,
            initial_view,
            move |event| {
                let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                    return;
                };
                this.handle_folder_compare_event(&tab, event);
            },
        );
        stack.add_named(&folder_page.root, Some("overview"));
        stack.set_visible_child_name("overview");

        let compare = Rc::new(CompareTabState {
            left: RefCell::new(left_canonical.clone()),
            right: RefCell::new(right_canonical.clone()),
            left_mtime: Cell::new(None),
            right_mtime: Cell::new(None),
            original_left_text: RefCell::new(String::new()),
            review_target: RefCell::new(None),
            session: RefCell::new(None),
            diff_page: RefCell::new(None),
            summary_page: RefCell::new(None),
            row_view: RefCell::new(None),
            stack,
            folder_page: RefCell::new(Some(folder_page)),
            tree: RefCell::new(None),
            active_rel_path: RefCell::new(None),
            show_hidden: Cell::new(initial_view.show_hidden),
            scan_cancel: RefCell::new(None),
            count_cancel: RefCell::new(None),
            copy_in_flight: RefCell::new(HashSet::new()),
            next_batch_id: Cell::new(0),
            active_batch: RefCell::new(None),
            stale_next_check: Cell::new(Instant::now() + STALE_CHECK_BASE_INTERVAL),
        });

        self.record_recent_comparison(CompareKind::Folder, &left_canonical, &right_canonical);

        tab.stack.add_named(&compare.stack, Some("compare"));
        // Choose `"compare"` without a transition and before selecting the tab
        // so neither a fresh tab nor a reused empty untitled tab crossfades
        // from the editor surface.
        tab.stack
            .set_visible_child_full("compare", gtk::StackTransitionType::None);
        *tab.compare.borrow_mut() = Some(compare.clone());
        tab.update_tab_page();
        self.tab_view.set_selected_page(tab.page());
        self.reconcile_tab_chrome(&tab);
        self.start_folder_scan(&tab, &compare);
        self.start_folder_stale_watcher(&tab, &compare);
        self.schedule_focus_compare_tab(&tab);
        Some(tab)
    }

    fn schedule_focus_compare_tab(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let weak_this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::idle_add_local_once(move || {
            let (Some(this), Some(tab)) = (weak_this.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            if !this.is_active_tab(&tab) {
                return;
            }
            let Some(compare) = tab.compare.borrow().clone() else {
                return;
            };
            if compare.stack.visible_child_name().as_deref() == Some("overview") {
                if let Some(page) = compare.folder_page.borrow().clone() {
                    page.focus_list();
                }
            } else if compare.summary_active() {
                if let Some(page) = compare.summary_page.borrow().clone() {
                    page.root.grab_focus();
                }
            } else if let Some(page) = compare.diff_page.borrow().clone() {
                page.focus_active_view();
            }
        });
    }

    fn start_folder_stale_watcher(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
    ) {
        let weak_this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let weak_compare = Rc::downgrade(compare);
        let checking = Rc::new(Cell::new(false));
        glib::timeout_add_local(STALE_CHECK_BASE_INTERVAL, move || {
            let (Some(this), Some(tab), Some(compare)) = (
                weak_this.upgrade(),
                weak_tab.upgrade(),
                weak_compare.upgrade(),
            ) else {
                return glib::ControlFlow::Break;
            };
            // Stop polling if the tab was reset or detached.
            if !this.tabs.borrow().iter().any(|t| t.id == tab.id) {
                return glib::ControlFlow::Break;
            }
            if !this.window.is_active()
                || !this.is_active_tab(&tab)
                || compare.scan_cancel.borrow().is_some()
                || checking.get()
                || Instant::now() < compare.stale_next_check.get()
            {
                return glib::ControlFlow::Continue;
            }
            let already_stale = compare
                .folder_page
                .borrow()
                .as_ref()
                .is_some_and(|p| p.is_stale());
            if already_stale {
                return glib::ControlFlow::Continue;
            }
            let Some(tree) = compare.tree.borrow().clone() else {
                return glib::ControlFlow::Continue;
            };
            let options = ScanOptions {
                show_hidden: compare.show_hidden.get(),
                ..ScanOptions::default()
            };
            checking.set(true);
            let (tx, rx) = mpsc::channel::<(bool, Duration)>();
            thread::spawn(move || {
                let started = Instant::now();
                let matches = folder_compare::folder_snapshot_matches(&tree, options);
                let _ = tx.send((matches, started.elapsed()));
            });
            let weak_compare_res = Rc::downgrade(&compare);
            let checking_res = checking.clone();
            glib::timeout_add_local(Duration::from_millis(50), move || match rx.try_recv() {
                Ok((matches, elapsed)) => {
                    checking_res.set(false);
                    if let Some(compare) = weak_compare_res.upgrade() {
                        compare
                            .stale_next_check
                            .set(Instant::now() + stale_check_interval(elapsed));
                        if !matches
                            && compare.scan_cancel.borrow().is_none()
                            && let Some(page) = compare.folder_page.borrow().as_ref()
                        {
                            page.set_stale(true);
                        }
                    }
                    glib::ControlFlow::Break
                }
                Err(TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(TryRecvError::Disconnected) => {
                    checking_res.set(false);
                    glib::ControlFlow::Break
                }
            });
            glib::ControlFlow::Continue
        });
    }

    fn handle_folder_compare_event(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        event: FolderCompareEvent,
    ) {
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        match event {
            FolderCompareEvent::OpenPair(rel_path) => {
                self.open_folder_pair_file(tab, &compare, &rel_path);
            }
            FolderCompareEvent::OpenSummary(rel_path) => {
                self.open_folder_pair_summary(tab, &compare, &rel_path);
            }
            FolderCompareEvent::CopyToRight {
                rel_path,
                skip_confirm,
            } => {
                self.copy_folder_compare_entry(tab, &compare, &rel_path, true, skip_confirm, false);
            }
            FolderCompareEvent::CopyToLeft {
                rel_path,
                skip_confirm,
            } => {
                self.copy_folder_compare_entry(
                    tab,
                    &compare,
                    &rel_path,
                    false,
                    skip_confirm,
                    false,
                );
            }
            FolderCompareEvent::BatchCopy {
                rel_paths,
                to_right,
                skip_confirm,
            } => {
                self.batch_copy_folder_compare_entries(
                    tab,
                    &compare,
                    &rel_paths,
                    to_right,
                    skip_confirm,
                );
            }
            FolderCompareEvent::Refresh => self.start_folder_scan(tab, &compare),
            FolderCompareEvent::RefreshPair(rel_path) => {
                if let Some(tree) = compare.tree.borrow_mut().as_mut() {
                    if tree.refresh_pair(&rel_path) {
                        if let Some(page) = compare.folder_page.borrow().as_ref() {
                            page.set_tree(tree);
                        }
                    } else {
                        self.start_folder_scan(tab, &compare);
                    }
                }
            }
            FolderCompareEvent::SwapSides => self.compare_swap_sides_for(tab),
            FolderCompareEvent::CancelScan => {
                if let Some(cancel) = compare.scan_cancel.borrow_mut().take() {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            FolderCompareEvent::ToggleHidden(show) => {
                compare.show_hidden.set(show);
                self.start_folder_scan(tab, &compare);
            }
        }
    }

    fn ensure_compare_summary_page(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
    ) -> Rc<FolderCompareSummaryPage> {
        if let Some(page) = compare.summary_page.borrow().clone() {
            return page;
        }
        let page = FolderCompareSummaryPage::new();
        compare.stack.add_named(&page.root, Some("summary"));

        let connect_btn = |button: &gtk::Button, action: fn(&Rc<AppWindow>, &Rc<DocumentTab>)| {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            button.connect_clicked(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    action(&this, &tab);
                }
            });
        };
        connect_btn(&page.left_action_button, |this, tab| {
            this.compare_left_side_action_for(tab);
        });
        connect_btn(&page.right_action_button, |this, tab| {
            this.compare_right_side_action_for(tab);
        });
        connect_btn(&page.close_button, |this, tab| {
            this.compare_close_review_for(tab);
        });

        *compare.summary_page.borrow_mut() = Some(page.clone());
        page
    }

    pub(super) fn open_folder_pair_summary(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        rel_path: &Path,
    ) {
        if let Some(prev) = compare.count_cancel.borrow_mut().take() {
            prev.store(true, Ordering::Relaxed);
        }

        let left_path = compare.left.borrow().join(rel_path);
        let right_path = compare.right.borrow().join(rel_path);
        let left_meta = probe_entry(&left_path);
        let right_meta = probe_entry(&right_path);

        if left_meta.is_none() && right_meta.is_none() {
            self.toast(ToastKind::Info, "Entry is no longer available.");
            if compare.summary_active() {
                self.compare_close_review_for(tab);
            }
            return;
        }

        let mut status = summary_status_for_sides(left_meta, right_meta);
        if status == CompareStatus::Different
            && let Some(tree) = compare.tree.borrow().as_ref()
            && find_node_status(&tree.nodes, rel_path) == Some(CompareStatus::BinaryDiffers)
        {
            status = CompareStatus::BinaryDiffers;
        }
        let node = folder_compare::CompareNode {
            name: file_label(rel_path),
            rel_path: rel_path.to_path_buf(),
            kind_left: left_meta.map(|m| m.kind),
            kind_right: right_meta.map(|m| m.kind),
            size_left: left_meta.and_then(|m| m.size),
            size_right: right_meta.and_then(|m| m.size),
            mtime_left: left_meta.and_then(|m| m.mtime),
            mtime_right: right_meta.and_then(|m| m.mtime),
            status,
            children: Vec::new(),
        };
        let actions = row_side_actions(&node);
        let busy = compare.copy_in_flight.borrow().contains(rel_path);

        let page = self.ensure_compare_summary_page(tab, compare);
        page.set_paths(&left_path, &right_path);

        let make_summary = |path: &Path, meta: EntryMeta| {
            let too_large_note =
                status == CompareStatus::TooLarge && meta.size.is_some_and(|s| s > MAX_OPEN_BYTES);
            let mut summary = build_entry_summary(meta.kind, meta.size, too_large_note, None);
            if meta.kind == EntryKind::SymlinkFile
                && let Ok(target) = fs::read_link(path)
            {
                summary = summary.with_symlink_target(&target.display().to_string());
            }
            if status == CompareStatus::BinaryDiffers && meta.kind.is_file_like() {
                summary = summary.with_extra_note("Binary or non-UTF-8 file");
            }
            summary
        };
        let left_summary = left_meta.map(|meta| make_summary(&left_path, meta));
        let right_summary = right_meta.map(|meta| make_summary(&right_path, meta));

        page.set_left_side(left_summary.as_ref(), left_meta.and_then(|m| m.mtime));
        page.set_right_side(right_summary.as_ref(), right_meta.and_then(|m| m.mtime));
        page.set_actions(actions, busy);

        compare.session.borrow_mut().take();
        *compare.active_rel_path.borrow_mut() = Some(rel_path.to_path_buf());
        *compare.row_view.borrow_mut() = Some(RowViewState {
            rel_path: rel_path.to_path_buf(),
            actions,
        });
        compare.stack.set_visible_child_name("summary");
        if self.is_active_tab(tab) {
            page.root.grab_focus();
        }
        tab.update_tab_page();
        self.reconcile_tab_chrome(tab);

        let count_left = left_meta.is_some_and(|m| m.kind == EntryKind::Dir);
        let count_right = right_meta.is_some_and(|m| m.kind == EntryKind::Dir);
        if count_left || count_right {
            let cancel = Arc::new(AtomicBool::new(false));
            *compare.count_cancel.borrow_mut() = Some(cancel.clone());
            let (tx, rx) = mpsc::channel::<(bool, FolderCount)>();
            let cancel_bg = cancel.clone();
            let left_dir = left_path;
            let right_dir = right_path;
            thread::spawn(move || {
                if count_left
                    && let Some(count) =
                        count_folder_contents(&left_dir, DEFAULT_MAX_SCAN_ENTRIES, &cancel_bg)
                {
                    let _ = tx.send((true, count));
                }
                if count_right
                    && let Some(count) =
                        count_folder_contents(&right_dir, DEFAULT_MAX_SCAN_ENTRIES, &cancel_bg)
                {
                    let _ = tx.send((false, count));
                }
            });

            let expected_rel = rel_path.to_path_buf();
            let weak_compare = Rc::downgrade(compare);
            let this_cancel = cancel;
            glib::timeout_add_local(Duration::from_millis(30), move || {
                let Some(compare) = weak_compare.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let is_current = compare
                    .count_cancel
                    .borrow()
                    .as_ref()
                    .is_some_and(|c| Arc::ptr_eq(c, &this_cancel));
                if !is_current || !compare.summary_active() {
                    return glib::ControlFlow::Break;
                }
                let matches_rel = compare
                    .row_view
                    .borrow()
                    .as_ref()
                    .is_some_and(|rv| rv.rel_path == expected_rel);
                if !matches_rel {
                    return glib::ControlFlow::Break;
                }
                loop {
                    match rx.try_recv() {
                        Ok((is_left, count)) => {
                            if let Some(page) = compare.summary_page.borrow().as_ref() {
                                page.update_folder_count(is_left, &count);
                            }
                        }
                        Err(TryRecvError::Empty) => return glib::ControlFlow::Continue,
                        Err(TryRecvError::Disconnected) => {
                            compare.count_cancel.borrow_mut().take();
                            return glib::ControlFlow::Break;
                        }
                    }
                }
            });
        }
    }

    fn sync_row_view_busy(&self, compare: &CompareTabState, rel_path: &Path) {
        let busy = compare.copy_in_flight.borrow().contains(rel_path);
        if compare.summary_active()
            && let Some(rv) = compare.row_view.borrow().as_ref()
            && rv.rel_path == rel_path
            && let Some(page) = compare.summary_page.borrow().as_ref()
        {
            page.set_actions(rv.actions, busy);
        }
        if compare.review_active()
            && compare.active_rel_path.borrow().as_deref() == Some(rel_path)
            && let Some(page) = compare.diff_page.borrow().as_ref()
        {
            let actions = self.current_one_sided_actions(compare);
            page.set_side_actions(actions, busy);
        }
    }

    fn current_one_sided_actions(&self, compare: &CompareTabState) -> RowSideActions {
        let (left_version, right_version) = match compare.review_target.borrow().as_ref() {
            Some(ReviewTarget::FilePair {
                left_version,
                right_version,
                ..
            }) => (*left_version, *right_version),
            _ => return RowSideActions::default(),
        };
        match (left_version.is_some(), right_version.is_some()) {
            (true, false) => RowSideActions {
                left: Some(SideAction::DeleteFile),
                right: Some(SideAction::CopyToRight),
            },
            (false, true) => RowSideActions {
                left: Some(SideAction::CopyToLeft),
                right: Some(SideAction::DeleteFile),
            },
            _ => RowSideActions::default(),
        }
    }

    pub(super) fn compare_left_side_action_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        let target = if compare.summary_active() {
            compare
                .row_view
                .borrow()
                .as_ref()
                .and_then(|rv| rv.actions.left.map(|a| (rv.rel_path.clone(), a)))
        } else if compare.review_active() {
            compare.active_rel_path.borrow().clone().and_then(|rel| {
                self.current_one_sided_actions(&compare)
                    .left
                    .map(|a| (rel, a))
            })
        } else {
            None
        };
        if let Some((rel_path, action)) = target {
            self.execute_side_action_for(tab, &compare, &rel_path, action);
        }
    }

    pub(super) fn compare_right_side_action_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        let target = if compare.summary_active() {
            compare
                .row_view
                .borrow()
                .as_ref()
                .and_then(|rv| rv.actions.right.map(|a| (rv.rel_path.clone(), a)))
        } else if compare.review_active() {
            compare.active_rel_path.borrow().clone().and_then(|rel| {
                self.current_one_sided_actions(&compare)
                    .right
                    .map(|a| (rel, a))
            })
        } else {
            None
        };
        if let Some((rel_path, action)) = target {
            self.execute_side_action_for(tab, &compare, &rel_path, action);
        }
    }

    fn execute_side_action_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        rel_path: &Path,
        action: SideAction,
    ) {
        if compare.copy_in_flight.borrow().contains(rel_path) {
            return;
        }
        match action {
            SideAction::CopyToRight | SideAction::OverwriteRight => {
                self.copy_folder_compare_entry(tab, compare, rel_path, true, false, true);
            }
            SideAction::CopyToLeft | SideAction::OverwriteLeft => {
                self.copy_folder_compare_entry(tab, compare, rel_path, false, false, true);
            }
            SideAction::DeleteFile | SideAction::DeleteFolder => {
                self.confirm_delete_side_entry(tab, compare, rel_path, action);
            }
        }
    }

    fn confirm_delete_side_entry(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        rel_path: &Path,
        action: SideAction,
    ) {
        let left_path = compare.left.borrow().join(rel_path);
        let right_path = compare.right.borrow().join(rel_path);
        let (target_path, side) = if fs::symlink_metadata(&left_path).is_ok() {
            (left_path, "left")
        } else if fs::symlink_metadata(&right_path).is_ok() {
            (right_path, "right")
        } else {
            self.toast(ToastKind::Info, "Entry is no longer available.");
            self.compare_close_review_for(tab);
            return;
        };

        let is_folder = action == SideAction::DeleteFolder;
        let heading = if is_folder {
            "Delete Folder"
        } else {
            "Delete File"
        };
        let noun = if is_folder { "folder" } else { "file" };
        let name = file_label(rel_path);
        let body = format!("Move {noun} {name} on the {side} side to Trash?");

        let this = self.clone();
        let tab = tab.clone();
        let compare = compare.clone();
        dialogs::ask(
            &self.window,
            heading,
            &body,
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("trash", "Move to Trash"),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response != "trash" {
                    return;
                }
                if let Err(err) =
                    gtk::gio::File::for_path(&target_path).trash(None::<&gtk::gio::Cancellable>)
                {
                    let err_title = if is_folder {
                        "Could not move folder to Trash"
                    } else {
                        "Could not move file to Trash"
                    };
                    this.show_error(err_title, &err.to_string());
                    return;
                }
                this.compare_close_review_for(&tab);
                this.start_folder_scan(&tab, &compare);
            },
        );
    }

    fn copy_folder_compare_entry(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        rel_path: &Path,
        to_right: bool,
        skip_confirm: bool,
        close_row_view_on_success: bool,
    ) {
        if compare.copy_in_flight.borrow().contains(rel_path) {
            return;
        }
        let left = compare.left.borrow().clone();
        let right = compare.right.borrow().clone();
        let (src_root, dst_root, err_title) = if to_right {
            (left, right, "Could not copy to right")
        } else {
            (right, left, "Could not copy to left")
        };
        let src = src_root.join(rel_path);
        let dst = dst_root.join(rel_path);
        let exists = std::fs::symlink_metadata(&dst).is_ok();
        if !exists {
            self.run_folder_compare_copy(
                tab,
                compare,
                src_root,
                dst_root,
                rel_path,
                false,
                err_title,
                close_row_view_on_success,
            );
            return;
        }
        if skip_confirm {
            self.run_folder_compare_copy(
                tab,
                compare,
                src_root,
                dst_root,
                rel_path,
                true,
                err_title,
                close_row_view_on_success,
            );
            return;
        }

        let src_kind = probe_entry(&src).map(|m| m.kind);
        let dst_kind = probe_entry(&dst).map(|m| m.kind);
        let dst_noun = entry_noun(dst_kind);
        let src_noun = entry_noun(src_kind);
        let heading = match dst_kind {
            Some(EntryKind::Dir) => "Overwrite existing folder?",
            Some(EntryKind::File | EntryKind::SymlinkFile) => "Overwrite existing file?",
            _ => "Overwrite existing entry?",
        };
        let name = rel_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("This item");
        let (dst_side, src_side) = if to_right {
            ("right", "left")
        } else {
            ("left", "right")
        };
        let body = format!(
            "Overwrite {dst_noun} {name} on the {dst_side} side with the {src_noun} from the {src_side} side?"
        );
        let this = self.clone();
        let tab = tab.clone();
        let compare = compare.clone();
        let rel_path = rel_path.to_path_buf();
        dialogs::ask(
            &self.window,
            heading,
            &body,
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("overwrite", "Overwrite"),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response == "overwrite" {
                    this.run_folder_compare_copy(
                        &tab,
                        &compare,
                        src_root,
                        dst_root,
                        &rel_path,
                        true,
                        err_title,
                        close_row_view_on_success,
                    );
                }
            },
        );
    }

    fn batch_copy_folder_compare_entries(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        rel_paths: &[PathBuf],
        to_right: bool,
        skip_confirm: bool,
    ) {
        let Some(tree) = compare.tree.borrow().clone() else {
            return;
        };
        let mut flat = Vec::new();
        folder_compare::flatten_compare_nodes(&tree.nodes, &mut flat);
        let selected: BTreeSet<PathBuf> = rel_paths.iter().cloned().collect();
        let reserved = compare.copy_in_flight.borrow();
        let candidates =
            folder_compare::plan_batch_candidates(&flat, &selected, to_right, &reserved);
        if candidates.is_empty() {
            return;
        }
        let dst_root = if to_right {
            compare.right.borrow().clone()
        } else {
            compare.left.borrow().clone()
        };
        let items: Vec<PlannedBatchItem> = candidates
            .into_iter()
            .map(|node| {
                let dst = dst_root.join(&node.rel_path);
                let replace = fs::symlink_metadata(&dst).is_ok();
                PlannedBatchItem {
                    rel_path: node.rel_path.clone(),
                    replace,
                }
            })
            .collect();
        drop(reserved);

        if items.len() == 1 {
            let item = &items[0];
            self.copy_folder_compare_entry(
                tab,
                compare,
                &item.rel_path,
                to_right,
                skip_confirm,
                false,
            );
            return;
        }

        let overwrites = items.iter().filter(|i| i.replace).count();
        if skip_confirm || overwrites == 0 {
            self.start_planned_batch(tab, compare, to_right, items, true);
            return;
        }

        let total = items.len();
        let (src_side, dst_side) = if to_right {
            ("left", "right")
        } else {
            ("right", "left")
        };
        let heading = if overwrites == 1 {
            format!("Overwrite 1 entry on the {dst_side}?")
        } else {
            format!("Overwrite {overwrites} entries on the {dst_side}?")
        };
        let verb = if overwrites == 1 {
            "already exists"
        } else {
            "already exist"
        };
        let body = format!(
            "Copy {total} selected entries from the {src_side} side to the {dst_side}. {overwrites} {verb} and will be overwritten."
        );
        let this = self.clone();
        let tab = tab.clone();
        let compare = compare.clone();
        dialogs::ask(
            &self.window,
            &heading,
            &body,
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("overwrite", "Overwrite"),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response == "overwrite" {
                    this.start_planned_batch(&tab, &compare, to_right, items, true);
                }
            },
        );
    }

    /// Deterministic seam for executing a planned batch copy with an explicit
    /// confirmation decision (`confirmed`).
    pub(super) fn start_planned_batch(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        to_right: bool,
        items: Vec<PlannedBatchItem>,
        confirmed: bool,
    ) -> bool {
        if !confirmed || items.is_empty() {
            return false;
        }
        {
            let reserved = compare.copy_in_flight.borrow();
            if items.iter().any(|item| {
                reserved
                    .iter()
                    .any(|res| folder_compare::paths_overlap(&item.rel_path, res))
            }) {
                return false;
            }
        }
        let paths: Vec<PathBuf> = items.iter().map(|i| i.rel_path.clone()).collect();
        let batch_id = compare.next_batch_id.get().wrapping_add(1);
        compare.next_batch_id.set(batch_id);
        {
            let mut in_flight = compare.copy_in_flight.borrow_mut();
            for p in &paths {
                in_flight.insert(p.clone());
            }
        }
        *compare.active_batch.borrow_mut() = Some(ActiveBatchCopy {
            id: batch_id,
            paths: paths.clone(),
        });
        for p in &paths {
            self.sync_row_view_busy(compare, p);
        }

        let (src_root, dst_root) = if to_right {
            (
                compare.left.borrow().clone(),
                compare.right.borrow().clone(),
            )
        } else {
            (
                compare.right.borrow().clone(),
                compare.left.borrow().clone(),
            )
        };
        let total = items.len();
        enum BatchMsg {
            Progress {
                current: usize,
                total: usize,
            },
            Done {
                changed_any: bool,
                failures: Vec<(PathBuf, String)>,
            },
        }
        let (tx, rx) = mpsc::channel::<BatchMsg>();
        thread::spawn(move || {
            let mut changed_any = false;
            let mut failures = Vec::new();
            for (idx, item) in items.into_iter().enumerate() {
                let _ = tx.send(BatchMsg::Progress {
                    current: idx + 1,
                    total,
                });
                let result = if item.replace {
                    folder_compare::replace_side_entry(&src_root, &dst_root, &item.rel_path)
                } else {
                    folder_compare::copy_side_entry(&src_root, &dst_root, &item.rel_path)
                };
                match result {
                    Ok(()) => changed_any = true,
                    Err(err) => failures.push((item.rel_path, err.to_string())),
                }
            }
            let _ = tx.send(BatchMsg::Done {
                changed_any,
                failures,
            });
        });

        let started = Instant::now();
        let mut showed_busy = false;
        let mut last_current = 1usize;
        let weak_this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let weak_compare = Rc::downgrade(compare);
        let err_title = if to_right {
            "Some entries could not be copied to right"
        } else {
            "Some entries could not be copied to left"
        };
        glib::timeout_add_local(Duration::from_millis(30), move || {
            let (Some(this), Some(tab), Some(compare)) = (
                weak_this.upgrade(),
                weak_tab.upgrade(),
                weak_compare.upgrade(),
            ) else {
                return glib::ControlFlow::Break;
            };
            loop {
                match rx.try_recv() {
                    Ok(BatchMsg::Progress { current, total }) => {
                        last_current = current;
                        if showed_busy || started.elapsed() >= PROGRESS_DELAY {
                            showed_busy = true;
                            if let Some(page) = compare.folder_page.borrow().as_ref() {
                                page.set_batch_progress(Some((current, total)));
                            }
                        }
                    }
                    Ok(BatchMsg::Done {
                        changed_any,
                        failures,
                    }) => {
                        release_batch(&compare, batch_id);
                        for p in &paths {
                            this.sync_row_view_busy(&compare, p);
                        }
                        if let Some(page) = compare.folder_page.borrow().as_ref() {
                            page.set_batch_progress(None);
                            if !compare.copy_in_flight.borrow().is_empty() {
                                page.set_copying(true);
                            }
                        }
                        if changed_any {
                            this.start_folder_scan(&tab, &compare);
                        }
                        if !failures.is_empty() {
                            let details: Vec<String> = failures
                                .into_iter()
                                .map(|(p, e)| format!("{}: {e}", p.display()))
                                .collect();
                            this.show_error(err_title, &details.join("\n"));
                        }
                        return glib::ControlFlow::Break;
                    }
                    Err(TryRecvError::Empty) => {
                        if !showed_busy && started.elapsed() >= PROGRESS_DELAY {
                            showed_busy = true;
                            if let Some(page) = compare.folder_page.borrow().as_ref() {
                                page.set_batch_progress(Some((last_current, total)));
                            }
                        }
                        return glib::ControlFlow::Continue;
                    }
                    Err(TryRecvError::Disconnected) => {
                        release_batch(&compare, batch_id);
                        for p in &paths {
                            this.sync_row_view_busy(&compare, p);
                        }
                        if let Some(page) = compare.folder_page.borrow().as_ref() {
                            page.set_batch_progress(None);
                            if !compare.copy_in_flight.borrow().is_empty() {
                                page.set_copying(true);
                            }
                        }
                        return glib::ControlFlow::Break;
                    }
                }
            }
        });
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn run_folder_compare_copy(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        src_root: PathBuf,
        dst_root: PathBuf,
        rel_path: &Path,
        replace: bool,
        err_title: &'static str,
        close_row_view_on_success: bool,
    ) {
        if !compare
            .copy_in_flight
            .borrow_mut()
            .insert(rel_path.to_path_buf())
        {
            return;
        }
        self.sync_row_view_busy(compare, rel_path);

        let rel = rel_path.to_path_buf();
        let (tx, rx) = mpsc::channel::<std::io::Result<()>>();
        thread::spawn(move || {
            let result = if replace {
                folder_compare::replace_side_entry(&src_root, &dst_root, &rel)
            } else {
                folder_compare::copy_side_entry(&src_root, &dst_root, &rel)
            };
            let _ = tx.send(result);
        });

        let started = Instant::now();
        let mut showed_busy = false;
        let rel_key = rel_path.to_path_buf();
        let weak_this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let weak_compare = Rc::downgrade(compare);
        glib::timeout_add_local(Duration::from_millis(30), move || {
            let (Some(this), Some(tab), Some(compare)) = (
                weak_this.upgrade(),
                weak_tab.upgrade(),
                weak_compare.upgrade(),
            ) else {
                return glib::ControlFlow::Break;
            };
            match rx.try_recv() {
                Ok(result) => {
                    compare.copy_in_flight.borrow_mut().remove(&rel_key);
                    this.sync_row_view_busy(&compare, &rel_key);
                    let still_copying = !compare.copy_in_flight.borrow().is_empty();
                    if let Some(page) = compare.folder_page.borrow().as_ref() {
                        page.set_copying(still_copying);
                    }
                    match result {
                        Ok(()) => {
                            if close_row_view_on_success
                                && (compare.summary_active() || compare.review_active())
                                && compare.active_rel_path.borrow().as_deref()
                                    == Some(rel_key.as_path())
                            {
                                this.compare_close_review_for(&tab);
                            }
                            this.start_folder_scan(&tab, &compare);
                        }
                        Err(err) => this.show_error(err_title, &err.to_string()),
                    }
                    glib::ControlFlow::Break
                }
                Err(TryRecvError::Empty) => {
                    if !showed_busy && started.elapsed() >= PROGRESS_DELAY {
                        showed_busy = true;
                        if let Some(page) = compare.folder_page.borrow().as_ref() {
                            page.set_copying(true);
                        }
                    }
                    glib::ControlFlow::Continue
                }
                Err(TryRecvError::Disconnected) => {
                    compare.copy_in_flight.borrow_mut().remove(&rel_key);
                    this.sync_row_view_busy(&compare, &rel_key);
                    let still_copying = !compare.copy_in_flight.borrow().is_empty();
                    if let Some(page) = compare.folder_page.borrow().as_ref() {
                        page.set_copying(still_copying);
                    }
                    glib::ControlFlow::Break
                }
            }
        });
    }

    fn start_folder_scan(self: &Rc<Self>, tab: &Rc<DocumentTab>, compare: &Rc<CompareTabState>) {
        if let Some(prev) = compare.scan_cancel.borrow_mut().take() {
            prev.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *compare.scan_cancel.borrow_mut() = Some(cancel.clone());
        compare
            .stale_next_check
            .set(Instant::now() + STALE_CHECK_BASE_INTERVAL);

        let left = compare.left.borrow().clone();
        let right = compare.right.borrow().clone();
        let options = ScanOptions {
            show_hidden: compare.show_hidden.get(),
            ..ScanOptions::default()
        };

        if let Some(page) = compare.folder_page.borrow().as_ref() {
            page.set_stale(false);
        }

        enum ScanMsg {
            Progress(usize),
            Done(Result<CompareTree, ScanError>),
        }

        let started = Instant::now();
        let mut progress_shown = false;
        let mut last_count = 0usize;

        let (tx, rx) = mpsc::channel::<ScanMsg>();
        let cancel_bg = cancel.clone();
        thread::spawn(move || {
            let tx_prog = tx.clone();
            let result = folder_compare::scan_folders(&left, &right, options, &cancel_bg, |n| {
                let _ = tx_prog.send(ScanMsg::Progress(n));
            });
            let _ = tx.send(ScanMsg::Done(result));
        });

        let weak_this = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let weak_compare = Rc::downgrade(compare);
        let this_cancel = cancel;
        glib::timeout_add_local(Duration::from_millis(30), move || {
            let (Some(this), Some(tab), Some(compare)) = (
                weak_this.upgrade(),
                weak_tab.upgrade(),
                weak_compare.upgrade(),
            ) else {
                return glib::ControlFlow::Break;
            };
            // Drop stale pollers if another scan started.
            let is_current = compare
                .scan_cancel
                .borrow()
                .as_ref()
                .is_some_and(|c| Arc::ptr_eq(c, &this_cancel));
            if !is_current {
                return glib::ControlFlow::Break;
            }
            loop {
                match rx.try_recv() {
                    Ok(ScanMsg::Progress(n)) => {
                        last_count = n;
                        if progress_shown || started.elapsed() >= PROGRESS_DELAY {
                            progress_shown = true;
                            if let Some(page) = compare.folder_page.borrow().as_ref() {
                                page.set_scanning(Some(n));
                            }
                        }
                    }
                    Ok(ScanMsg::Done(result)) => {
                        compare.scan_cancel.borrow_mut().take();
                        match result {
                            Ok(tree) => {
                                if let Some(page) = compare.folder_page.borrow().as_ref() {
                                    page.set_tree(&tree);
                                }
                                *compare.tree.borrow_mut() = Some(tree);
                            }
                            Err(ScanError::Cancelled) => {
                                if let Some(page) = compare.folder_page.borrow().as_ref() {
                                    page.set_scanning(None);
                                }
                            }
                            Err(err) => {
                                if let Some(page) = compare.folder_page.borrow().as_ref() {
                                    page.set_scanning(None);
                                    page.set_error(Some(&err.to_string()));
                                } else {
                                    this.show_error("Folder compare failed", &err.to_string());
                                }
                            }
                        }
                        let _ = tab;
                        return glib::ControlFlow::Break;
                    }
                    Err(TryRecvError::Empty) => {
                        if !progress_shown && started.elapsed() >= PROGRESS_DELAY {
                            progress_shown = true;
                            if let Some(page) = compare.folder_page.borrow().as_ref() {
                                page.set_scanning(Some(last_count));
                            }
                        }
                        return glib::ControlFlow::Continue;
                    }
                    Err(TryRecvError::Disconnected) => {
                        compare.scan_cancel.borrow_mut().take();
                        if let Some(page) = compare.folder_page.borrow().as_ref() {
                            page.set_scanning(None);
                        }
                        return glib::ControlFlow::Break;
                    }
                }
            }
        });
    }

    pub(super) fn open_folder_pair_file(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        rel_path: &Path,
    ) {
        let left_path = compare.left.borrow().join(rel_path);
        let right_path = compare.right.borrow().join(rel_path);
        let left_exists = fs::symlink_metadata(&left_path).is_ok();
        let right_exists = fs::symlink_metadata(&right_path).is_ok();

        let (left_text, left_mtime, left_version, right_text, right_mtime, right_version) =
            match (left_exists, right_exists) {
                (true, true) => {
                    if let Err(refined) = classify_opened_pair(&left_path, &right_path) {
                        if let Some(tree) = compare.tree.borrow_mut().as_mut() {
                            tree.set_node_status(rel_path, refined);
                            if let Some(page) = compare.folder_page.borrow().as_ref() {
                                page.set_tree(tree);
                            }
                        }
                        let message = match refined {
                            CompareStatus::TooLarge => "One of the files exceeds the 16 MiB limit.",
                            CompareStatus::BinaryDiffers => {
                                "Binary or non-UTF-8 files cannot be reviewed."
                            }
                            _ => "One of the files could not be read.",
                        };
                        self.toast(ToastKind::Info, message);
                        return;
                    }
                    let (lt, lm, lv) =
                        match fsutil::read_utf8_limited_with_meta(&left_path, MAX_OPEN_BYTES) {
                            Ok(data) => data,
                            Err(err) => {
                                self.show_error("Could not read left file", &err.to_string());
                                return;
                            }
                        };
                    let (rt, rm, rv) =
                        match fsutil::read_utf8_limited_with_meta(&right_path, MAX_OPEN_BYTES) {
                            Ok(data) => data,
                            Err(err) => {
                                self.show_error("Could not read right file", &err.to_string());
                                return;
                            }
                        };
                    (lt, Some(lm), Some(lv), rt, Some(rm), Some(rv))
                }
                (true, false) => {
                    let (lt, lm, lv) =
                        match fsutil::read_utf8_limited_with_meta(&left_path, MAX_OPEN_BYTES) {
                            Ok(data) => data,
                            Err(fsutil::ReadError::TooLarge { .. }) => {
                                self.toast(ToastKind::Info, "The file exceeds the 16 MiB limit.");
                                return;
                            }
                            Err(fsutil::ReadError::NotUtf8 | fsutil::ReadError::NulByte) => {
                                self.toast(
                                    ToastKind::Info,
                                    "Binary or non-UTF-8 files cannot be reviewed.",
                                );
                                return;
                            }
                            Err(err) => {
                                self.show_error("Could not read left file", &err.to_string());
                                return;
                            }
                        };
                    (lt, Some(lm), Some(lv), String::new(), None, None)
                }
                (false, true) => {
                    let (rt, rm, rv) =
                        match fsutil::read_utf8_limited_with_meta(&right_path, MAX_OPEN_BYTES) {
                            Ok(data) => data,
                            Err(fsutil::ReadError::TooLarge { .. }) => {
                                self.toast(ToastKind::Info, "The file exceeds the 16 MiB limit.");
                                return;
                            }
                            Err(fsutil::ReadError::NotUtf8 | fsutil::ReadError::NulByte) => {
                                self.toast(
                                    ToastKind::Info,
                                    "Binary or non-UTF-8 files cannot be reviewed.",
                                );
                                return;
                            }
                            Err(err) => {
                                self.show_error("Could not read right file", &err.to_string());
                                return;
                            }
                        };
                    (String::new(), None, None, rt, Some(rm), Some(rv))
                }
                (false, false) => {
                    self.toast(ToastKind::Info, "One of the files could not be read.");
                    return;
                }
            };

        compare.left_mtime.set(left_mtime);
        compare.right_mtime.set(right_mtime);
        *compare.original_left_text.borrow_mut() = left_text.clone();
        *compare.active_rel_path.borrow_mut() = Some(rel_path.to_path_buf());
        *compare.review_target.borrow_mut() = Some(ReviewTarget::FilePair {
            left: left_path,
            right: right_path,
            left_version,
            right_version,
            original_right_text: right_text.clone(),
        });

        self.show_compare_review(tab, compare, right_text, left_text);
        tab.update_tab_page();
        self.reconcile_tab_chrome(tab);
    }

    /// Open a Compare Files tab for `(left, right)`, focusing the existing tab
    /// if the unordered canonical pair `{left, right}` is already open. If the
    /// files are identical, still open the comparison tab and show a neutral
    /// **Files are identical** toast.
    pub(super) fn open_file_pair_compare(
        self: &Rc<Self>,
        left: &Path,
        right: &Path,
    ) -> Option<Rc<DocumentTab>> {
        let left_canonical = match fs::canonicalize(left) {
            Ok(path) => path,
            Err(err) => {
                self.show_error("Could not open left file", &err.to_string());
                return None;
            }
        };
        let right_canonical = match fs::canonicalize(right) {
            Ok(path) => path,
            Err(err) => {
                self.show_error("Could not open right file", &err.to_string());
                return None;
            }
        };
        if left_canonical == right_canonical {
            self.toast(ToastKind::Warning, "Cannot compare a file with itself");
            return None;
        }

        let existing_id = self
            .workspace
            .borrow()
            .tab_for_pair(&left_canonical, &right_canonical);
        if let Some(id) = existing_id {
            if let Some(existing) = self.tab_by_id(id) {
                self.record_recent_comparison(CompareKind::File, &left_canonical, &right_canonical);
                self.tab_view.set_selected_page(existing.page());
                self.schedule_focus_compare_tab(&existing);
                return Some(existing);
            }
            if let Some(shell) = self.shell_by_id(id) {
                self.record_recent_comparison(CompareKind::File, &left_canonical, &right_canonical);
                self.tab_view.set_selected_page(&shell.page);
                self.materialize_selected();
                if let Some(live) = self.tab_by_id(id) {
                    self.schedule_focus_compare_tab(&live);
                    return Some(live);
                }
                return None;
            }
        }

        let (left_text, left_mtime, left_version) =
            match fsutil::read_utf8_limited_with_meta(&left_canonical, MAX_OPEN_BYTES) {
                Ok(data) => data,
                Err(err) => {
                    self.show_error("Could not read left file", &err.to_string());
                    return None;
                }
            };
        let (right_text, right_mtime, right_version) =
            match fsutil::read_utf8_limited_with_meta(&right_canonical, MAX_OPEN_BYTES) {
                Ok(data) => data,
                Err(err) => {
                    self.show_error("Could not read right file", &err.to_string());
                    return None;
                }
            };

        let identical = left_text == right_text;

        let tab = if let Some(empty) = self
            .tabs
            .borrow()
            .iter()
            .find(|t| t.is_empty_untitled())
            .cloned()
        {
            empty
        } else {
            let sort_name = compare_pair_display_name(&left_canonical, &right_canonical);
            self.create_tab_with_key(|id| TabSortKey::for_name(&sort_name, id))
        };

        let pair_result = self.workspace.borrow_mut().set_pair(
            tab.id,
            Some((left_canonical.clone(), right_canonical.clone())),
        );
        if let Err(owner) = pair_result
            && let Some(existing) = self.tab_by_id(owner)
        {
            self.tab_view.set_selected_page(existing.page());
            self.schedule_focus_compare_tab(&existing);
            return Some(existing);
        }

        self.record_recent_comparison(CompareKind::File, &left_canonical, &right_canonical);
        let compare = self.build_compare_tab_state(
            &tab,
            left_canonical,
            right_canonical,
            Some(left_mtime),
            Some(right_mtime),
            left_text.clone(),
            left_version,
            right_version,
            right_text.clone(),
        );
        tab.stack.add_named(&compare.stack, Some("compare"));
        // Choose `"compare"` without a transition and before selecting the tab
        // so neither a fresh tab nor a reused empty untitled tab crossfades
        // from the editor surface.
        tab.stack
            .set_visible_child_full("compare", gtk::StackTransitionType::None);
        *tab.compare.borrow_mut() = Some(compare.clone());

        self.show_compare_review(&tab, &compare, right_text, left_text);
        tab.update_tab_page();
        self.tab_view.set_selected_page(tab.page());
        if self.is_active_tab(&tab)
            && let Some(page) = compare.diff_page.borrow().as_ref()
        {
            page.focus_active_view();
        }
        self.reconcile_tab_chrome(&tab);
        self.schedule_focus_compare_tab(&tab);
        if identical {
            self.toast(ToastKind::Info, "Files are identical");
        }
        Some(tab)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_compare_tab_state(
        self: &Rc<Self>,
        _tab: &Rc<DocumentTab>,
        left: PathBuf,
        right: PathBuf,
        left_mtime: Option<std::time::SystemTime>,
        right_mtime: Option<std::time::SystemTime>,
        left_text: String,
        left_version: FileVersion,
        right_version: FileVersion,
        right_text: String,
    ) -> Rc<CompareTabState> {
        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::None);
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let target = ReviewTarget::FilePair {
            left: left.clone(),
            right: right.clone(),
            left_version: Some(left_version),
            right_version: Some(right_version),
            original_right_text: right_text,
        };

        Rc::new(CompareTabState {
            left: RefCell::new(left),
            right: RefCell::new(right),
            left_mtime: Cell::new(left_mtime),
            right_mtime: Cell::new(right_mtime),
            original_left_text: RefCell::new(left_text),
            review_target: RefCell::new(Some(target)),
            session: RefCell::new(None),
            diff_page: RefCell::new(None),
            summary_page: RefCell::new(None),
            row_view: RefCell::new(None),
            stack,
            folder_page: RefCell::new(None),
            tree: RefCell::new(None),
            active_rel_path: RefCell::new(None),
            show_hidden: Cell::new(false),
            scan_cancel: RefCell::new(None),
            count_cancel: RefCell::new(None),
            copy_in_flight: RefCell::new(HashSet::new()),
            next_batch_id: Cell::new(0),
            active_batch: RefCell::new(None),
            stale_next_check: Cell::new(Instant::now() + STALE_CHECK_BASE_INTERVAL),
        })
    }

    fn ensure_compare_diff_page(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
    ) -> Rc<DiffPage> {
        if let Some(page) = compare.diff_page.borrow().clone() {
            return page;
        }
        let page = DiffPage::new(self.behavior.borrow().tab_width);
        page.set_toolbar_wording(ReviewToolbarWording::FILE_PAIR);
        compare.stack.add_named(&page.root, Some("review"));

        let connect_btn = |button: &gtk::Button, action: fn(&Rc<AppWindow>, &Rc<DocumentTab>)| {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            button.connect_clicked(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    action(&this, &tab);
                }
            });
        };
        connect_btn(&page.exit_button, |this, tab| {
            this.compare_on_exit_clicked_for(tab);
        });
        connect_btn(&page.inspect_button, |this, tab| {
            this.compare_toggle_inspection_for(tab);
        });
        connect_btn(&page.accept_button, |this, tab| {
            this.compare_accept_focused_for(tab);
        });
        connect_btn(&page.accept_all_button, |this, tab| {
            this.compare_accept_all_for(tab);
        });
        connect_btn(&page.left_side_button, |this, tab| {
            this.compare_left_side_action_for(tab);
        });
        connect_btn(&page.right_side_button, |this, tab| {
            this.compare_right_side_action_for(tab);
        });
        connect_btn(&page.undo_button, |this, tab| {
            this.compare_undo_accept_for(tab);
        });
        connect_btn(&page.swap_button, |this, tab| {
            this.compare_swap_sides_for(tab);
        });
        connect_btn(&page.previous_button, |this, tab| {
            this.compare_focus_relative_for(tab, -1);
        });
        connect_btn(&page.next_button, |this, tab| {
            this.compare_focus_relative_for(tab, 1);
        });

        Self::connect_diff_copy_signals(self, tab, &page);
        *compare.diff_page.borrow_mut() = Some(page.clone());
        page
    }

    fn show_compare_review(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
        right_text: String,
        left_text: String,
    ) {
        if let Some(prev) = compare.count_cancel.borrow_mut().take() {
            prev.store(true, Ordering::Relaxed);
        }
        compare.row_view.borrow_mut().take();
        let page = self.ensure_compare_diff_page(tab, compare);
        *compare.session.borrow_mut() = Some(DiffSession::new(right_text, left_text));
        self.update_compare_headers(compare, &page);
        page.begin_review();
        compare.stack.set_visible_child_name("review");
        self.render_compare_for(tab, compare);
        page.reset_scroll();
    }

    fn update_compare_headers(&self, compare: &CompareTabState, page: &DiffPage) {
        let (left, right, left_absent, right_absent) = match compare.review_target.borrow().as_ref()
        {
            Some(ReviewTarget::FilePair {
                left,
                right,
                left_version,
                right_version,
                ..
            }) => (
                left.clone(),
                right.clone(),
                left_version.is_none(),
                right_version.is_none(),
            ),
            _ => (
                compare.left.borrow().clone(),
                compare.right.borrow().clone(),
                false,
                false,
            ),
        };
        page.set_document_path(Some(&left));
        page.set_right_path(Some(&right));
        if left_absent {
            page.set_left_absent();
        } else {
            page.set_left_time(compare.left_mtime.get(), "Last saved");
        }
        if right_absent {
            page.set_right_absent();
        } else {
            page.set_right_time(compare.right_mtime.get(), "Last saved");
        }
        if left_absent || right_absent {
            let busy = compare
                .active_rel_path
                .borrow()
                .as_deref()
                .is_some_and(|rel| compare.copy_in_flight.borrow().contains(rel));
            let actions = self.current_one_sided_actions(compare);
            page.set_side_actions(actions, busy);
        } else {
            page.set_side_actions(RowSideActions::default(), false);
        }
        page.set_toolbar_wording(ReviewToolbarWording::FILE_PAIR);
    }

    fn render_compare_for(&self, tab: &DocumentTab, compare: &CompareTabState) {
        let Some(page) = compare.diff_page.borrow().clone() else {
            return;
        };
        let state = compare.session.borrow();
        let Some(session) = state.as_ref() else {
            return;
        };
        self.update_compare_headers(compare, &page);
        page.render(session);
        if self.is_active_tab(tab) {
            page.focus_active_view();
        }
    }

    fn change_compare_session_for(
        &self,
        tab: &DocumentTab,
        change: impl FnOnce(&mut DiffSession) -> bool,
    ) -> bool {
        let Some(compare) = tab.compare.borrow().clone() else {
            return false;
        };
        let changed = compare.session.borrow_mut().as_mut().is_some_and(change);
        if changed {
            self.render_compare_for(tab, &compare);
            self.update_title_for(tab);
        }
        changed
    }

    pub(super) fn compare_one_sided_copy_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        to_right: bool,
    ) {
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        if !compare.review_active() {
            return;
        }
        let actions = self.current_one_sided_actions(&compare);
        let expected = if to_right {
            SideAction::CopyToRight
        } else {
            SideAction::CopyToLeft
        };
        let actual = if to_right {
            actions.right
        } else {
            actions.left
        };
        if actual == Some(expected)
            && let Some(rel_path) = compare.active_rel_path.borrow().clone()
        {
            self.execute_side_action_for(tab, &compare, &rel_path, expected);
        }
    }

    pub(super) fn compare_accept_focused_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if self.compare_is_one_sided(tab) {
            self.compare_one_sided_copy_for(tab, true);
            return;
        }
        let mut error = None;
        self.change_compare_session_for(tab, |session| match session.accept_focused() {
            Ok(changed) => changed,
            Err(err) => {
                error = Some(err);
                false
            }
        });
        if let Some(err) = error {
            self.show_error("Could not accept change", &err);
        }
    }

    fn compare_is_one_sided(&self, tab: &DocumentTab) -> bool {
        tab.compare.borrow().as_ref().is_some_and(|compare| {
            matches!(
                compare.review_target.borrow().as_ref(),
                Some(ReviewTarget::FilePair {
                    left_version: None,
                    ..
                }) | Some(ReviewTarget::FilePair {
                    right_version: None,
                    ..
                })
            )
        })
    }

    pub(super) fn compare_accept_all_for(&self, tab: &DocumentTab) {
        self.change_compare_session_for(tab, DiffSession::accept_all);
    }

    pub(super) fn compare_undo_accept_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if self.compare_is_one_sided(tab) {
            self.compare_one_sided_copy_for(tab, false);
            return;
        }
        self.change_compare_session_for(tab, DiffSession::undo);
    }

    pub(super) fn compare_toggle_inspection_for(&self, tab: &DocumentTab) -> bool {
        if self.compare_is_one_sided(tab) {
            return false;
        }
        self.change_compare_session_for(tab, DiffSession::toggle_inspection)
    }

    pub(super) fn compare_focus_relative_for(&self, tab: &DocumentTab, direction: i32) {
        if self.compare_is_one_sided(tab) {
            return;
        }
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        let Some(page) = compare.diff_page.borrow().clone() else {
            return;
        };
        let previous = {
            let mut state = compare.session.borrow_mut();
            let Some(session) = state.as_mut() else {
                return;
            };
            let previous = (session.focus(), session.inline_focus());
            if !session.focus_relative(direction) {
                return;
            }
            previous
        };
        let state = compare.session.borrow();
        let session = state.as_ref().unwrap();
        if session.is_inspecting() {
            if (session.focus(), session.inline_focus()) != previous {
                page.render(session);
            }
        } else {
            let toolbar = DiffToolbarState::for_session(session);
            page.set_focus(session.diff(), session.focus(), toolbar.can_accept);
        }
    }

    fn compare_on_exit_clicked_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if tab.is_inspecting() && !tab.has_accepted_diff() {
            self.compare_toggle_inspection_for(tab);
        } else if !tab.has_accepted_diff() {
            self.compare_close_review_for(tab);
        } else {
            self.compare_confirm_for(tab, None);
        }
    }

    pub(super) fn compare_close_review_for(&self, tab: &DocumentTab) {
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        if let Some(prev) = compare.count_cancel.borrow_mut().take() {
            prev.store(true, Ordering::Relaxed);
        }
        if compare.folder_page.borrow().is_some() {
            let rv_rel = compare.row_view.borrow_mut().take().map(|rv| rv.rel_path);
            let rel = compare.active_rel_path.borrow_mut().take().or(rv_rel);
            compare.session.borrow_mut().take();
            compare.stack.set_visible_child_name("overview");
            if let Some(ref rel_path) = rel
                && let Some(tree) = compare.tree.borrow_mut().as_mut()
            {
                tree.refresh_pair(rel_path);
                if let Some(page) = compare.folder_page.borrow().as_ref() {
                    page.set_tree(tree);
                    page.select_next_diff(Some(rel_path));
                    page.focus_list();
                }
            } else if let Some(page) = compare.folder_page.borrow().as_ref() {
                page.focus_list();
            }
            tab.update_tab_page();
            self.reconcile_tab_chrome(tab);
            return;
        }
        self.tab_view.close_page(tab.page());
    }

    /// Re-read both files from disk (or rescan folders) and refresh.
    pub(super) fn compare_refresh_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        if compare.summary_active() {
            let rel = compare
                .row_view
                .borrow()
                .as_ref()
                .map(|rv| rv.rel_path.clone());
            if let Some(rel_path) = rel {
                let left_path = compare.left.borrow().join(&rel_path);
                let right_path = compare.right.borrow().join(&rel_path);
                let status =
                    summary_status_for_sides(probe_entry(&left_path), probe_entry(&right_path));
                match status {
                    CompareStatus::Different => {
                        self.open_folder_pair_file(tab, &compare, &rel_path);
                    }
                    CompareStatus::Identical | CompareStatus::Unreadable => {
                        self.compare_close_review_for(tab);
                    }
                    _ => {
                        self.open_folder_pair_summary(tab, &compare, &rel_path);
                    }
                }
            }
            return;
        }
        if compare.folder_page.borrow().is_some() && !compare.review_active() {
            self.start_folder_scan(tab, &compare);
            return;
        }
        if compare.folder_page.borrow().is_some() {
            let active_rel = compare.active_rel_path.borrow().clone();
            if let Some(rel) = active_rel {
                self.open_folder_pair_file(tab, &compare, &rel);
                return;
            }
        }
        let left = compare.left.borrow().clone();
        let right = compare.right.borrow().clone();
        let left_data = match read_optional_compare_side(&left) {
            Ok(data) => data,
            Err(err) => {
                self.show_error("Could not read left file", &err.to_string());
                return;
            }
        };
        let right_data = match read_optional_compare_side(&right) {
            Ok(data) => data,
            Err(err) => {
                self.show_error("Could not read right file", &err.to_string());
                return;
            }
        };
        if left_data.is_none() && right_data.is_none() {
            self.toast(ToastKind::Warning, "Both compared files are unavailable");
            return;
        }
        let (left_text, left_mtime, left_version) = match left_data {
            Some((text, mtime, version)) => (text, Some(mtime), Some(version)),
            None => (String::new(), None, None),
        };
        let (right_text, right_mtime, right_version) = match right_data {
            Some((text, mtime, version)) => (text, Some(mtime), Some(version)),
            None => (String::new(), None, None),
        };
        compare.left_mtime.set(left_mtime);
        compare.right_mtime.set(right_mtime);
        *compare.original_left_text.borrow_mut() = left_text.clone();
        *compare.review_target.borrow_mut() = Some(ReviewTarget::FilePair {
            left,
            right,
            left_version,
            right_version,
            original_right_text: right_text.clone(),
        });
        self.show_compare_review(tab, &compare, right_text, left_text);
        tab.update_tab_page();
        self.reconcile_tab_chrome(tab);
    }

    /// Swap left and right sides at the tab level, confirming discard if
    /// uncommitted accepts exist in the review.
    pub(super) fn compare_swap_sides_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if tab.has_accepted_diff() {
            self.confirm_discard_review_for(tab, AfterDiscardReview::SwapSides);
        } else {
            self.compare_swap_sides_confirmed_for(tab);
        }
    }

    pub(super) fn compare_swap_sides_confirmed_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        if compare.summary_active() {
            return;
        }
        let new_left = compare.right.borrow().clone();
        let new_right = compare.left.borrow().clone();
        *compare.left.borrow_mut() = new_left.clone();
        *compare.right.borrow_mut() = new_right.clone();

        if let Some(tree) = compare.tree.borrow_mut().as_mut() {
            tree.swap_sides();
            if let Some(page) = compare.folder_page.borrow().as_ref() {
                page.set_tree(tree);
            }
        } else if let Some(page) = compare.folder_page.borrow().as_ref() {
            page.set_roots(&new_left, &new_right);
        }

        if compare.folder_page.borrow().is_some() && !compare.review_active() {
            tab.update_tab_page();
            self.reconcile_tab_chrome(tab);
            return;
        }

        let prev_left_mtime = compare.left_mtime.get();
        compare.left_mtime.set(compare.right_mtime.get());
        compare.right_mtime.set(prev_left_mtime);

        let prev_left_text = compare.original_left_text.borrow().clone();
        let prev_right_text = {
            let mut target = compare.review_target.borrow_mut();
            let text = match target.as_ref() {
                Some(ReviewTarget::FilePair {
                    original_right_text,
                    ..
                }) => original_right_text.clone(),
                _ => String::new(),
            };
            if let Some(target) = target.as_mut() {
                target.swap_file_pair(prev_left_text.clone());
            }
            text
        };
        *compare.original_left_text.borrow_mut() = prev_right_text.clone();

        self.show_compare_review(tab, &compare, prev_left_text, prev_right_text);
        tab.update_tab_page();
        self.reconcile_tab_chrome(tab);
    }

    /// Materialize a dormant restored file-comparison shell without recording
    /// recent comparison history.
    pub(super) fn materialize_compare_file_shell(
        self: &Rc<Self>,
        shell: Rc<super::tab::TabShell>,
        left: &Path,
        right: &Path,
    ) -> Result<Rc<DocumentTab>, (String, String)> {
        let left_canonical = fs::canonicalize(left)
            .map_err(|err| ("Could not open left file".to_string(), err.to_string()))?;
        let right_canonical = fs::canonicalize(right)
            .map_err(|err| ("Could not open right file".to_string(), err.to_string()))?;
        if left_canonical == right_canonical {
            return Err((
                "Could not compare files".to_string(),
                "Cannot compare a file with itself.".to_string(),
            ));
        }
        let (left_text, left_mtime, left_version) =
            fsutil::read_utf8_limited_with_meta(&left_canonical, MAX_OPEN_BYTES)
                .map_err(|err| ("Could not read left file".to_string(), err.to_string()))?;
        let (right_text, right_mtime, right_version) =
            fsutil::read_utf8_limited_with_meta(&right_canonical, MAX_OPEN_BYTES)
                .map_err(|err| ("Could not read right file".to_string(), err.to_string()))?;

        if self
            .workspace
            .borrow_mut()
            .set_pair(
                shell.id,
                Some((left_canonical.clone(), right_canonical.clone())),
            )
            .is_err()
        {
            return Err((
                "Could not compare files".to_string(),
                "That comparison is already open in another tab.".to_string(),
            ));
        }

        self.shells.borrow_mut().remove(&shell.page);
        let tab = self.create_live_tab_for_shell(&shell);
        let compare = self.build_compare_tab_state(
            &tab,
            left_canonical,
            right_canonical,
            Some(left_mtime),
            Some(right_mtime),
            left_text.clone(),
            left_version,
            right_version,
            right_text.clone(),
        );
        tab.stack.add_named(&compare.stack, Some("compare"));
        tab.stack.set_visible_child_name("compare");
        *tab.compare.borrow_mut() = Some(compare.clone());

        self.show_compare_review(&tab, &compare, right_text, left_text);
        // Select `"compare"` (and `"review"`) before attaching `tab.stack` to
        // the visible shell host so GTK does not run an editor crossfade on
        // first activation.
        shell.host.append(&tab.stack);
        if self.is_active_tab(&tab)
            && let Some(page) = compare.diff_page.borrow().as_ref()
        {
            page.focus_active_view();
        }
        self.reconcile_tab_chrome(&tab);
        self.schedule_focus_compare_tab(&tab);
        Ok(tab)
    }

    /// Materialize a dormant restored folder-comparison shell without
    /// recording recent comparison history; starts the background scan and
    /// stale-check watcher now that the tab has been selected.
    pub(super) fn materialize_compare_folder_shell(
        self: &Rc<Self>,
        shell: Rc<super::tab::TabShell>,
        left: &Path,
        right: &Path,
        initial_view: FolderCompareViewState,
    ) -> Result<Rc<DocumentTab>, (String, String)> {
        let left_canonical = fs::canonicalize(left)
            .map_err(|err| ("Could not open left folder".to_string(), err.to_string()))?;
        let right_canonical = fs::canonicalize(right)
            .map_err(|err| ("Could not open right folder".to_string(), err.to_string()))?;
        if left_canonical == right_canonical {
            return Err((
                "Could not compare folders".to_string(),
                "Cannot compare a folder with itself.".to_string(),
            ));
        }
        let left_meta = fs::metadata(&left_canonical)
            .map_err(|err| ("Could not open left folder".to_string(), err.to_string()))?;
        let right_meta = fs::metadata(&right_canonical)
            .map_err(|err| ("Could not open right folder".to_string(), err.to_string()))?;
        if !left_meta.is_dir() {
            return Err((
                "Could not open left folder".to_string(),
                format!("{}: not a directory", left_canonical.display()),
            ));
        }
        if !right_meta.is_dir() {
            return Err((
                "Could not open right folder".to_string(),
                format!("{}: not a directory", right_canonical.display()),
            ));
        }
        if self
            .workspace
            .borrow_mut()
            .set_pair(
                shell.id,
                Some((left_canonical.clone(), right_canonical.clone())),
            )
            .is_err()
        {
            return Err((
                "Could not compare folders".to_string(),
                "That comparison is already open in another tab.".to_string(),
            ));
        }

        self.shells.borrow_mut().remove(&shell.page);
        let tab = self.create_live_tab_for_shell(&shell);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::None);
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(&tab);
        let folder_page = FolderComparePage::new(
            &left_canonical,
            &right_canonical,
            initial_view,
            move |event| {
                let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                    return;
                };
                this.handle_folder_compare_event(&tab, event);
            },
        );
        stack.add_named(&folder_page.root, Some("overview"));
        stack.set_visible_child_name("overview");

        let compare = Rc::new(CompareTabState {
            left: RefCell::new(left_canonical),
            right: RefCell::new(right_canonical),
            left_mtime: Cell::new(None),
            right_mtime: Cell::new(None),
            original_left_text: RefCell::new(String::new()),
            review_target: RefCell::new(None),
            session: RefCell::new(None),
            diff_page: RefCell::new(None),
            summary_page: RefCell::new(None),
            row_view: RefCell::new(None),
            stack,
            folder_page: RefCell::new(Some(folder_page)),
            tree: RefCell::new(None),
            active_rel_path: RefCell::new(None),
            show_hidden: Cell::new(initial_view.show_hidden),
            scan_cancel: RefCell::new(None),
            count_cancel: RefCell::new(None),
            copy_in_flight: RefCell::new(HashSet::new()),
            next_batch_id: Cell::new(0),
            active_batch: RefCell::new(None),
            stale_next_check: Cell::new(Instant::now() + STALE_CHECK_BASE_INTERVAL),
        });

        tab.stack.add_named(&compare.stack, Some("compare"));
        tab.stack.set_visible_child_name("compare");
        *tab.compare.borrow_mut() = Some(compare.clone());
        // Select `"compare"` before attaching `tab.stack` to the visible shell
        // host so GTK does not run an editor crossfade on first activation.
        shell.host.append(&tab.stack);
        self.reconcile_tab_chrome(&tab);
        self.start_folder_scan(&tab, &compare);
        self.start_folder_stale_watcher(&tab, &compare);
        self.schedule_focus_compare_tab(&tab);
        Ok(tab)
    }

    /// Commit accepted hunks in a `FilePair` review to the right-hand file.
    pub(super) fn compare_confirm_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        expected_override: Option<Option<FileVersion>>,
    ) {
        let Some(compare) = tab.compare.borrow().clone() else {
            return;
        };
        let (left, right, left_version, right_version, original_right_text) = {
            let target = compare.review_target.borrow();
            let Some(ReviewTarget::FilePair {
                left,
                right,
                left_version,
                right_version,
                original_right_text,
            }) = target.as_ref()
            else {
                return;
            };
            (
                left.clone(),
                right.clone(),
                *left_version,
                *right_version,
                original_right_text.clone(),
            )
        };

        if left_version.is_none() {
            self.show_error(
                "Left file does not exist",
                "Use Copy to Left or Delete File instead.",
            );
            return;
        }

        // Refuse Confirm if either side is open in a dirty editor tab.
        for side_path in [&left, &right] {
            if let Some(open) = self.tab_for_canonical_path(side_path)
                && open.flags.dirty.get()
            {
                let name = open.display_name();
                self.show_error(
                    "Unsaved changes in open tab",
                    &format!("Save or discard {name} in its tab first."),
                );
                return;
            }
        }

        // External-change check matching Document::disk_change semantics:
        // compare FileVersion first, and only prompt if bytes actually differ.
        // If the destination was absent when opened, prompt if a file appeared.
        let right_changed = match right_version {
            Some(rv) => fsutil::read_utf8_limited_with_meta(&right, MAX_OPEN_BYTES).is_ok_and(
                |(disk_text, _, disk_version)| {
                    disk_version != rv && disk_text != original_right_text
                },
            ),
            None => fs::symlink_metadata(&right).is_ok(),
        };
        if expected_override.is_none() && right_changed {
            let this = self.clone();
            let tab = tab.clone();
            let right_name = file_label(&right);
            let body = format!("{right_name} changed on disk since this comparison opened.");
            let confirm_label = "Overwrite";
            dialogs::ask(
                &self.window,
                "Right file changed on disk",
                &body,
                &[
                    Response::new("cancel", "Cancel"),
                    Response::destructive("overwrite", confirm_label),
                ],
                "cancel",
                "cancel",
                move |response| {
                    if response == "overwrite" {
                        // Revalidate the tab still owns this compare pair.
                        if tab
                            .compare
                            .borrow()
                            .as_ref()
                            .is_some_and(|c| review_target_matches(c, &left, &right))
                        {
                            this.compare_confirm_for(&tab, Some(None));
                        }
                    }
                },
            );
            return;
        }

        let committed_text = {
            let state = compare.session.borrow();
            let Some(session) = state.as_ref() else {
                return;
            };
            if !session.baseline_changed() {
                return;
            }
            session.baseline().to_owned()
        };

        let written = {
            let target = compare.review_target.borrow();
            let Some(target) = target.as_ref() else {
                return;
            };
            match target.commit(&self.store, &committed_text, expected_override) {
                Ok(Some(written)) => written,
                Ok(None) => return,
                Err(err) => {
                    self.show_error("Could not write right file", &err.to_string());
                    return;
                }
            }
        };

        if let Some(target) = compare.review_target.borrow_mut().as_mut() {
            target.adopt_written(written, committed_text.clone());
        }
        compare.right_mtime.set(written.mtime);

        // Silently reload a clean open tab of the right file so it matches disk.
        if let Some(open_right) = self.tab_for_canonical_path(&right)
            && !open_right.flags.dirty.get()
        {
            self.load_path_into_tab(&open_right, &right);
        }

        let complete = compare
            .session
            .borrow()
            .as_ref()
            .is_none_or(|s| s.diff().is_empty());
        let is_folder_compare = compare.folder_page.borrow().is_some();
        if complete && is_folder_compare {
            self.compare_close_review_for(tab);
        } else {
            if let Some(page) = compare.diff_page.borrow().clone() {
                let mut state = compare.session.borrow_mut();
                let session = state.as_mut().unwrap();
                session.mark_committed();
                self.update_compare_headers(&compare, &page);
                page.update_toolbar(DiffToolbarState::for_session(session));
                if self.is_active_tab(tab) {
                    page.focus_active_view();
                }
            }
            tab.update_tab_page();
            self.reconcile_tab_chrome(tab);
            if complete {
                self.toast(ToastKind::Success, "Files are identical");
            }
        }
    }

    /// Check both files in an active Compare Files / Folder Compare review for
    /// external modifications, matching `Document::disk_change` semantics.
    pub(super) fn check_compare_external_for(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        compare: &Rc<CompareTabState>,
    ) {
        if tab.flags.external_dialog_open.get() || !compare.review_active() {
            return;
        }
        let (left, right, left_version, right_version, original_right_text) = {
            let target = compare.review_target.borrow();
            let Some(ReviewTarget::FilePair {
                left,
                right,
                left_version,
                right_version,
                original_right_text,
            }) = target.as_ref()
            else {
                return;
            };
            (
                left.clone(),
                right.clone(),
                *left_version,
                *right_version,
                original_right_text.clone(),
            )
        };
        let original_left_text = compare.original_left_text.borrow().clone();

        let (left_change, left_adopt) = match left_version {
            Some(lv) => check_disk_change(
                &left,
                compare.left_mtime.get(),
                Some(lv),
                &original_left_text,
            ),
            None => {
                if let Ok((_, version)) = fsutil::file_mtime_and_version(&left) {
                    (DiskChange::Modified(version), None)
                } else {
                    (DiskChange::Unchanged, None)
                }
            }
        };
        let (right_change, right_adopt) = match right_version {
            Some(rv) => check_disk_change(
                &right,
                compare.right_mtime.get(),
                Some(rv),
                &original_right_text,
            ),
            None => {
                if let Ok((_, version)) = fsutil::file_mtime_and_version(&right) {
                    (DiskChange::Modified(version), None)
                } else {
                    (DiskChange::Unchanged, None)
                }
            }
        };

        if let Some((time, version)) = left_adopt {
            compare.left_mtime.set(Some(time));
            if let Some(ReviewTarget::FilePair { left_version, .. }) =
                compare.review_target.borrow_mut().as_mut()
            {
                *left_version = Some(version);
            }
        }
        if let Some((time, version)) = right_adopt {
            compare.right_mtime.set(Some(time));
            if let Some(ReviewTarget::FilePair { right_version, .. }) =
                compare.review_target.borrow_mut().as_mut()
            {
                *right_version = Some(version);
            }
        }

        let left_modified = matches!(left_change, DiskChange::Modified(_));
        let right_modified = matches!(right_change, DiskChange::Modified(_));
        let left_missing = matches!(
            &left_change,
            DiskChange::Unavailable(err) if err.kind() == std::io::ErrorKind::NotFound
        );
        let right_missing = matches!(
            &right_change,
            DiskChange::Unavailable(err) if err.kind() == std::io::ErrorKind::NotFound
        );
        let left_unavailable = matches!(left_change, DiskChange::Unavailable(_)) && !left_missing;
        let right_unavailable =
            matches!(right_change, DiskChange::Unavailable(_)) && !right_missing;

        match (left_unavailable, right_unavailable) {
            (true, true) => {
                self.toast(ToastKind::Warning, "Both compared files are unavailable");
            }
            (true, false) => self.toast(ToastKind::Warning, "The left file is unavailable"),
            (false, true) => self.toast(ToastKind::Warning, "The right file is unavailable"),
            (false, false) => {}
        }

        let left_changed = left_modified || left_missing;
        let right_changed = right_modified || right_missing;
        if !left_changed && !right_changed {
            return;
        }

        let has_accepted = compare.has_accepted_diff();
        let left_absent_after = (left_version.is_none() && !left_modified) || left_missing;
        let right_absent_after = (right_version.is_none() && !right_modified) || right_missing;
        let both_missing =
            (left_missing || right_missing) && left_absent_after && right_absent_after;

        let (heading, mut body, confirm_id, confirm_label, discard_prefix) = if both_missing {
            let is_folder_compare = compare.folder_page.borrow().is_some();
            let (heading, body_noun) = match (left_missing, right_missing) {
                (true, true) => ("Both files removed from disk", "versions"),
                (true, false) => ("Left file removed from disk", "version"),
                (false, true) => ("Right file removed from disk", "version"),
                (false, false) => unreachable!(),
            };
            let (action_label, prompt_verb) = if is_folder_compare {
                ("Close Review", "Close this review")
            } else {
                ("Close Tab", "Close this tab")
            };
            (
                heading,
                format!("{prompt_verb} or keep {body_noun} in memory?"),
                "close_review",
                action_label,
                "Closing",
            )
        } else {
            let (heading, body, confirm_label, discard_prefix) =
                match (left_modified, left_missing, right_modified, right_missing) {
                    (true, false, true, false)
                    | (true, false, false, true)
                    | (false, true, true, false) => (
                        "Both files changed on disk",
                        "Reload them or keep versions in memory?".to_string(),
                        "Reload from Disk",
                        "Reloading",
                    ),
                    (false, true, false, false) => (
                        "Left file removed from disk",
                        "Discard it or keep version in memory?".to_string(),
                        "Discard",
                        "Discarding",
                    ),
                    (false, false, false, true) => (
                        "Right file removed from disk",
                        "Discard it or keep version in memory?".to_string(),
                        "Discard",
                        "Discarding",
                    ),
                    (true, false, false, false) => (
                        "Left file changed on disk",
                        "Reload it or keep version in memory?".to_string(),
                        "Reload from Disk",
                        "Reloading",
                    ),
                    (false, false, true, false) => (
                        "Right file changed on disk",
                        "Reload it or keep version in memory?".to_string(),
                        "Reload from Disk",
                        "Reloading",
                    ),
                    _ => unreachable!(),
                };
            (heading, body, "reload", confirm_label, discard_prefix)
        };
        if has_accepted {
            body.push_str(&format!(
                " {discard_prefix} discards any unconfirmed review changes."
            ));
        }

        tab.flags.external_dialog_open.set(true);
        let dialog = dialogs::build(
            heading,
            &body,
            &[
                Response::new("keep", "Keep Current Text"),
                Response::destructive(confirm_id, confirm_label),
            ],
            if has_accepted { "keep" } else { confirm_id },
            "close",
        );
        dialog.set_can_close(false);
        let weak_dialog = dialog.downgrade();
        let this = self.clone();
        let tab = tab.clone();
        dialogs::choose(&dialog, &self.window, move |response| {
            if matches!(response, "keep" | "reload" | "close_review")
                && let Some(dialog) = weak_dialog.upgrade()
            {
                dialog.force_close();
            }
            tab.flags.external_dialog_open.set(false);
            let still_matches = tab
                .compare
                .borrow()
                .as_ref()
                .is_some_and(|c| c.review_active() && review_target_matches(c, &left, &right));
            if !still_matches {
                return;
            }
            if response == "reload" {
                this.compare_refresh_for(&tab);
            } else if response == "close_review" {
                this.compare_close_review_for(&tab);
            }
        });
    }

    /// Helper to load disk contents into a clean open tab after a compare write.
    fn load_path_into_tab(&self, tab: &Rc<DocumentTab>, path: &Path) {
        if tab.doc.borrow_mut().reload().is_ok() {
            let text = tab.doc.borrow().text().to_owned();
            tab.set_editor_text(&text);
            tab.flags.dirty.set(false);
            tab.status_state.clear_edit();
            tab.status_state.invalidate_text();
            tab.status.set_last_edit(None);
            tab.invalidate_baseline_cache();
            self.reconcile_tab_chrome(tab);
        } else {
            // Fallback: ensure the path is known and keep UI synced.
            let _ = path;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_check_interval_backs_off_when_slow() {
        assert_eq!(
            stale_check_interval(Duration::from_millis(0)),
            Duration::from_secs(1)
        );
        assert_eq!(
            stale_check_interval(Duration::from_millis(200)),
            Duration::from_secs(1)
        );
        assert_eq!(
            stale_check_interval(Duration::from_millis(250)),
            Duration::from_millis(2500)
        );
        assert_eq!(
            stale_check_interval(Duration::from_secs(5)),
            Duration::from_secs(30)
        );
    }
}
