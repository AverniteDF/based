//! Baselines tab: orphan cleanup and baseline linking.
//!
//! The dialog is told which document the window has open (`LinkTarget`). When
//! that document has a path and no baseline, orphaned baselines can be moved to
//! it and baselines of other existing files can be copied to it. Linking never
//! replaces an existing baseline. Link and Copy act immediately; deletion is confirmed.
//!
//! Widget closures hold only a weak reference to `State`, and `State` holds the
//! dialog weakly, so nothing keeps the dialog alive after it closes.
//!
//! The store walk and candidate ranking run on a worker thread that owns only
//! plain data. The result is applied on the main thread, and is dropped when
//! the dialog has closed or a newer scan has been started since.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use adw::prelude::*;
use gtk::glib;

use super::cleanup_dialog::{
    CleanupPage, Lead, PATH_BUTTON_NAME, RowTitle, build_row, connect_weak, empty_label,
    note_label, section_label, show_error,
};
use crate::core::baseline_store::{BaselineEntry, BaselineStore, LinkMode, LivePathState};
use crate::core::relink::{self, Candidate};
use crate::core::scratchpads::Scratchpad;
use crate::ui::toast::{self, ToastKind};

const SCAN_POLL_INTERVAL: Duration = Duration::from_millis(10);
const SCAN_PLACEHOLDER_DELAY: Duration = Duration::from_millis(150);

/// The document that linking would give a baseline to.
#[derive(Clone)]
pub struct LinkTarget {
    /// Canonical path of the open document.
    pub path: PathBuf,
    /// The document's current editor text, used to rank candidates.
    pub text: String,
    /// Whether the open document has unsaved edits.
    pub dirty: bool,
    /// Whether Diff Mode is active (or has accepted hunks) on the open document.
    pub diff_active: bool,
}

/// The active tab in the main window.
#[derive(Clone)]
pub enum CurrentDocument {
    File(LinkTarget),
    Scratchpad(Scratchpad),
    Untitled(String),
}

impl CurrentDocument {
    fn link_target(&self) -> Option<&LinkTarget> {
        match self {
            Self::File(target) => Some(target),
            Self::Scratchpad(_) | Self::Untitled(_) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkState {
    /// No document path (untitled document, or no target at all).
    NoPath,
    /// The document already has a baseline; linking never replaces it.
    HasBaseline,
    /// Linking is possible.
    Ready,
}

/// The outcome of one store walk, ready to render.
struct Scan {
    link: LinkState,
    orphans: Vec<Candidate>,
    existing: Vec<Candidate>,
    unavailable: Vec<BaselineEntry>,
}

struct State {
    dialog: glib::WeakRef<adw::Dialog>,
    store: BaselineStore,
    current: Option<CurrentDocument>,
    toasts: adw::ToastOverlay,
    page: CleanupPage,
    /// Lower-cased live path and row, for the copy-section filter.
    copy_rows: RefCell<Vec<(String, gtk::Widget)>>,
    filter: RefCell<String>,
    copy_expanded: Cell<bool>,
    /// Whether the store has been scanned yet; the scan is deferred until the
    /// tab is first shown.
    built: Cell<bool>,
    /// Whether a background scan is currently in flight.
    scanning: Cell<bool>,
    /// Identifies the latest scan; results of older scans are discarded.
    generation: Cell<u64>,
}

/// The tab widget and state, kept alive by the dialog shell.
pub struct BaselinesTab {
    pub root: gtk::Box,
    _state: Rc<State>,
}

impl BaselinesTab {
    pub fn new(
        dialog: &adw::Dialog,
        toasts: &adw::ToastOverlay,
        store: BaselineStore,
        current: Option<CurrentDocument>,
    ) -> Self {
        let page = CleanupPage::new(
            "A file that is renamed or moved outside of Based will dissociate from its \
             baseline. Use this tool to re-link or delete baselines.",
        );
        page.connect_close(dialog);
        let root = page.root.clone();
        let delete_button = page.delete_button.clone();
        let state = Rc::new(State {
            dialog: dialog.downgrade(),
            store,
            current,
            toasts: toasts.clone(),
            page,
            copy_rows: RefCell::new(Vec::new()),
            filter: RefCell::new(String::new()),
            copy_expanded: Cell::new(false),
            built: Cell::new(false),
            scanning: Cell::new(false),
            generation: Cell::new(0),
        });
        connect_weak(&delete_button, &state, |state| state.confirm_delete());
        Self {
            root,
            _state: state,
        }
    }

    /// Start scanning the baseline store the first time the tab is shown.
    pub fn ensure_built(&self) {
        if !self._state.built.replace(true) {
            self._state.rebuild();
        }
    }
}

/// Whether the target document can receive a baseline.
fn link_state(store: &BaselineStore, target: Option<&LinkTarget>) -> LinkState {
    match target {
        None => LinkState::NoPath,
        Some(target) if store.has_for_canonical(&target.path) => LinkState::HasBaseline,
        Some(_) => LinkState::Ready,
    }
}

/// Baselines in the given state, ranked when linking is possible.
fn candidates(
    entries: &[BaselineEntry],
    wanted: LivePathState,
    target: Option<&LinkTarget>,
    link: LinkState,
) -> Vec<Candidate> {
    let pool: Vec<BaselineEntry> = entries
        .iter()
        .filter(|entry| entry.state == wanted)
        .cloned()
        .collect();
    match (target, link) {
        (Some(target), LinkState::Ready) => {
            relink::rank(&pool, &target.path, &target.text, relink::read_limited)
        }
        _ => pool.into_iter().map(Candidate::unranked).collect(),
    }
}

/// Walk the store and rank candidates. Runs on a worker thread.
fn scan_store(store: &BaselineStore, target: Option<&LinkTarget>) -> Result<Scan, String> {
    let entries = store
        .scan()
        .map_err(|err| format!("Could not read the baseline store: {err}"))?;
    let link = link_state(store, target);
    let orphans = candidates(&entries, LivePathState::Orphan, target, link);
    let existing = if link == LinkState::Ready {
        candidates(&entries, LivePathState::Present, target, link)
    } else {
        Vec::new()
    };
    let unavailable = entries
        .into_iter()
        .filter(|entry| entry.state == LivePathState::Unavailable)
        .collect();
    Ok(Scan {
        link,
        orphans,
        existing,
        unavailable,
    })
}

impl State {
    /// Scan the store on a worker thread, showing a placeholder only if the
    /// scan takes longer than `SCAN_PLACEHOLDER_DELAY`.
    fn rebuild(self: &Rc<Self>) {
        self.scanning.set(true);
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        let started = Instant::now();
        let mut placeholder_shown = false;

        let store = self.store.clone();
        let target = self
            .current
            .as_ref()
            .and_then(CurrentDocument::link_target)
            .cloned();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(scan_store(&store, target.as_ref()));
        });

        let weak = Rc::downgrade(self);
        glib::timeout_add_local(SCAN_POLL_INTERVAL, move || {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if state.generation.get() != generation {
                return glib::ControlFlow::Break;
            }
            match rx.try_recv() {
                Ok(result) => {
                    state.scanning.set(false);
                    state.render(result);
                    glib::ControlFlow::Break
                }
                Err(TryRecvError::Empty) => {
                    if !placeholder_shown && started.elapsed() >= SCAN_PLACEHOLDER_DELAY {
                        placeholder_shown = true;
                        state.page.clear();
                        state.copy_rows.borrow_mut().clear();
                        state.page.list.append(&scanning_placeholder());
                        state.page.refresh_delete_button();
                    }
                    glib::ControlFlow::Continue
                }
                Err(TryRecvError::Disconnected) => {
                    state.scanning.set(false);
                    glib::ControlFlow::Break
                }
            }
        });
    }

    fn render(self: &Rc<Self>, result: Result<Scan, String>) {
        self.page.clear();
        self.copy_rows.borrow_mut().clear();
        let list = &self.page.list;

        let Scan {
            link,
            orphans,
            existing,
            unavailable,
        } = match result {
            Ok(scan) => scan,
            Err(message) => {
                let label = note_label(&message);
                label.remove_css_class("dim-label");
                list.append(&label);
                self.page.refresh_delete_button();
                return;
            }
        };

        list.append(&section_label("Current document"));
        list.append(&self.current_document_card(link));

        if orphans.is_empty() && existing.is_empty() && unavailable.is_empty() {
            list.append(&empty_label(if link == LinkState::Ready {
                "No other baselines exist to link."
            } else {
                "No orphaned baselines."
            }));
        }

        if !orphans.is_empty() {
            list.append(&section_label(&format!(
                "Orphaned baselines ({})",
                orphans.len()
            )));
            for candidate in &orphans {
                let check = self.page.new_check(candidate.entry.baseline_path.clone());

                let action = (link == LinkState::Ready)
                    .then(|| self.link_button(&candidate.entry, LinkMode::Move));
                let row = build_row(
                    Lead::Check(check),
                    RowTitle::Path(&candidate.entry.live_path.display().to_string()),
                    &format!("Last modified {}", format_time(candidate.entry.modified)),
                    &badges(candidate),
                    action.as_ref(),
                );
                self.attach_copy_menu(&row, &candidate.entry.live_path);
                list.append(&row);
            }
        }

        if !existing.is_empty() {
            list.append(&self.copy_section(&existing));
        }

        if !unavailable.is_empty() {
            list.append(&section_label(&format!(
                "Location unavailable ({})",
                unavailable.len()
            )));

            list.append(&note_label(
                "These baselines refer to live files whose locations are currently unavailable. \
                 They cannot be confirmed as orphans until those locations are accessible again.",
            ));

            for entry in unavailable {
                let row = build_row(
                    Lead::Warning,
                    RowTitle::Path(&entry.live_path.display().to_string()),
                    &format!("Last modified {}", format_time(entry.modified)),
                    &[],
                    None,
                );
                self.attach_copy_menu(&row, &entry.live_path);
                list.append(&row);
            }
        }

        self.page.refresh_delete_button();
    }

    /// The card showing the open document and, when it has a baseline, a
    /// checkbox to select that baseline for deletion, a `+` button to create a
    /// baseline, or the scratchpad swatch.
    fn current_document_card(self: &Rc<Self>, link: LinkState) -> gtk::Box {
        match (link, &self.current) {
            (LinkState::HasBaseline, Some(CurrentDocument::File(target))) => {
                let baseline_path = self.store.baseline_path_for_canonical(&target.path);
                let check = self.page.new_check(baseline_path);
                if target.diff_active {
                    check.set_sensitive(false);
                    check.set_tooltip_text(Some("Leave Diff Mode to delete this baseline"));
                }
                let row = build_row(
                    Lead::Check(check),
                    RowTitle::Path(&target.path.display().to_string()),
                    "This document already has a baseline. Linking only applies to documents without one.",
                    &[],
                    None,
                );
                self.attach_copy_menu(&row, &target.path);
                row
            }
            (LinkState::Ready, Some(CurrentDocument::File(target))) => {
                let button = self.create_baseline_button(target.dirty);
                let row = build_row(
                    Lead::Button(button),
                    RowTitle::Path(&target.path.display().to_string()),
                    "No baseline. Link an orphaned baseline below, or copy the baseline of another file.",
                    &[],
                    None,
                );
                self.attach_copy_menu(&row, &target.path);
                row
            }
            (_, Some(CurrentDocument::Scratchpad(pad))) => {
                let swatch = gtk::Image::from_gicon(&crate::ui::window::swatch_icon(*pad));
                swatch.set_pixel_size(20);
                build_row(
                    Lead::Icon(swatch),
                    RowTitle::Text(pad.name()),
                    "Scratchpads cannot have baselines.",
                    &[],
                    None,
                )
            }
            (_, Some(CurrentDocument::Untitled(name))) => {
                let button = self.create_baseline_button(true);
                build_row(
                    Lead::Button(button),
                    RowTitle::Text(name),
                    "The current document has no file path yet. Save it first, then a baseline \
                     can be associated.",
                    &[],
                    None,
                )
            }
            _ => {
                let button = self.create_baseline_button(true);
                build_row(
                    Lead::Button(button),
                    RowTitle::Text("Untitled"),
                    "The current document has no file path yet. Save it first, then a baseline \
                     can be associated.",
                    &[],
                    None,
                )
            }
        }
    }

    /// The collapsed "copy from another file" section, with a path filter.
    fn copy_section(self: &Rc<Self>, existing: &[Candidate]) -> gtk::Expander {
        let expander = gtk::Expander::new(Some(&format!(
            "Copy a baseline from another file ({})",
            existing.len()
        )));
        expander.set_margin_top(8);
        expander.set_expanded(self.copy_expanded.get());
        {
            let weak = Rc::downgrade(self);
            expander.connect_expanded_notify(move |expander| {
                if let Some(state) = weak.upgrade() {
                    state.copy_expanded.set(expander.is_expanded());
                }
            });
        }

        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        body.set_margin_top(8);

        body.append(&note_label(
            "Creates a separate copy of another file's baseline and links it to the current document.",
        ));

        let filter = gtk::SearchEntry::new();
        filter.set_placeholder_text(Some("Filter by path"));
        filter.set_text(&self.filter.borrow());
        {
            let weak = Rc::downgrade(self);
            filter.connect_search_changed(move |entry| {
                if let Some(state) = weak.upgrade() {
                    state.filter.replace(entry.text().to_string());
                    state.apply_filter();
                }
            });
        }
        body.append(&filter);

        for candidate in existing {
            let entry = &candidate.entry;
            let path = entry.live_path.display().to_string();
            let button = self.link_button(entry, LinkMode::Copy);
            let row = build_row(
                Lead::Plain,
                RowTitle::Path(&path),
                &format!("Last modified {}", format_time(entry.modified)),
                &badges(candidate),
                Some(&button),
            );
            self.attach_copy_menu(&row, &entry.live_path);
            self.copy_rows
                .borrow_mut()
                .push((path.to_lowercase(), row.clone().upcast()));
            body.append(&row);
        }

        expander.set_child(Some(&body));
        self.apply_filter();
        expander
    }

    fn attach_copy_menu(&self, row: &gtk::Box, path: &std::path::Path) {
        let toasts_weak = self.toasts.downgrade();
        crate::ui::attach_copy_path_menu(row, path.to_path_buf(), false, move |kind| {
            if let Some(toasts) = toasts_weak.upgrade() {
                let notice = toast::new(ToastKind::Success, kind.toast_message());
                notice.set_timeout(2);
                toasts.add_toast(notice);
            }
        });
        if let Some(path_button) = find_named_child(row.upcast_ref(), PATH_BUTTON_NAME)
            .and_then(|widget| widget.downcast::<gtk::Button>().ok())
        {
            let toasts_weak = self.toasts.downgrade();
            let full_text = path.display().to_string();
            path_button.connect_clicked(move |button| {
                button.clipboard().set_text(&full_text);
                if let Some(toasts) = toasts_weak.upgrade() {
                    let notice = toast::new(
                        ToastKind::Success,
                        crate::ui::CopyPathKind::FullPath.toast_message(),
                    );
                    notice.set_timeout(2);
                    toasts.add_toast(notice);
                }
            });
        }
    }

    fn apply_filter(&self) {
        let needle = self.filter.borrow().to_lowercase();
        for (path, row) in self.copy_rows.borrow().iter() {
            row.set_visible(needle.is_empty() || path.contains(&needle));
        }
    }

    fn create_baseline_button(self: &Rc<Self>, dirty: bool) -> gtk::Button {
        let button = gtk::Button::with_label("+");
        button.add_css_class("suggested-action");
        button.add_css_class("baseline-create-button");
        button.set_size_request(20, 20);
        button.set_valign(gtk::Align::Center);
        if dirty {
            button.set_sensitive(false);
            button.set_tooltip_text(Some("Save the document before creating a baseline"));
        } else {
            button.set_tooltip_text(Some("Create Baseline"));
            connect_weak(&button, self, |state| state.create_baseline());
        }
        button
    }

    fn create_baseline(self: &Rc<Self>) {
        if self.scanning.get() {
            return;
        }
        let Some(target) = self.current.as_ref().and_then(CurrentDocument::link_target) else {
            return;
        };
        let result = self.store.write_for_canonical(&target.path, &target.text);
        self.rebuild();
        if let Err(err) = result {
            show_error(&self.dialog, "Could not create baseline", &err.to_string());
        }
    }

    fn link_button(self: &Rc<Self>, entry: &BaselineEntry, mode: LinkMode) -> gtk::Button {
        let label = match mode {
            LinkMode::Move => "Link",
            LinkMode::Copy => "Copy",
        };
        let button = gtk::Button::with_label(label);
        button.set_valign(gtk::Align::Center);

        let weak = Rc::downgrade(self);
        let entry = entry.clone();
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.perform_link(&entry, mode);
            }
        });
        button
    }

    fn perform_link(self: &Rc<Self>, entry: &BaselineEntry, mode: LinkMode) {
        if self.scanning.get() {
            return;
        }
        let Some(target) = self.current.as_ref().and_then(CurrentDocument::link_target) else {
            return;
        };
        let result = self.store.link(&entry.baseline_path, &target.path, mode);
        // Rebuild either way: even a failed Move may have written the new
        // baseline before failing to remove the old one.
        self.rebuild();
        match result {
            Ok(()) => {
                let verb = match mode {
                    LinkMode::Move => "moved",
                    LinkMode::Copy => "copied",
                };
                let message = format!("Baseline {verb} to the current document");
                self.toasts
                    .add_toast(toast::new(ToastKind::Success, &message));
            }
            Err(err) => show_error(&self.dialog, "Could not link baseline", &err.to_string()),
        }
    }

    fn confirm_delete(self: &Rc<Self>) {
        if self.scanning.get() {
            return;
        }
        let Some(dialog) = self.dialog.upgrade() else {
            return;
        };
        let this = self.clone();
        self.page.confirm_removal(
            &dialog,
            "Delete",
            "Baseline",
            "Live documents remain untouched.",
            "Delete",
            move |selected| {
                let mut failures = Vec::new();
                for path in &selected {
                    if let Err(err) = this.store.delete_baseline_path(path) {
                        failures.push(format!("{}: {err}", path.display()));
                    }
                }

                this.rebuild();

                if !failures.is_empty() {
                    show_error(
                        &this.dialog,
                        "Some baselines could not be deleted",
                        &failures.join("\n"),
                    );
                }
            },
        );
    }
}

/// A spinner and label shown while the store is being scanned.
fn scanning_placeholder() -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::Center);
    row.set_margin_top(24);
    let spinner = gtk::Spinner::new();
    spinner.set_spinning(true);
    row.append(&spinner);
    row.append(&gtk::Label::new(Some("Scanning baselines…")));
    row
}

/// Style class for a similarity badge: green (`success`, as used for
/// "Same file name") at 80% similarity or higher, dim below that. The
/// displayed percentage is floored, so an 80% badge shows exactly when the
/// raw similarity reaches 0.80.
fn similarity_class(similarity: f64) -> &'static str {
    if similarity >= 0.80 {
        "success"
    } else {
        "dim-label"
    }
}

/// Badge texts (with a style class) for a ranked candidate.
fn badges(candidate: &Candidate) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    if candidate.same_name {
        out.push(("Same file name".to_string(), "success"));
    }
    if let Some(similarity) = candidate.similarity {
        out.push((
            format!("{}% similar", (similarity * 100.0).floor() as u32),
            similarity_class(similarity),
        ));
    }
    out
}

/// Part of the single-threaded GTK smoke test; button clicks must perform the
/// operation immediately, without waiting for a confirmation response.
#[cfg(test)]
pub(crate) fn link_buttons_smoke(store: &BaselineStore, dir: &std::path::Path) {
    for (mode, name) in [(LinkMode::Move, "move"), (LinkMode::Copy, "copy")] {
        let source = dir.join(format!("baseline-{name}-source.md"));
        let target = dir.join(format!("baseline-{name}-target.md"));
        std::fs::write(&target, "live text\n").unwrap();
        let target = target.canonicalize().unwrap();
        store
            .write_for_canonical(&source, "baseline text\n")
            .unwrap();
        let entry = store
            .scan()
            .unwrap()
            .into_iter()
            .find(|entry| entry.live_path == source)
            .unwrap();
        let dialog = adw::Dialog::new();
        let state = Rc::new(State {
            dialog: dialog.downgrade(),
            store: store.clone(),
            current: Some(CurrentDocument::File(LinkTarget {
                path: target.clone(),
                text: "live text\n".into(),
                dirty: false,
                diff_active: false,
            })),
            toasts: adw::ToastOverlay::new(),
            page: CleanupPage::new(""),
            copy_rows: RefCell::new(Vec::new()),
            filter: RefCell::new(String::new()),
            copy_expanded: Cell::new(false),
            built: Cell::new(true),
            scanning: Cell::new(false),
            generation: Cell::new(0),
        });
        let button = state.link_button(&entry, mode);
        assert!(button.tooltip_text().is_none());
        button.emit_clicked();
        assert_eq!(
            store.read_for_canonical(&target).unwrap().as_deref(),
            Some("baseline text\n")
        );
        assert_eq!(store.has_for_canonical(&source), mode == LinkMode::Copy);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "live text\n");
    }
}

/// Verify the current-document checkbox and Create Baseline button states.
#[cfg(test)]
pub(crate) fn current_document_checkbox_smoke(store: &BaselineStore, dir: &std::path::Path) {
    use super::cleanup_dialog::PATH_LABEL_NAME;

    fn find_widget<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
        if let Ok(found) = widget.clone().downcast::<T>() {
            return Some(found);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(found) = find_widget::<T>(&current) {
                return Some(found);
            }
            child = current.next_sibling();
        }
        None
    }

    let doc = dir.join("current-doc-delete.md");
    std::fs::write(&doc, "live text\n").unwrap();
    let doc = doc.canonicalize().unwrap();
    store.write_for_canonical(&doc, "baseline text\n").unwrap();
    let expected_baseline = store.baseline_path_for_canonical(&doc);

    let make_state = |current: Option<CurrentDocument>| {
        let dialog = adw::Dialog::new();
        Rc::new(State {
            dialog: dialog.downgrade(),
            store: store.clone(),
            current,
            toasts: adw::ToastOverlay::new(),
            page: CleanupPage::new(""),
            copy_rows: RefCell::new(Vec::new()),
            filter: RefCell::new(String::new()),
            copy_expanded: Cell::new(false),
            built: Cell::new(true),
            scanning: Cell::new(false),
            generation: Cell::new(0),
        })
    };
    let file_state = |dirty: bool, diff_active: bool| {
        make_state(Some(CurrentDocument::File(LinkTarget {
            path: doc.clone(),
            text: "live text\n".into(),
            dirty,
            diff_active,
        })))
    };

    // Diff Mode active: checkbox is disabled with explanatory tooltip.
    let diff_state = file_state(false, true);
    diff_state.render(Ok(Scan {
        link: LinkState::HasBaseline,
        orphans: Vec::new(),
        existing: Vec::new(),
        unavailable: Vec::new(),
    }));
    let diff_check =
        find_widget::<gtk::CheckButton>(diff_state.page.list.upcast_ref()).expect("checkbox");
    assert!(!diff_check.is_sensitive());
    assert_eq!(
        diff_check.tooltip_text().as_deref(),
        Some("Leave Diff Mode to delete this baseline")
    );
    assert_eq!(
        diff_check
            .parent()
            .and_then(|parent| parent.tooltip_text())
            .as_deref(),
        Some("Leave Diff Mode to delete this baseline")
    );

    // Normal mode: checkbox is enabled, has no tooltip, selects the current baseline.
    let state = file_state(false, false);
    state.render(Ok(Scan {
        link: LinkState::HasBaseline,
        orphans: Vec::new(),
        existing: Vec::new(),
        unavailable: Vec::new(),
    }));
    let check = find_widget::<gtk::CheckButton>(state.page.list.upcast_ref()).expect("checkbox");
    let path_label = find_named_child(state.page.list.upcast_ref(), PATH_LABEL_NAME)
        .and_then(|w| w.downcast::<gtk::Label>().ok())
        .expect("path label");
    assert!(!path_label.is_selectable());
    // The path label sits in a non-focusable flat button (like Run Script's
    // script path) so it gets hover highlighting; clicking it copies the path.
    let path_button = find_named_child(state.page.list.upcast_ref(), PATH_BUTTON_NAME)
        .and_then(|w| w.downcast::<gtk::Button>().ok())
        .expect("path button");
    assert!(path_button.has_css_class("flat"));
    assert!(path_button.has_css_class("based-copy-path-button"));
    assert!(path_button.has_css_class("based-card-path-button"));
    assert!(!path_button.is_focusable());
    // No explicit cursor on either widget: the default arrow applies, like
    // the dialog's other buttons; the hover highlight carries the affordance.
    assert!(path_button.cursor().is_none());
    assert!(path_label.cursor().is_none());
    assert!(
        path_button
            .child()
            .is_some_and(|child| child == path_label.clone().upcast::<gtk::Widget>())
    );
    path_button.emit_clicked();
    let copied = glib::MainContext::default()
        .block_on(path_button.clipboard().read_text_future())
        .unwrap()
        .unwrap();
    assert_eq!(copied.as_str(), doc.display().to_string());
    let check_holder = check.parent().expect("check holder");
    assert!(!check_holder.compute_expand(gtk::Orientation::Horizontal));
    let check_holder_width = check_holder.measure(gtk::Orientation::Horizontal, -1).1;
    assert!(check.is_sensitive());
    assert!(check.tooltip_text().is_none());
    assert!(!state.page.delete_button.is_sensitive());

    check.set_active(true);
    assert!(state.page.delete_button.is_sensitive());
    assert_eq!(
        state.page.delete_button.label().as_deref(),
        Some("Delete Selected (1)")
    );
    let selected = state.page.selected();
    assert_eq!(selected, vec![expected_baseline]);

    // Deleting the selected baseline removes the baseline and keeps the live file.
    store.delete_baseline_path(&selected[0]).unwrap();
    assert!(!store.has_for_canonical(&doc));
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), "live text\n");

    // Ready + dirty: `+` button is disabled with save tooltip.
    let dirty_state = file_state(true, false);
    dirty_state.render(Ok(Scan {
        link: LinkState::Ready,
        orphans: Vec::new(),
        existing: Vec::new(),
        unavailable: Vec::new(),
    }));
    let dirty_plus =
        find_widget::<gtk::Button>(dirty_state.page.list.upcast_ref()).expect("create button");
    assert_eq!(dirty_plus.label().as_deref(), Some("+"));
    assert!(!dirty_plus.is_sensitive());
    assert_eq!(
        dirty_plus.tooltip_text().as_deref(),
        Some("Save the document before creating a baseline")
    );
    assert_eq!(
        dirty_plus
            .parent()
            .and_then(|parent| parent.tooltip_text())
            .as_deref(),
        Some("Save the document before creating a baseline")
    );

    // Ready + clean: `+` button is enabled with Create Baseline tooltip and creates the baseline.
    state.render(Ok(Scan {
        link: LinkState::Ready,
        orphans: Vec::new(),
        existing: Vec::new(),
        unavailable: Vec::new(),
    }));
    assert!(find_widget::<gtk::CheckButton>(state.page.list.upcast_ref()).is_none());
    assert!(!state.page.delete_button.is_sensitive());
    let plus = find_widget::<gtk::Button>(state.page.list.upcast_ref()).expect("create button");
    let plus_holder = plus.parent().expect("plus holder");
    assert!(!plus_holder.compute_expand(gtk::Orientation::Horizontal));
    let plus_holder_width = plus_holder.measure(gtk::Orientation::Horizontal, -1).1;
    assert_eq!(plus_holder_width, check_holder_width);
    assert_eq!(plus.label().as_deref(), Some("+"));
    assert!(plus.is_sensitive());
    assert_eq!(plus.tooltip_text().as_deref(), Some("Create Baseline"));
    plus.emit_clicked();
    assert_eq!(
        store.read_for_canonical(&doc).unwrap().as_deref(),
        Some("live text\n")
    );

    // Untitled document: disabled `+` button with save tooltip.
    let untitled_state = make_state(Some(CurrentDocument::Untitled("Untitled".into())));
    untitled_state.render(Ok(Scan {
        link: LinkState::NoPath,
        orphans: Vec::new(),
        existing: Vec::new(),
        unavailable: Vec::new(),
    }));
    let untitled_plus =
        find_widget::<gtk::Button>(untitled_state.page.list.upcast_ref()).expect("untitled button");
    assert_eq!(untitled_plus.label().as_deref(), Some("+"));
    assert!(!untitled_plus.is_sensitive());
    assert_eq!(
        untitled_plus.tooltip_text().as_deref(),
        Some("Save the document before creating a baseline")
    );

    // Scratchpad: color swatch in same-width holder, no checkbox or `+` button.
    let pad_state = make_state(Some(CurrentDocument::Scratchpad(Scratchpad::Blue)));
    pad_state.render(Ok(Scan {
        link: LinkState::NoPath,
        orphans: Vec::new(),
        existing: Vec::new(),
        unavailable: Vec::new(),
    }));
    assert!(find_widget::<gtk::CheckButton>(pad_state.page.list.upcast_ref()).is_none());
    assert!(find_widget::<gtk::Button>(pad_state.page.list.upcast_ref()).is_none());
    let swatch = find_widget::<gtk::Image>(pad_state.page.list.upcast_ref()).expect("swatch");
    let swatch_holder = swatch.parent().expect("swatch holder");
    assert!(!swatch_holder.compute_expand(gtk::Orientation::Horizontal));
    assert_eq!(
        swatch_holder.measure(gtk::Orientation::Horizontal, -1).1,
        check_holder_width
    );
}

fn find_named_child(widget: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if widget.widget_name() == name {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_named_child(&current, name) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn format_time(time: Option<SystemTime>) -> String {
    time.and_then(crate::ui::format_local_time)
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    use super::similarity_class;

    #[test]
    fn similarity_badges_are_green_at_eighty_percent() {
        assert_eq!(similarity_class(0.0), "dim-label");
        assert_eq!(similarity_class(0.79), "dim-label");
        // Floored display would read 79% here, so it stays dim.
        assert_eq!(similarity_class(0.799), "dim-label");
        assert_eq!(similarity_class(0.80), "success");
        assert_eq!(similarity_class(0.87), "success");
        assert_eq!(similarity_class(1.0), "success");
    }
}
