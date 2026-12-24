//! Folder Compare tree page: path bar, filter toggles, background-scan
//! progress/cancel strip, stale/error banner, and a lazy `TreeListModel` +
//! `ListView` displaying merged left/right entries with roll-up statuses.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::explorer::format_file_size;
use crate::core::folder_compare::{
    CompareCounts, CompareNode, CompareSortColumn, CompareStatus, CompareTree, EntryKind,
    flatten_compare_nodes, node_location, sort_flat_nodes,
};
use crate::core::session_layout::FolderCompareViewState;
use crate::core::trash::SortDirection;

/// Events emitted by [`FolderComparePage`] to `AppWindow`.
pub(crate) enum FolderCompareEvent {
    OpenPair(PathBuf),
    CopyToRight {
        rel_path: PathBuf,
        skip_confirm: bool,
    },
    CopyToLeft {
        rel_path: PathBuf,
        skip_confirm: bool,
    },
    Refresh,
    RefreshPair(PathBuf),
    SwapSides,
    CancelScan,
    ToggleHidden(bool),
}

#[derive(Clone)]
struct RowData {
    node: CompareNode,
    depth: u32,
}

/// Filter visibility settings for the Folder Compare tree.
#[derive(Clone, Copy, Debug)]
struct Filters {
    show_identical: bool,
    show_left_only: bool,
    show_right_only: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            show_identical: true,
            show_left_only: true,
            show_right_only: true,
        }
    }
}

impl Filters {
    fn includes(self, status: CompareStatus) -> bool {
        match status {
            CompareStatus::Identical => self.show_identical,
            CompareStatus::LeftOnly => self.show_left_only,
            CompareStatus::RightOnly => self.show_right_only,
            _ => true,
        }
    }
}

type TimestampCell = (glib::WeakRef<gtk::ListItem>, gtk::Label, gtk::Label);

/// Widgets and client-side state for the Folder Compare tree view.
pub(crate) struct FolderComparePage {
    pub(crate) root: gtk::Box,
    left_entry: gtk::Entry,
    right_entry: gtk::Entry,
    refresh_button: gtk::Button,
    stale: Cell<bool>,
    scanning: Cell<bool>,
    copying: Cell<bool>,
    summary_box: gtk::Box,
    summary_diff_label: gtk::Label,
    summary_label: gtk::Label,
    progress_box: gtk::Box,
    progress_spinner: gtk::Spinner,
    progress_label: gtk::Label,
    cancel_btn: gtk::Button,
    error_banner: gtk::Box,
    error_label: gtk::Label,
    scroller: gtk::ScrolledWindow,
    list_view: gtk::ListView,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    rows: RefCell<Vec<RowData>>,
    expanded: Rc<RefCell<Vec<PathBuf>>>,
    filters: Cell<Filters>,
    show_hidden: Cell<bool>,
    tree_mode: Cell<bool>,
    alt_held: Cell<bool>,
    timestamp_cells: Rc<RefCell<Vec<TimestampCell>>>,
    sort: Cell<(CompareSortColumn, SortDirection)>,
    arrow_spacer: gtk::Box,
    location_header: gtk::Button,
    header_controls: Rc<Vec<(CompareSortColumn, &'static str, gtk::Button, gtk::Label)>>,
    current_tree: RefCell<Option<CompareTree>>,
    on_event: Rc<dyn Fn(FolderCompareEvent)>,
}

impl FolderComparePage {
    pub(crate) fn new(
        left_root: &Path,
        right_root: &Path,
        initial_view: FolderCompareViewState,
        on_event: impl Fn(FolderCompareEvent) + 'static,
    ) -> Rc<Self> {
        let on_event: Rc<dyn Fn(FolderCompareEvent)> = Rc::new(on_event);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);

        // Path bar
        let path_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        path_bar.set_margin_start(8);
        path_bar.set_margin_end(8);
        path_bar.set_margin_top(6);
        path_bar.set_margin_bottom(4);

        let left_entry = gtk::Entry::new();
        left_entry.set_editable(false);
        left_entry.set_hexpand(true);
        left_entry.set_text(&left_root.display().to_string());
        left_entry.set_tooltip_text(Some(&left_root.display().to_string()));

        let swap_button = gtk::Button::with_label("⇄");
        let right_entry = gtk::Entry::new();
        right_entry.set_editable(false);
        right_entry.set_hexpand(true);
        right_entry.set_text(&right_root.display().to_string());
        right_entry.set_tooltip_text(Some(&right_root.display().to_string()));

        let refresh_button = gtk::Button::with_label("Refresh");

        path_bar.append(&left_entry);
        path_bar.append(&swap_button);
        path_bar.append(&right_entry);
        path_bar.append(&refresh_button);

        // Filter bar + summary
        let filter_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        filter_bar.set_margin_start(8);
        filter_bar.set_margin_end(8);
        filter_bar.set_margin_top(2);
        filter_bar.set_margin_bottom(6);

        let identical_check = gtk::ToggleButton::with_label("Identical");
        identical_check.set_active(initial_view.show_identical);
        identical_check.add_css_class("flat");
        let left_only_check = gtk::ToggleButton::with_label("Left only");
        left_only_check.set_active(initial_view.show_left_only);
        left_only_check.add_css_class("flat");
        let right_only_check = gtk::ToggleButton::with_label("Right only");
        right_only_check.set_active(initial_view.show_right_only);
        right_only_check.add_css_class("flat");
        let hidden_check = gtk::ToggleButton::with_label("Hidden");
        hidden_check.set_active(initial_view.show_hidden);
        hidden_check.add_css_class("flat");
        let tree_check = gtk::ToggleButton::with_label("Tree");
        tree_check.set_active(initial_view.tree_mode);
        tree_check.add_css_class("flat");

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        // Inline progress (replaces summary counts inside filter_bar so rows never shift)
        let progress_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        progress_box.set_valign(gtk::Align::Center);
        let progress_spinner = gtk::Spinner::new();
        progress_spinner.set_valign(gtk::Align::Center);
        let progress_label = gtk::Label::new(Some("Scanning…"));
        progress_label.add_css_class("dim-label");
        progress_label.set_valign(gtk::Align::Center);
        let cancel_icon = gtk::Image::from_icon_name("action-unavailable-symbolic");
        cancel_icon.add_css_class("error");
        cancel_icon.add_css_class("based-running-cancel-icon");
        let cancel_btn = gtk::Button::new();
        cancel_btn.set_child(Some(&cancel_icon));
        cancel_btn.add_css_class("flat");
        cancel_btn.add_css_class("circular");
        cancel_btn.set_focus_on_click(false);
        cancel_btn.set_valign(gtk::Align::Center);
        cancel_btn.set_cursor_from_name(Some("pointer"));
        progress_box.append(&cancel_btn);
        progress_box.append(&progress_spinner);
        progress_box.append(&progress_label);
        progress_box.set_visible(false);

        let summary_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        summary_box.set_valign(gtk::Align::Center);
        let summary_diff_label = gtk::Label::new(None);
        summary_diff_label.add_css_class("warning");
        summary_diff_label.set_visible(false);
        let summary_label = gtk::Label::new(Some("Scanning…"));
        summary_label.add_css_class("dim-label");
        summary_box.append(&summary_diff_label);
        summary_box.append(&summary_label);

        filter_bar.append(&identical_check);
        filter_bar.append(&left_only_check);
        filter_bar.append(&right_only_check);
        filter_bar.append(&hidden_check);
        filter_bar.append(&tree_check);
        filter_bar.append(&spacer);
        filter_bar.append(&progress_box);
        filter_bar.append(&summary_box);

        // Stale / error banner
        let error_banner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        error_banner.set_margin_start(10);
        error_banner.set_margin_end(10);
        error_banner.set_margin_bottom(4);
        let error_label = gtk::Label::new(None);
        error_label.add_css_class("error");
        error_label.set_halign(gtk::Align::Start);
        error_label.set_wrap(true);
        error_banner.append(&error_label);
        error_banner.set_visible(false);

        // Column header row (with matching SizeGroups and row insets so
        // headers stay aligned with ListView rows in Adwaita).
        let col_groups = ColumnSizeGroups::new();
        let header_widgets = build_column_header(&col_groups);
        let header = header_widgets.row;
        let arrow_spacer = header_widgets.arrow_spacer;
        let location_header = header_widgets.location_header;
        let header_controls = header_widgets.controls;

        // Scrolled ListView
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        selection.set_autoselect(false);
        let list_view = gtk::ListView::new(Some(selection.clone()), None::<gtk::ListItemFactory>);
        list_view.add_css_class("navigation-sidebar");
        list_view.add_css_class("compare-tree");
        list_view.set_single_click_activate(false);
        scroller.set_child(Some(&list_view));

        root.append(&path_bar);
        root.append(&filter_bar);
        root.append(&error_banner);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&header);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&scroller);

        let expanded = Rc::new(RefCell::new(Vec::new()));
        let this = Rc::new(Self {
            root,
            left_entry,
            right_entry,
            refresh_button: refresh_button.clone(),
            stale: Cell::new(false),
            scanning: Cell::new(false),
            copying: Cell::new(false),
            summary_box,
            summary_diff_label,
            summary_label,
            progress_box,
            progress_spinner,
            progress_label,
            cancel_btn: cancel_btn.clone(),
            error_banner,
            error_label,
            scroller,
            list_view,
            store,
            selection,
            rows: RefCell::new(Vec::new()),
            expanded: expanded.clone(),
            filters: Cell::new(Filters {
                show_identical: initial_view.show_identical,
                show_left_only: initial_view.show_left_only,
                show_right_only: initial_view.show_right_only,
            }),
            show_hidden: Cell::new(initial_view.show_hidden),
            tree_mode: Cell::new(initial_view.tree_mode),
            alt_held: Cell::new(false),
            timestamp_cells: Rc::new(RefCell::new(Vec::new())),
            sort: Cell::new((initial_view.sort_column, initial_view.sort_direction)),
            arrow_spacer,
            location_header,
            header_controls: header_controls.clone(),
            current_tree: RefCell::new(None),
            on_event: on_event.clone(),
        });
        this.update_header_state();

        // Build and attach the reusable row factory once.
        let factory = gtk::SignalListItemFactory::new();
        {
            let on_event = on_event.clone();
            let page_weak = Rc::downgrade(&this);
            factory.connect_setup(move |_, obj| {
                let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let row = build_row_widget(&col_groups);
                item.set_child(Some(&row.root));
                if let Some(page) = page_weak.upgrade() {
                    page.timestamp_cells.borrow_mut().push((
                        item.downgrade(),
                        row.left_mod.clone(),
                        row.right_mod.clone(),
                    ));
                }
                // Single-click on the disclosure arrow toggles expand/collapse.
                let arrow_click = gtk::GestureClick::new();
                arrow_click.set_button(gdk::BUTTON_PRIMARY);
                let arrow_page_weak = page_weak.clone();
                let item_weak = item.downgrade();
                arrow_click.connect_pressed(move |gesture, _, _, _| {
                    let Some(page) = arrow_page_weak.upgrade() else {
                        return;
                    };
                    let Some(item) = item_weak.upgrade() else {
                        return;
                    };
                    let Some(boxed) = item
                        .item()
                        .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
                    else {
                        return;
                    };
                    let node = boxed.borrow::<RowData>().node.clone();
                    if !node.is_dir() {
                        return;
                    }
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    page.toggle_expand_and_select(&node.rel_path);
                });
                row.arrow.add_controller(arrow_click);
                // Always show full status text as a tooltip on the symbol.
                attach_status_tooltip(&row.status, item);
                // Always show YYYY-MM-DD HH:MM tooltip on modified timestamps.
                attach_timestamp_tooltip(&row.left_mod, item, |node| node.mtime_left);
                attach_timestamp_tooltip(&row.right_mod, item, |node| node.mtime_right);
                // Keep SingleSelection aligned with the clicked row on button
                // down so regaining focus never flashes the previously selected
                // row before button release.
                let press_select = gtk::GestureClick::new();
                press_select.set_button(gdk::BUTTON_PRIMARY);
                press_select.set_propagation_phase(gtk::PropagationPhase::Capture);
                let select_page_weak = page_weak.clone();
                let item_weak = item.downgrade();
                press_select.connect_pressed(move |_, _, _, _| {
                    let Some(page) = select_page_weak.upgrade() else {
                        return;
                    };
                    let Some(item) = item_weak.upgrade() else {
                        return;
                    };
                    let pos = item.position();
                    if pos != gtk::INVALID_LIST_POSITION && page.selection.selected() != pos {
                        page.selection.set_selected(pos);
                    }
                });
                row.root.add_controller(press_select);
                // Attach secondary-click context menu.
                let click = gtk::GestureClick::new();
                click.set_button(gdk::BUTTON_SECONDARY);
                let on_event = on_event.clone();
                let item_weak = item.downgrade();
                click.connect_pressed(move |gesture, _, x, y| {
                    let Some(item) = item_weak.upgrade() else {
                        return;
                    };
                    let Some(boxed) = item
                        .item()
                        .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
                    else {
                        return;
                    };
                    let data = boxed.borrow::<RowData>().clone();
                    let Some(child) = item.child() else {
                        return;
                    };
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    show_row_popover(&child, x, y, &data.node, &on_event);
                });
                row.root.add_controller(click);
            });
        }
        {
            let page_weak = Rc::downgrade(&this);
            factory.connect_bind(move |_, obj| {
                let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let Some(boxed) = item
                    .item()
                    .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
                else {
                    return;
                };
                let data = boxed.borrow::<RowData>();
                let Some(child) = item.child().and_then(|w| w.downcast::<gtk::Box>().ok()) else {
                    return;
                };
                let (tree_mode, alt_held) = page_weak
                    .upgrade()
                    .map(|p| (p.tree_mode.get(), p.alt_held.get()))
                    .unwrap_or((true, false));
                bind_row_widget(&child, &data, &expanded.borrow(), tree_mode, alt_held);
            });
        }
        this.list_view.set_factory(Some(&factory));

        // Wire path bar buttons
        {
            let on_event = on_event.clone();
            swap_button.connect_clicked(move |_| on_event(FolderCompareEvent::SwapSides));
        }
        {
            let on_event = on_event.clone();
            refresh_button.connect_clicked(move |_| on_event(FolderCompareEvent::Refresh));
        }
        {
            let on_event = on_event.clone();
            cancel_btn.connect_clicked(move |_| on_event(FolderCompareEvent::CancelScan));
        }

        // Wire filter toggles
        {
            let weak = Rc::downgrade(&this);
            identical_check.connect_toggled(move |btn| {
                if let Some(this) = weak.upgrade() {
                    let mut f = this.filters.get();
                    f.show_identical = btn.is_active();
                    this.filters.set(f);
                    this.rebuild_rows();
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            left_only_check.connect_toggled(move |btn| {
                if let Some(this) = weak.upgrade() {
                    let mut f = this.filters.get();
                    f.show_left_only = btn.is_active();
                    this.filters.set(f);
                    this.rebuild_rows();
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            right_only_check.connect_toggled(move |btn| {
                if let Some(this) = weak.upgrade() {
                    let mut f = this.filters.get();
                    f.show_right_only = btn.is_active();
                    this.filters.set(f);
                    this.rebuild_rows();
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            let on_event = on_event.clone();
            hidden_check.connect_toggled(move |btn| {
                let show = btn.is_active();
                if let Some(this) = weak.upgrade() {
                    this.show_hidden.set(show);
                }
                on_event(FolderCompareEvent::ToggleHidden(show));
            });
        }
        {
            let weak = Rc::downgrade(&this);
            tree_check.connect_toggled(move |btn| {
                if let Some(this) = weak.upgrade() {
                    this.set_tree_mode(btn.is_active());
                }
            });
        }
        for (column, _, btn, _) in header_controls.iter() {
            let weak = Rc::downgrade(&this);
            let column = *column;
            btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.toggle_sort_column(column);
                }
            });
        }

        // Wire row activation (double-click / Enter)
        {
            let weak = Rc::downgrade(&this);
            this.list_view.connect_activate(move |_, pos| {
                if let Some(this) = weak.upgrade() {
                    this.activate_row(pos as usize);
                }
            });
        }

        // Keyboard navigation: Alt+Left/Right copy (Shift skips overwrite confirm),
        // Left/Right/Space collapse/expand, Ctrl+Up/Down scroll
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let weak = Rc::downgrade(&this);
            keys.connect_key_pressed(move |_, keyval, _, modifiers| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let alt_only = modifiers.contains(gdk::ModifierType::ALT_MASK)
                    && !modifiers.contains(gdk::ModifierType::CONTROL_MASK)
                    && !modifiers.contains(gdk::ModifierType::SUPER_MASK);
                if crate::ui::is_context_menu_key(keyval, modifiers) {
                    this.open_context_menu_for_selected();
                    return glib::Propagation::Stop;
                }
                if alt_only {
                    let skip_confirm = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
                    match keyval {
                        gdk::Key::Left => {
                            this.copy_selected(false, skip_confirm);
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::Right => {
                            this.copy_selected(true, skip_confirm);
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::F5 if !skip_confirm => {
                            this.refresh_selected();
                            return glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                }
                if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
                    let vadj = this.scroller.vadjustment();
                    let step = vadj.step_increment().max(32.0);
                    match keyval {
                        gdk::Key::Up => {
                            vadj.set_value((vadj.value() - step).max(vadj.lower()));
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::Down => {
                            let max = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                            vadj.set_value((vadj.value() + step).min(max));
                            return glib::Propagation::Stop;
                        }
                        _ => return glib::Propagation::Proceed,
                    }
                }
                match keyval {
                    gdk::Key::Left if this.tree_mode.get() => {
                        this.collapse_selected();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Right if this.tree_mode.get() => {
                        this.expand_selected();
                        glib::Propagation::Stop
                    }
                    gdk::Key::space
                        if this.tree_mode.get()
                            && !modifiers.contains(gdk::ModifierType::ALT_MASK) =>
                    {
                        this.toggle_selected();
                        glib::Propagation::Stop
                    }
                    gdk::Key::F5 => {
                        (this.on_event)(FolderCompareEvent::Refresh);
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
        }
        this.list_view.add_controller(keys);

        this
    }

    pub(crate) fn view_state(&self) -> FolderCompareViewState {
        let filters = self.filters.get();
        let (sort_column, sort_direction) = self.sort.get();
        FolderCompareViewState {
            show_identical: filters.show_identical,
            show_left_only: filters.show_left_only,
            show_right_only: filters.show_right_only,
            show_hidden: self.show_hidden.get(),
            tree_mode: self.tree_mode.get(),
            sort_column,
            sort_direction,
        }
    }

    pub(crate) fn set_alt_held(&self, held: bool) {
        if self.alt_held.replace(held) == held {
            return;
        }
        self.timestamp_cells
            .borrow_mut()
            .retain(|(item_weak, left_mod, right_mod)| {
                let Some(item) = item_weak.upgrade() else {
                    return false;
                };
                if let Some(boxed) = item
                    .item()
                    .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
                {
                    let data = boxed.borrow::<RowData>();
                    left_mod.set_text(&format_opt_date(data.node.mtime_left, held));
                    right_mod.set_text(&format_opt_date(data.node.mtime_right, held));
                }
                true
            });
    }

    pub(crate) fn set_roots(&self, left: &Path, right: &Path) {
        let lt = left.display().to_string();
        let rt = right.display().to_string();
        self.left_entry.set_text(&lt);
        self.left_entry.set_tooltip_text(Some(&lt));
        self.right_entry.set_text(&rt);
        self.right_entry.set_tooltip_text(Some(&rt));
    }

    fn sync_status_bar(&self) {
        if self.scanning.get() {
            self.summary_box.set_visible(false);
            self.cancel_btn.set_visible(true);
            self.progress_spinner.start();
            self.progress_box.set_visible(true);
        } else if self.copying.get() {
            self.summary_box.set_visible(false);
            self.progress_label.set_text("Copying…");
            self.cancel_btn.set_visible(false);
            self.progress_spinner.start();
            self.progress_box.set_visible(true);
        } else {
            self.progress_spinner.stop();
            self.progress_box.set_visible(false);
            self.summary_box.set_visible(true);
        }
    }

    pub(crate) fn set_scanning(&self, count: Option<usize>) {
        match count {
            Some(n) => {
                self.scanning.set(true);
                self.set_stale(false);
                self.progress_label
                    .set_text(&format!("Scanning… {n} entries"));
                self.sync_status_bar();
            }
            None => {
                self.scanning.set(false);
                self.sync_status_bar();
            }
        }
    }

    pub(crate) fn set_copying(&self, active: bool) {
        self.copying.set(active);
        self.sync_status_bar();
    }

    pub(crate) fn is_stale(&self) -> bool {
        self.stale.get()
    }

    pub(crate) fn set_stale(&self, stale: bool) {
        if self.stale.replace(stale) == stale {
            return;
        }
        if stale {
            self.refresh_button.add_css_class("suggested-action");
        } else {
            self.refresh_button.remove_css_class("suggested-action");
        }
    }

    pub(crate) fn set_error(&self, message: Option<&str>) {
        match message {
            Some(msg) => {
                self.error_label.set_text(msg);
                self.error_banner.set_visible(true);
            }
            None => {
                self.error_banner.set_visible(false);
            }
        }
    }

    pub(crate) fn set_tree(&self, tree: &CompareTree) {
        self.set_roots(&tree.left_root, &tree.right_root);
        self.set_error(None);
        self.set_scanning(None);
        self.set_stale(false);
        // Auto-expand top-level folders that contain differences on initial load.
        let is_initial = self.current_tree.borrow().is_none();
        if is_initial {
            let mut expanded = self.expanded.borrow_mut();
            for node in &tree.nodes {
                if node.is_dir() && node.status.is_diff() {
                    expanded.push(node.rel_path.clone());
                }
            }
        }
        *self.current_tree.borrow_mut() = Some(tree.clone());
        self.update_summary(&tree.counts, tree.truncated);
        self.rebuild_rows();
        if is_initial
            && self.selection.selected() == gtk::INVALID_LIST_POSITION
            && self.store.n_items() > 0
            && self
                .list_view
                .root()
                .and_then(|r| r.focus())
                .is_some_and(|w| w == self.list_view || w.is_ancestor(&self.list_view))
        {
            self.selection.set_selected(0);
            self.list_view
                .scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    pub(crate) fn focus_tree(&self) {
        self.list_view.grab_focus();
        let selected = self.selection.selected();
        if selected != gtk::INVALID_LIST_POSITION {
            self.list_view
                .scroll_to(selected, gtk::ListScrollFlags::FOCUS, None);
        } else if self.store.n_items() > 0 {
            self.selection.set_selected(0);
            self.list_view
                .scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    #[cfg(test)]
    pub(crate) fn select_rel_path(&self, rel_path: &Path) -> bool {
        let idx = self
            .rows
            .borrow()
            .iter()
            .position(|r| r.node.rel_path == rel_path);
        let Some(idx) = idx else {
            return false;
        };
        self.selection.set_selected(idx as u32);
        true
    }

    #[cfg(test)]
    pub(crate) fn is_tree_focused(&self) -> bool {
        self.list_view
            .root()
            .and_downcast::<gtk::Window>()
            .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w))
            .is_some_and(|w| w == self.list_view || w.is_ancestor(&self.list_view))
    }

    /// Select the next `Different` file row after `after_rel_path` (wrapping
    /// to the first if none follows).
    pub(crate) fn select_next_diff(&self, after_rel_path: Option<&Path>) {
        let rows = self.rows.borrow();
        let start = after_rel_path
            .and_then(|target| rows.iter().position(|r| r.node.rel_path == target))
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let is_diff_file =
            |r: &RowData| !r.node.is_dir() && r.node.status == CompareStatus::Different;
        let found = rows[start..]
            .iter()
            .position(is_diff_file)
            .map(|off| start + off)
            .or_else(|| rows[..start].iter().position(is_diff_file));
        if let Some(idx) = found {
            self.selection.set_selected(idx as u32);
            self.list_view
                .scroll_to(idx as u32, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    fn update_summary(&self, counts: &CompareCounts, truncated: bool) {
        let mut parts = Vec::new();
        if counts.left_only > 0 {
            parts.push(format!("{} left", counts.left_only));
        }
        if counts.right_only > 0 {
            parts.push(format!("{} right", counts.right_only));
        }
        if counts.type_differs > 0 {
            parts.push(format!("{} type", counts.type_differs));
        }
        if counts.binary_differs > 0 {
            parts.push(format!("{} binary", counts.binary_differs));
        }
        if counts.too_large > 0 {
            parts.push(format!("{} too large", counts.too_large));
        }
        if counts.unreadable > 0 {
            parts.push(format!("{} unreadable", counts.unreadable));
        }
        if truncated {
            parts.push("truncated".to_string());
        }

        if counts.different > 0 {
            self.summary_diff_label
                .set_text(&format!("{} different", counts.different));
            self.summary_diff_label.set_visible(true);
            let rest = if parts.is_empty() {
                String::new()
            } else {
                format!(" · {}", parts.join(" · "))
            };
            self.summary_label.remove_css_class("success");
            self.summary_label.add_css_class("dim-label");
            self.summary_label.set_text(&rest);
        } else {
            self.summary_diff_label.set_visible(false);
            if parts.is_empty() {
                self.summary_label.remove_css_class("dim-label");
                self.summary_label.add_css_class("success");
                self.summary_label.set_text("Folders are identical");
            } else {
                self.summary_label.remove_css_class("success");
                self.summary_label.add_css_class("dim-label");
                self.summary_label.set_text(&parts.join(" · "));
            }
        }
    }

    pub(crate) fn selected_rel_path(&self) -> Option<PathBuf> {
        let idx = self.selection.selected() as usize;
        self.rows.borrow().get(idx).map(|r| r.node.rel_path.clone())
    }

    fn set_tree_mode(&self, tree_mode: bool) {
        if self.tree_mode.replace(tree_mode) == tree_mode {
            return;
        }
        self.update_header_state();
        self.rebuild_rows();
    }

    fn toggle_sort_column(&self, column: CompareSortColumn) {
        if self.tree_mode.get() {
            return;
        }
        let (cur_col, cur_dir) = self.sort.get();
        let next = if cur_col == column {
            let flipped = match cur_dir {
                SortDirection::Ascending => SortDirection::Descending,
                SortDirection::Descending => SortDirection::Ascending,
            };
            (column, flipped)
        } else {
            let default_dir = match column {
                CompareSortColumn::LeftSize
                | CompareSortColumn::LeftModified
                | CompareSortColumn::RightSize
                | CompareSortColumn::RightModified => SortDirection::Descending,
                _ => SortDirection::Ascending,
            };
            (column, default_dir)
        };
        self.sort.set(next);
        self.update_header_state();
        self.rebuild_rows();
    }

    fn update_header_state(&self) {
        let is_tree = self.tree_mode.get();
        let (sort_col, sort_dir) = self.sort.get();
        self.arrow_spacer.set_visible(is_tree);
        self.location_header.set_visible(!is_tree);
        let arrow = match sort_dir {
            SortDirection::Ascending => "▲",
            SortDirection::Descending => "▼",
        };
        for (column, title, btn, label) in self.header_controls.iter() {
            btn.set_can_target(!is_tree);
            btn.set_focusable(!is_tree);
            if !is_tree && *column == sort_col {
                label.set_text(&format!("{title} {arrow}"));
                label.remove_css_class("dim-label");
            } else {
                label.set_text(title);
                label.add_css_class("dim-label");
            }
        }
    }

    fn rebuild_rows(&self) {
        self.rebuild_rows_with_target(None, false);
    }

    fn rebuild_rows_with_target(&self, target_rel: Option<PathBuf>, force_focus: bool) {
        let Some(tree) = self.current_tree.borrow().clone() else {
            return;
        };
        let prev_rel = target_rel.or_else(|| self.selected_rel_path());
        let had_focus = force_focus
            || self
                .list_view
                .root()
                .and_then(|r| r.focus())
                .is_some_and(|w| w == self.list_view || w.is_ancestor(&self.list_view));
        let filters = self.filters.get();
        let mut flat = Vec::new();
        if self.tree_mode.get() {
            let expanded = self.expanded.borrow();
            flatten_nodes(&tree.nodes, 0, filters, &expanded, &mut flat);
        } else {
            let mut leaves = Vec::new();
            flatten_compare_nodes(&tree.nodes, &mut leaves);
            leaves.retain(|node| filters.includes(node.status));
            let (sort_col, sort_dir) = self.sort.get();
            sort_flat_nodes(&mut leaves, sort_col, sort_dir);
            flat.extend(leaves.into_iter().map(|node| RowData { node, depth: 0 }));
        }

        let restore_idx = prev_rel
            .as_deref()
            .and_then(|target| flat.iter().position(|r| r.node.rel_path == target));
        let items: Vec<glib::BoxedAnyObject> = flat
            .iter()
            .cloned()
            .map(glib::BoxedAnyObject::new)
            .collect();
        *self.rows.borrow_mut() = flat;

        let prev_len = self.store.n_items();
        self.store.splice(0, prev_len, &items);
        if let Some(idx) = restore_idx {
            self.selection.set_selected(idx as u32);
            if had_focus {
                self.list_view
                    .scroll_to(idx as u32, gtk::ListScrollFlags::FOCUS, None);
            }
        }
    }

    fn row_widget_for(&self, pos: u32) -> Option<gtk::Widget> {
        let mut target = None;
        self.timestamp_cells
            .borrow_mut()
            .retain(|(item_weak, _, _)| {
                let Some(item) = item_weak.upgrade() else {
                    return false;
                };
                if target.is_none() && item.position() == pos {
                    target = item.child();
                }
                true
            });
        target
    }

    fn open_context_menu_for_selected(&self) {
        let selected = self.selection.selected();
        if selected == gtk::INVALID_LIST_POSITION {
            return;
        }
        let Some(row) = self.rows.borrow().get(selected as usize).cloned() else {
            return;
        };
        if let Some(widget) = self.row_widget_for(selected) {
            let y = (widget.height() as f64 / 2.0).max(1.0);
            show_row_popover(&widget, 24.0, y, &row.node, &self.on_event);
        } else {
            show_row_popover(
                self.list_view.upcast_ref(),
                24.0,
                24.0,
                &row.node,
                &self.on_event,
            );
        }
    }

    fn refresh_selected(&self) {
        let selected = self.selection.selected();
        if selected == gtk::INVALID_LIST_POSITION {
            return;
        }
        let Some(row) = self.rows.borrow().get(selected as usize).cloned() else {
            return;
        };
        (self.on_event)(FolderCompareEvent::RefreshPair(row.node.rel_path));
    }

    fn copy_selected(&self, to_right: bool, skip_confirm: bool) {
        let selected = self.selection.selected();
        if selected == gtk::INVALID_LIST_POSITION {
            return;
        }
        let Some(row) = self.rows.borrow().get(selected as usize).cloned() else {
            return;
        };
        let node = row.node;
        if to_right && can_copy_right(&node) {
            (self.on_event)(FolderCompareEvent::CopyToRight {
                rel_path: node.rel_path,
                skip_confirm,
            });
        } else if !to_right && can_copy_left(&node) {
            (self.on_event)(FolderCompareEvent::CopyToLeft {
                rel_path: node.rel_path,
                skip_confirm,
            });
        }
    }

    fn activate_row(&self, index: usize) {
        let Some(row) = self.rows.borrow().get(index).cloned() else {
            return;
        };
        let node = row.node;
        if node.is_dir() {
            self.toggle_expand(&node.rel_path);
            return;
        }
        match node.status {
            CompareStatus::Different | CompareStatus::LeftOnly | CompareStatus::RightOnly => {
                (self.on_event)(FolderCompareEvent::OpenPair(node.rel_path))
            }
            _ => {}
        }
    }

    fn toggle_expand(&self, rel_path: &Path) {
        self.toggle_expand_inner(rel_path);
        self.rebuild_rows();
    }

    fn toggle_expand_and_select(&self, rel_path: &Path) {
        self.toggle_expand_inner(rel_path);
        self.rebuild_rows_with_target(Some(rel_path.to_path_buf()), true);
    }

    fn toggle_expand_inner(&self, rel_path: &Path) {
        let mut expanded = self.expanded.borrow_mut();
        if let Some(pos) = expanded.iter().position(|p| p == rel_path) {
            expanded.remove(pos);
        } else {
            expanded.push(rel_path.to_path_buf());
        }
    }

    fn toggle_selected(&self) {
        let idx = self.selection.selected() as usize;
        let rel = self
            .rows
            .borrow()
            .get(idx)
            .and_then(|r| r.node.is_dir().then_some(r.node.rel_path.clone()));
        if let Some(path) = rel {
            self.toggle_expand(&path);
        }
    }

    fn expand_selected(&self) {
        let idx = self.selection.selected() as usize;
        let rel = self
            .rows
            .borrow()
            .get(idx)
            .and_then(|r| r.node.is_dir().then_some(r.node.rel_path.clone()));
        let Some(path) = rel else {
            return;
        };
        let changed = {
            let mut expanded = self.expanded.borrow_mut();
            if expanded.contains(&path) {
                false
            } else {
                expanded.push(path);
                true
            }
        };
        if changed {
            self.rebuild_rows();
        }
    }

    fn collapse_selected(&self) {
        let idx = self.selection.selected() as usize;
        let (is_dir, rel_path, parent_idx) = {
            let rows = self.rows.borrow();
            let Some(row) = rows.get(idx) else {
                return;
            };
            let parent_idx = row
                .depth
                .checked_sub(1)
                .and_then(|parent_depth| rows[..idx].iter().rposition(|r| r.depth == parent_depth));
            (row.node.is_dir(), row.node.rel_path.clone(), parent_idx)
        };
        if is_dir {
            let collapsed = {
                let mut expanded = self.expanded.borrow_mut();
                if let Some(pos) = expanded.iter().position(|p| p == &rel_path) {
                    expanded.remove(pos);
                    true
                } else {
                    false
                }
            };
            if collapsed {
                self.rebuild_rows();
                return;
            }
        }
        if let Some(parent_idx) = parent_idx {
            self.selection.set_selected(parent_idx as u32);
            self.list_view
                .scroll_to(parent_idx as u32, gtk::ListScrollFlags::FOCUS, None);
        }
    }
}

fn flatten_nodes(
    nodes: &[CompareNode],
    depth: u32,
    filters: Filters,
    expanded: &[PathBuf],
    out: &mut Vec<RowData>,
) {
    for node in nodes {
        if !filters.includes(node.status) {
            continue;
        }
        out.push(RowData {
            node: node.clone(),
            depth,
        });
        if node.is_dir() && expanded.iter().any(|p| p == &node.rel_path) {
            flatten_nodes(&node.children, depth + 1, filters, expanded, out);
        }
    }
}

#[derive(Clone)]
struct ColumnSizeGroups {
    status: gtk::SizeGroup,
    left_size: gtk::SizeGroup,
    left_mod: gtk::SizeGroup,
    right_size: gtk::SizeGroup,
    right_mod: gtk::SizeGroup,
}

impl ColumnSizeGroups {
    fn new() -> Self {
        Self {
            status: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
            left_size: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
            left_mod: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
            right_size: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
            right_mod: gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal),
        }
    }
}

struct RowWidgets {
    root: gtk::Box,
    arrow: gtk::Label,
    status: gtk::Label,
    left_mod: gtk::Label,
    right_mod: gtk::Label,
}

struct HeaderWidgets {
    row: gtk::Box,
    arrow_spacer: gtk::Box,
    location_header: gtk::Button,
    controls: Rc<Vec<(CompareSortColumn, &'static str, gtk::Button, gtk::Label)>>,
}

/// Width of the disclosure arrow column (and matching header spacer).
const DISCLOSURE_ARROW_WIDTH: i32 = 18;

/// Horizontal inset added around each row by Adwaita's `navigation-sidebar`
/// `ListView` (6px outer margin + 6px inner padding = 12px per side).
const SIDEBAR_ROW_INSET: i32 = 12;

fn build_column_header(groups: &ColumnSizeGroups) -> HeaderWidgets {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_margin_start(SIDEBAR_ROW_INSET + 8);
    row.set_margin_end(SIDEBAR_ROW_INSET + 12);
    row.set_margin_top(4);
    row.set_margin_bottom(4);

    // Spacer matching the row's disclosure arrow column so "Name" lines up
    // with the filename text below.
    let arrow_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    arrow_spacer.set_width_request(DISCLOSURE_ARROW_WIDTH);

    let (name_btn, name_lbl) = sortable_header_button("Name", true, 0.0);
    let (loc_btn, loc_lbl) = sortable_header_button("Location", true, 0.0);
    loc_btn.set_visible(false);
    let (status_btn, status_lbl) = fixed_header_button("Status", 64, 0.5, &groups.status);
    let (left_size_btn, left_size_lbl) =
        fixed_header_button("Left size", 84, 1.0, &groups.left_size);
    let (left_mod_btn, left_mod_lbl) =
        fixed_header_button("Left modified", 112, 1.0, &groups.left_mod);
    let (right_size_btn, right_size_lbl) =
        fixed_header_button("Right size", 84, 1.0, &groups.right_size);
    let (right_mod_btn, right_mod_lbl) =
        fixed_header_button("Right modified", 112, 1.0, &groups.right_mod);

    let text_cols = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    text_cols.set_hexpand(true);
    text_cols.set_homogeneous(true);
    text_cols.append(&name_btn);
    text_cols.append(&loc_btn);

    row.append(&arrow_spacer);
    row.append(&text_cols);
    row.append(&status_btn);
    row.append(&left_size_btn);
    row.append(&left_mod_btn);
    row.append(&right_size_btn);
    row.append(&right_mod_btn);

    let controls = Rc::new(vec![
        (CompareSortColumn::Name, "Name", name_btn, name_lbl),
        (
            CompareSortColumn::Location,
            "Location",
            loc_btn.clone(),
            loc_lbl,
        ),
        (CompareSortColumn::Status, "Status", status_btn, status_lbl),
        (
            CompareSortColumn::LeftSize,
            "Left size",
            left_size_btn,
            left_size_lbl,
        ),
        (
            CompareSortColumn::LeftModified,
            "Left modified",
            left_mod_btn,
            left_mod_lbl,
        ),
        (
            CompareSortColumn::RightSize,
            "Right size",
            right_size_btn,
            right_size_lbl,
        ),
        (
            CompareSortColumn::RightModified,
            "Right modified",
            right_mod_btn,
            right_mod_lbl,
        ),
    ]);

    HeaderWidgets {
        row,
        arrow_spacer,
        location_header: loc_btn,
        controls,
    }
}

fn sortable_header_button(text: &str, hexpand: bool, xalign: f32) -> (gtk::Button, gtk::Label) {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(xalign);
    label.set_hexpand(true);
    label.add_css_class("caption-heading");
    label.add_css_class("dim-label");

    let btn = gtk::Button::new();
    btn.set_child(Some(&label));
    btn.add_css_class("flat");
    btn.add_css_class("compare-sort-header");
    btn.set_focus_on_click(false);
    btn.set_halign(gtk::Align::Fill);
    btn.set_hexpand(hexpand);
    (btn, label)
}

fn fixed_header_button(
    text: &str,
    width: i32,
    xalign: f32,
    group: &gtk::SizeGroup,
) -> (gtk::Button, gtk::Label) {
    let (btn, label) = sortable_header_button(text, false, xalign);
    btn.set_width_request(width);
    group.add_widget(&btn);
    (btn, label)
}

fn build_row_widget(groups: &ColumnSizeGroups) -> RowWidgets {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    root.set_margin_start(8);
    root.set_margin_end(12);
    root.set_margin_top(2);
    root.set_margin_bottom(2);

    let arrow = gtk::Label::new(None);
    arrow.set_width_request(DISCLOSURE_ARROW_WIDTH);
    let name = gtk::Label::new(None);
    name.set_xalign(0.0);
    name.set_hexpand(true);
    name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    attach_ellipsized_tooltip(&name);

    let location = gtk::Label::new(None);
    location.set_xalign(0.0);
    location.set_hexpand(true);
    location.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    location.add_css_class("dim-label");
    location.set_visible(false);
    attach_ellipsized_tooltip(&location);

    let status = fixed_cell_label(64, 0.5, false, false, &groups.status);
    let left_size = fixed_cell_label(84, 1.0, true, true, &groups.left_size);
    let left_mod = fixed_cell_label(112, 1.0, true, false, &groups.left_mod);
    let right_size = fixed_cell_label(84, 1.0, true, true, &groups.right_size);
    let right_mod = fixed_cell_label(112, 1.0, true, false, &groups.right_mod);

    let text_cols = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    text_cols.set_hexpand(true);
    text_cols.set_homogeneous(true);
    text_cols.append(&name);
    text_cols.append(&location);

    root.append(&arrow);
    root.append(&text_cols);
    root.append(&status);
    root.append(&left_size);
    root.append(&left_mod);
    root.append(&right_size);
    root.append(&right_mod);
    RowWidgets {
        root,
        arrow,
        status,
        left_mod,
        right_mod,
    }
}

fn fixed_cell_label(
    width: i32,
    xalign: f32,
    numeric: bool,
    ellipsized_tooltip: bool,
    group: &gtk::SizeGroup,
) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(xalign);
    label.set_width_request(width);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    if numeric {
        label.add_css_class("numeric");
    }
    if ellipsized_tooltip {
        attach_ellipsized_tooltip(&label);
    }
    group.add_widget(&label);
    label
}

fn node_status_label(node: &CompareNode) -> &'static str {
    match (node.is_dir(), node.status) {
        (true, CompareStatus::Different) => "contains diffs",
        (_, CompareStatus::Identical) => "Identical",
        (_, CompareStatus::Different) => "Different",
        (_, CompareStatus::LeftOnly) => "Left only",
        (_, CompareStatus::RightOnly) => "Right only",
        (_, CompareStatus::TypeDiffers) => "Type differs",
        (_, CompareStatus::BinaryDiffers) => "Binary differs",
        (_, CompareStatus::TooLarge) => "Too large",
        (_, CompareStatus::Unreadable) => "Unreadable",
    }
}

fn node_status_symbol(node: &CompareNode) -> (&'static str, Option<&'static str>) {
    match (node.is_dir(), node.status) {
        (true, CompareStatus::Different) => ("△", Some("warning")),
        (_, CompareStatus::Identical) => ("\u{2714}\u{FE0E}", Some("compare-status-identical")),
        (_, CompareStatus::Different) => ("▲", Some("warning")),
        (_, CompareStatus::LeftOnly) => ("◧", Some("dim-label")),
        (_, CompareStatus::RightOnly) => ("◨", Some("dim-label")),
        (_, CompareStatus::TypeDiffers | CompareStatus::BinaryDiffers) => {
            ("▲", Some("compare-status-error"))
        }
        (_, CompareStatus::TooLarge | CompareStatus::Unreadable) => {
            ("\u{26A0}\u{FE0E}", Some("compare-status-error"))
        }
    }
}

fn attach_status_tooltip(label: &gtk::Label, item: &gtk::ListItem) {
    label.set_has_tooltip(true);
    let item_weak = item.downgrade();
    label.connect_query_tooltip(move |_, _, _, _, tooltip| {
        let Some(item) = item_weak.upgrade() else {
            return false;
        };
        let Some(boxed) = item
            .item()
            .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
        else {
            return false;
        };
        let text = node_status_label(&boxed.borrow::<RowData>().node);
        tooltip.set_text(Some(text));
        true
    });
}

fn attach_timestamp_tooltip(
    label: &gtk::Label,
    item: &gtk::ListItem,
    pick: fn(&CompareNode) -> Option<SystemTime>,
) {
    label.set_has_tooltip(true);
    let item_weak = item.downgrade();
    label.connect_query_tooltip(move |_, _, _, _, tooltip| {
        let Some(item) = item_weak.upgrade() else {
            return false;
        };
        let Some(boxed) = item
            .item()
            .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
        else {
            return false;
        };
        let time = pick(&boxed.borrow::<RowData>().node);
        let Some(text) = time.and_then(crate::ui::format_local_time) else {
            return false;
        };
        tooltip.set_text(Some(&text));
        true
    });
}

fn attach_ellipsized_tooltip(label: &gtk::Label) {
    label.set_has_tooltip(true);
    label.connect_query_tooltip(|label, _, _, _, tooltip| {
        let Some(text) = crate::ui::ellipsized_tooltip_text(label) else {
            return false;
        };
        tooltip.set_text(Some(text.as_str()));
        true
    });
}

fn bind_row_widget(
    root: &gtk::Box,
    data: &RowData,
    expanded: &[PathBuf],
    tree_mode: bool,
    alt_held: bool,
) {
    let arrow = root.first_child().and_downcast::<gtk::Label>().unwrap();
    let text_cols = arrow.next_sibling().and_downcast::<gtk::Box>().unwrap();
    let name = text_cols
        .first_child()
        .and_downcast::<gtk::Label>()
        .unwrap();
    let location = name.next_sibling().and_downcast::<gtk::Label>().unwrap();
    let status = text_cols
        .next_sibling()
        .and_downcast::<gtk::Label>()
        .unwrap();
    let left_size = status.next_sibling().and_downcast::<gtk::Label>().unwrap();
    let left_mod = left_size
        .next_sibling()
        .and_downcast::<gtk::Label>()
        .unwrap();
    let right_size = left_mod
        .next_sibling()
        .and_downcast::<gtk::Label>()
        .unwrap();
    let right_mod = right_size
        .next_sibling()
        .and_downcast::<gtk::Label>()
        .unwrap();

    arrow.set_visible(tree_mode);
    location.set_visible(!tree_mode);

    if tree_mode {
        arrow.set_margin_start((data.depth * 16) as i32);
    } else {
        arrow.set_margin_start(0);
        location.set_text(&node_location(&data.node.rel_path));
    }

    if data.node.is_dir() {
        if tree_mode {
            let is_open = expanded.iter().any(|p| p == &data.node.rel_path);
            arrow.set_text(if is_open { "▾" } else { "▸" });
        } else {
            arrow.set_text("");
        }
        name.set_text(&format!("{}/", data.node.name));
    } else {
        arrow.set_text("");
        name.set_text(&data.node.name);
    }

    let (symbol, class) = node_status_symbol(&data.node);
    status.set_text(symbol);
    status.remove_css_class("warning");
    status.remove_css_class("compare-status-identical");
    status.remove_css_class("compare-status-error");
    status.remove_css_class("dim-label");
    if let Some(css) = class {
        status.add_css_class(css);
    }

    left_size.set_text(&format_opt_size(data.node.size_left));
    right_size.set_text(&format_opt_size(data.node.size_right));
    left_mod.set_text(&format_opt_date(data.node.mtime_left, alt_held));
    right_mod.set_text(&format_opt_date(data.node.mtime_right, alt_held));
}

fn format_opt_size(size: Option<u64>) -> String {
    size.map(format_file_size)
        .unwrap_or_else(|| "—".to_string())
}

fn format_opt_date(time: Option<SystemTime>, show_time: bool) -> String {
    let Some(time) = time else {
        return "—".to_string();
    };
    let Ok(secs) = time.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64) else {
        return "—".to_string();
    };
    let Ok(dt) = glib::DateTime::from_unix_local(secs) else {
        return "—".to_string();
    };
    let fmt = if show_time { "%H:%M:%S" } else { "%Y-%m-%d" };
    dt.format(fmt)
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "—".to_string())
}

fn is_replaceable_pair(node: &CompareNode) -> bool {
    matches!(
        node.status,
        CompareStatus::Different | CompareStatus::BinaryDiffers | CompareStatus::TooLarge
    ) && node.kind_left.is_some_and(EntryKind::is_file_like)
        && node.kind_right.is_some_and(EntryKind::is_file_like)
}

fn can_copy_right(node: &CompareNode) -> bool {
    node.status == CompareStatus::LeftOnly || is_replaceable_pair(node)
}

fn can_copy_left(node: &CompareNode) -> bool {
    node.status == CompareStatus::RightOnly || is_replaceable_pair(node)
}

fn append_menu_item(menu: &gio::Menu, label: &str, action: &str, accel: &str) {
    let item = gio::MenuItem::new(Some(label), Some(action));
    item.set_attribute_value("accel", Some(&accel.to_variant()));
    menu.append_item(&item);
}

fn replace_shortcut_return_label(root: &gtk::Widget) {
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if let Some(label) = widget.downcast_ref::<gtk::Label>()
            && label.text() == "Return"
        {
            label.set_text("Enter");
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            stack.push(next);
        }
    }
}

fn show_row_popover(
    target: &gtk::Widget,
    x: f64,
    y: f64,
    node: &CompareNode,
    on_event: &Rc<dyn Fn(FolderCompareEvent)>,
) {
    let is_one_sided = matches!(
        node.status,
        CompareStatus::LeftOnly | CompareStatus::RightOnly
    );
    if node.is_dir() && !is_one_sided {
        return;
    }
    let menu = gio::Menu::new();
    let actions = gio::SimpleActionGroup::new();
    let rel = node.rel_path.clone();

    if !node.is_dir() {
        let primary_label = match node.status {
            CompareStatus::LeftOnly | CompareStatus::RightOnly => Some("Open"),
            CompareStatus::Different => Some("Compare"),
            _ => None,
        };
        if let Some(label) = primary_label {
            let act = gio::SimpleAction::new("open-pair", None);
            let on_event = on_event.clone();
            let rel = rel.clone();
            act.connect_activate(move |_, _| on_event(FolderCompareEvent::OpenPair(rel.clone())));
            actions.add_action(&act);
            append_menu_item(&menu, label, "row.open-pair", "Return");
        }
    }
    if can_copy_right(node) {
        let act = gio::SimpleAction::new("copy-to-right", None);
        let on_event = on_event.clone();
        let rel = rel.clone();
        act.connect_activate(move |_, _| {
            on_event(FolderCompareEvent::CopyToRight {
                rel_path: rel.clone(),
                skip_confirm: false,
            })
        });
        actions.add_action(&act);
        append_menu_item(&menu, "Copy to Right", "row.copy-to-right", "<Alt>Right");
    }
    if can_copy_left(node) {
        let act = gio::SimpleAction::new("copy-to-left", None);
        let on_event = on_event.clone();
        let rel = rel.clone();
        act.connect_activate(move |_, _| {
            on_event(FolderCompareEvent::CopyToLeft {
                rel_path: rel.clone(),
                skip_confirm: false,
            })
        });
        actions.add_action(&act);
        append_menu_item(&menu, "Copy to Left", "row.copy-to-left", "<Alt>Left");
    }
    let refresh = gio::SimpleAction::new("refresh", None);
    let on_event = on_event.clone();
    refresh.connect_activate(move |_, _| on_event(FolderCompareEvent::RefreshPair(rel.clone())));
    actions.add_action(&refresh);
    append_menu_item(&menu, "Refresh", "row.refresh", "<Alt>F5");

    let (parent, px, py) = crate::ui::popover_parent_and_point(target, x, y);
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.set_parent(&parent);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(px, py, 1, 1)));
    popover.insert_action_group("row", Some(&actions));
    crate::ui::install_popover_menu_navigation(&popover, Some("folder-compare-row-menu"));
    crate::ui::popup_menu_popover(&popover, None);
    replace_shortcut_return_label(popover.upcast_ref());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::folder_compare::EntryKind;

    fn make_node(kind_left: Option<EntryKind>, status: CompareStatus) -> CompareNode {
        CompareNode {
            name: "item".to_string(),
            rel_path: PathBuf::from("item"),
            kind_left,
            kind_right: None,
            size_left: None,
            size_right: None,
            mtime_left: None,
            mtime_right: None,
            status,
            children: Vec::new(),
        }
    }

    #[test]
    fn status_symbols_and_labels_cover_all_variants() {
        let cases = [
            (
                make_node(Some(EntryKind::Dir), CompareStatus::Different),
                "contains diffs",
                ("△", Some("warning")),
            ),
            (
                make_node(Some(EntryKind::File), CompareStatus::Identical),
                "Identical",
                ("\u{2714}\u{FE0E}", Some("compare-status-identical")),
            ),
            (
                make_node(Some(EntryKind::File), CompareStatus::Different),
                "Different",
                ("▲", Some("warning")),
            ),
            (
                make_node(Some(EntryKind::File), CompareStatus::LeftOnly),
                "Left only",
                ("◧", Some("dim-label")),
            ),
            (
                make_node(Some(EntryKind::File), CompareStatus::RightOnly),
                "Right only",
                ("◨", Some("dim-label")),
            ),
            (
                make_node(Some(EntryKind::File), CompareStatus::TypeDiffers),
                "Type differs",
                ("▲", Some("compare-status-error")),
            ),
            (
                make_node(Some(EntryKind::File), CompareStatus::BinaryDiffers),
                "Binary differs",
                ("▲", Some("compare-status-error")),
            ),
            (
                make_node(Some(EntryKind::File), CompareStatus::TooLarge),
                "Too large",
                ("\u{26A0}\u{FE0E}", Some("compare-status-error")),
            ),
            (
                make_node(Some(EntryKind::File), CompareStatus::Unreadable),
                "Unreadable",
                ("\u{26A0}\u{FE0E}", Some("compare-status-error")),
            ),
        ];

        for (node, expected_label, expected_symbol) in cases {
            assert_eq!(node_status_label(&node), expected_label);
            assert_eq!(node_status_symbol(&node), expected_symbol);
        }
    }

    fn make_pair_node(
        kind_left: Option<EntryKind>,
        kind_right: Option<EntryKind>,
        status: CompareStatus,
    ) -> CompareNode {
        CompareNode {
            name: "item".to_string(),
            rel_path: PathBuf::from("item"),
            kind_left,
            kind_right,
            size_left: None,
            size_right: None,
            mtime_left: None,
            mtime_right: None,
            status,
            children: Vec::new(),
        }
    }

    #[test]
    fn copy_eligibility_covers_all_statuses_and_kinds() {
        let cases = [
            // One-sided entries (files and folders)
            (
                Some(EntryKind::File),
                None,
                CompareStatus::LeftOnly,
                false,
                true,
            ),
            (
                Some(EntryKind::Dir),
                None,
                CompareStatus::LeftOnly,
                false,
                true,
            ),
            (
                None,
                Some(EntryKind::File),
                CompareStatus::RightOnly,
                true,
                false,
            ),
            (
                None,
                Some(EntryKind::Dir),
                CompareStatus::RightOnly,
                true,
                false,
            ),
            // Replaceable file-like pairs
            (
                Some(EntryKind::File),
                Some(EntryKind::File),
                CompareStatus::Different,
                true,
                true,
            ),
            (
                Some(EntryKind::SymlinkFile),
                Some(EntryKind::File),
                CompareStatus::BinaryDiffers,
                true,
                true,
            ),
            (
                Some(EntryKind::File),
                Some(EntryKind::SymlinkFile),
                CompareStatus::TooLarge,
                true,
                true,
            ),
            // Non-copyable pairs
            (
                Some(EntryKind::Dir),
                Some(EntryKind::Dir),
                CompareStatus::Different,
                false,
                false,
            ),
            (
                Some(EntryKind::File),
                Some(EntryKind::File),
                CompareStatus::Identical,
                false,
                false,
            ),
            (
                Some(EntryKind::Dir),
                Some(EntryKind::File),
                CompareStatus::TypeDiffers,
                false,
                false,
            ),
            (
                Some(EntryKind::File),
                Some(EntryKind::File),
                CompareStatus::Unreadable,
                false,
                false,
            ),
        ];

        for (left, right, status, expect_left, expect_right) in cases {
            let node = make_pair_node(left, right, status);
            assert_eq!(
                can_copy_left(&node),
                expect_left,
                "can_copy_left mismatch for ({left:?}, {right:?}, {status:?})"
            );
            assert_eq!(
                can_copy_right(&node),
                expect_right,
                "can_copy_right mismatch for ({left:?}, {right:?}, {status:?})"
            );
        }
    }
}
