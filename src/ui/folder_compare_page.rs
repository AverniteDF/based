//! Folder Compare overview page: path bar, filter toggles, background-scan
//! progress/cancel strip, stale/error banner, and a flat, sortable `ListView`
//! displaying merged left/right entries.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::explorer::format_file_size;
use crate::core::folder_compare::{
    CompareCounts, CompareNode, CompareSortColumn, CompareStatus, CompareTree, can_copy_left,
    can_copy_right, flatten_compare_nodes, is_summary_openable, node_location, row_side_actions,
    sort_flat_nodes,
};
use crate::core::session_layout::FolderCompareViewState;
use crate::core::trash::SortDirection;

/// Events emitted by [`FolderComparePage`] to `AppWindow`.
pub(crate) enum FolderCompareEvent {
    OpenPair(PathBuf),
    OpenSummary(PathBuf),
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
}

/// Filter visibility settings for the Folder Compare overview.
#[derive(Clone, Copy, Debug)]
struct Filters {
    show_identical: bool,
    show_different: bool,
    show_left_only: bool,
    show_right_only: bool,
    show_issues: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            show_identical: true,
            show_different: true,
            show_left_only: true,
            show_right_only: true,
            show_issues: true,
        }
    }
}

impl Filters {
    fn includes(self, status: CompareStatus) -> bool {
        match status {
            CompareStatus::Identical => self.show_identical,
            CompareStatus::Different => self.show_different,
            CompareStatus::LeftOnly => self.show_left_only,
            CompareStatus::RightOnly => self.show_right_only,
            CompareStatus::TypeDiffers
            | CompareStatus::BinaryDiffers
            | CompareStatus::TooLarge
            | CompareStatus::Unreadable => self.show_issues,
        }
    }

    fn all_status_shown(self) -> bool {
        self.show_identical
            && self.show_different
            && self.show_left_only
            && self.show_right_only
            && self.show_issues
    }
}

type TimestampCell = (glib::WeakRef<gtk::ListItem>, gtk::Label, gtk::Label);

/// Widgets and client-side state for the Folder Compare flat overview.
pub(crate) struct FolderComparePage {
    pub(crate) root: gtk::Box,
    left_entry: gtk::Entry,
    right_entry: gtk::Entry,
    refresh_button: gtk::Button,
    filter_button: gtk::MenuButton,
    copy_left_btn: gtk::Button,
    copy_right_btn: gtk::Button,
    stale: Cell<bool>,
    scanning: Cell<bool>,
    copying: Cell<bool>,
    summary_box: gtk::Box,
    progress_box: gtk::Box,
    progress_spinner: gtk::Spinner,
    progress_label: gtk::Label,
    cancel_btn: gtk::Button,
    error_banner: gtk::Box,
    error_label: gtk::Label,
    scroller: gtk::ScrolledWindow,
    list_stack: gtk::Stack,
    empty_label: gtk::Label,
    reset_filters_btn: gtk::Button,
    list_view: gtk::ListView,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    rows: RefCell<Vec<RowData>>,
    filters: Cell<Filters>,
    show_hidden: Cell<bool>,
    alt_held: Cell<bool>,
    row_popover_open: Rc<Cell<usize>>,
    timestamp_cells: Rc<RefCell<Vec<TimestampCell>>>,
    sort: Cell<(CompareSortColumn, SortDirection)>,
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

        let filter_popover = gtk::Popover::new();
        filter_popover.add_css_class("based-trim-popover");
        filter_popover.add_css_class("based-menu-popover");
        filter_popover.set_has_arrow(true);
        let popover_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        popover_box.set_margin_top(6);
        popover_box.set_margin_bottom(6);
        let (identical_btn, identical_check) =
            build_filter_toggle_row("Identical", initial_view.show_identical);
        let (different_btn, different_check) =
            build_filter_toggle_row("Different", initial_view.show_different);
        let (left_only_btn, left_only_check) =
            build_filter_toggle_row("Left Only", initial_view.show_left_only);
        let (right_only_btn, right_only_check) =
            build_filter_toggle_row("Right Only", initial_view.show_right_only);
        let (issues_btn, issues_check) =
            build_filter_toggle_row("Issues", initial_view.show_issues);
        let filter_sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        filter_sep.set_margin_top(4);
        filter_sep.set_margin_bottom(4);
        let (hidden_btn, hidden_check) =
            build_filter_toggle_row("Hidden", initial_view.show_hidden);

        popover_box.append(&identical_btn);
        popover_box.append(&different_btn);
        popover_box.append(&left_only_btn);
        popover_box.append(&right_only_btn);
        popover_box.append(&issues_btn);
        popover_box.append(&filter_sep);
        popover_box.append(&hidden_btn);
        filter_popover.set_child(Some(&popover_box));

        let filter_button = gtk::MenuButton::new();
        filter_button.set_icon_name("view-reveal-symbolic");
        filter_button.add_css_class("flat");
        filter_button.set_focus_on_click(false);
        filter_button.set_valign(gtk::Align::Center);
        filter_button.set_popover(Some(&filter_popover));

        let copy_group = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        copy_group.add_css_class("linked");
        copy_group.set_valign(gtk::Align::Center);
        let copy_left_btn = gtk::Button::from_icon_name("go-previous-symbolic");
        copy_left_btn.set_focus_on_click(false);
        copy_left_btn.set_sensitive(false);
        let copy_right_btn = gtk::Button::from_icon_name("go-next-symbolic");
        copy_right_btn.set_focus_on_click(false);
        copy_right_btn.set_sensitive(false);
        copy_group.append(&copy_left_btn);
        copy_group.append(&copy_right_btn);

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

        filter_bar.append(&filter_button);
        filter_bar.append(&copy_group);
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
        let header_controls = header_widgets.controls;

        // Scrolled ListView
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("based-plain-scroll");
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        selection.set_autoselect(false);
        let list_view = gtk::ListView::new(Some(selection.clone()), None::<gtk::ListItemFactory>);
        list_view.add_css_class("navigation-sidebar");
        list_view.add_css_class("compare-list");
        list_view.set_single_click_activate(false);
        scroller.set_child(Some(&list_view));

        let empty_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty_box.set_halign(gtk::Align::Center);
        empty_box.set_valign(gtk::Align::Center);
        empty_box.set_margin_top(24);
        empty_box.set_margin_bottom(24);

        let empty_label = gtk::Label::new(Some("No matching items"));
        empty_label.add_css_class("dim-label");
        empty_label.set_halign(gtk::Align::Center);

        let reset_filters_btn = gtk::Button::with_label("Reset filters");
        reset_filters_btn.set_halign(gtk::Align::Center);
        reset_filters_btn.set_cursor_from_name(Some("pointer"));
        reset_filters_btn.set_visible(false);

        empty_box.append(&empty_label);
        empty_box.append(&reset_filters_btn);

        let list_stack = gtk::Stack::new();
        list_stack.set_hexpand(true);
        list_stack.set_vexpand(true);
        list_stack.add_named(&scroller, Some("list"));
        list_stack.add_named(&empty_box, Some("empty"));
        list_stack.set_visible_child_name("list");

        root.append(&path_bar);
        root.append(&filter_bar);
        root.append(&error_banner);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&header);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&list_stack);

        let this = Rc::new(Self {
            root,
            left_entry,
            right_entry,
            refresh_button: refresh_button.clone(),
            filter_button: filter_button.clone(),
            copy_left_btn: copy_left_btn.clone(),
            copy_right_btn: copy_right_btn.clone(),
            stale: Cell::new(false),
            scanning: Cell::new(false),
            copying: Cell::new(false),
            summary_box,
            progress_box,
            progress_spinner,
            progress_label,
            cancel_btn: cancel_btn.clone(),
            error_banner,
            error_label,
            scroller,
            list_stack,
            empty_label,
            reset_filters_btn: reset_filters_btn.clone(),
            list_view,
            store,
            selection,
            rows: RefCell::new(Vec::new()),
            filters: Cell::new(Filters {
                show_identical: initial_view.show_identical,
                show_different: initial_view.show_different,
                show_left_only: initial_view.show_left_only,
                show_right_only: initial_view.show_right_only,
                show_issues: initial_view.show_issues,
            }),
            show_hidden: Cell::new(initial_view.show_hidden),
            alt_held: Cell::new(false),
            row_popover_open: Rc::new(Cell::new(0)),
            timestamp_cells: Rc::new(RefCell::new(Vec::new())),
            sort: Cell::new((initial_view.sort_column, initial_view.sort_direction)),
            header_controls: header_controls.clone(),
            current_tree: RefCell::new(None),
            on_event: on_event.clone(),
        });
        this.update_header_state();
        this.update_filter_indicator();

        // Build and attach the reusable row factory once.
        let factory = gtk::SignalListItemFactory::new();
        {
            let on_event = on_event.clone();
            let page_weak = Rc::downgrade(&this);
            let row_popover_open = this.row_popover_open.clone();
            factory.connect_setup(move |_, obj| {
                let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let row = build_row_widget(&col_groups, &row_popover_open);
                item.set_child(Some(&row.root));
                if let Some(page) = page_weak.upgrade() {
                    page.timestamp_cells.borrow_mut().push((
                        item.downgrade(),
                        row.left_mod.clone(),
                        row.right_mod.clone(),
                    ));
                }
                // Always show full status text as a tooltip on the symbol.
                attach_status_tooltip(&row.status, item, &row_popover_open);
                // Always show YYYY-MM-DD HH:MM tooltip on modified timestamps.
                attach_timestamp_tooltip(
                    &row.left_mod,
                    item,
                    |node| node.mtime_left,
                    &row_popover_open,
                );
                attach_timestamp_tooltip(
                    &row.right_mod,
                    item,
                    |node| node.mtime_right,
                    &row_popover_open,
                );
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
                let popover_open = row_popover_open.clone();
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
                    show_row_popover(&child, x, y, &data.node, &on_event, &popover_open);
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
                let alt_held = page_weak.upgrade().is_some_and(|p| p.alt_held.get());
                bind_row_widget(&child, &data, alt_held);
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

        // Wire filter popover toggle rows
        let wire_status_filter =
            |btn: &gtk::Button, check: &gtk::Image, toggle: fn(&mut Filters) -> bool| {
                let weak = Rc::downgrade(&this);
                let check = check.clone();
                btn.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        let mut f = this.filters.get();
                        let active = toggle(&mut f);
                        this.filters.set(f);
                        check.set_opacity(if active { 1.0 } else { 0.0 });
                        this.update_filter_indicator();
                        this.rebuild_rows();
                    }
                });
            };
        wire_status_filter(&identical_btn, &identical_check, |f| {
            f.show_identical = !f.show_identical;
            f.show_identical
        });
        wire_status_filter(&different_btn, &different_check, |f| {
            f.show_different = !f.show_different;
            f.show_different
        });
        wire_status_filter(&left_only_btn, &left_only_check, |f| {
            f.show_left_only = !f.show_left_only;
            f.show_left_only
        });
        wire_status_filter(&right_only_btn, &right_only_check, |f| {
            f.show_right_only = !f.show_right_only;
            f.show_right_only
        });
        wire_status_filter(&issues_btn, &issues_check, |f| {
            f.show_issues = !f.show_issues;
            f.show_issues
        });
        {
            let weak = Rc::downgrade(&this);
            let checks = [
                identical_check.clone(),
                different_check.clone(),
                left_only_check.clone(),
                right_only_check.clone(),
                issues_check.clone(),
            ];
            reset_filters_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.filters.set(Filters::default());
                    for check in &checks {
                        check.set_opacity(1.0);
                    }
                    this.update_filter_indicator();
                    this.rebuild_rows();
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            let check = hidden_check.clone();
            let on_event = on_event.clone();
            hidden_btn.connect_clicked(move |_| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                let show = !this.show_hidden.get();
                this.show_hidden.set(show);
                check.set_opacity(if show { 1.0 } else { 0.0 });
                on_event(FolderCompareEvent::ToggleHidden(show));
            });
        }
        {
            let weak = Rc::downgrade(&this);
            copy_left_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.copy_selected(false, false);
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            copy_right_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.copy_selected(true, false);
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            this.selection.connect_selected_notify(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.update_copy_buttons();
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
        // Ctrl+Up/Down scroll, Alt+F5 refreshes row, F5 rescans.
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
                    gdk::Key::F5 => {
                        (this.on_event)(FolderCompareEvent::Refresh);
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
        }
        let focus_ctrl = gtk::EventControllerFocus::new();
        focus_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let weak = Rc::downgrade(&this);
            focus_ctrl.connect_enter(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.update_copy_buttons_with_focus(true);
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            focus_ctrl.connect_leave(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.update_copy_buttons_with_focus(false);
                }
            });
        }
        this.list_view.add_controller(focus_ctrl);
        this.list_view.add_controller(keys);

        this
    }

    pub(crate) fn view_state(&self) -> FolderCompareViewState {
        let filters = self.filters.get();
        let (sort_column, sort_direction) = self.sort.get();
        FolderCompareViewState {
            show_identical: filters.show_identical,
            show_different: filters.show_different,
            show_left_only: filters.show_left_only,
            show_right_only: filters.show_right_only,
            show_issues: filters.show_issues,
            show_hidden: self.show_hidden.get(),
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
        let is_initial = self.current_tree.borrow().is_none();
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

    pub(crate) fn focus_list(&self) {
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
        self.update_copy_buttons();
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
    pub(crate) fn row_tooltip_suppression_smoke(&self) -> bool {
        let Some(row) = self.rows.borrow().first().cloned() else {
            return false;
        };
        let target: gtk::Widget = self
            .row_widget_for(0)
            .unwrap_or_else(|| self.list_view.clone().upcast());
        let mut before = Vec::new();
        collect_tooltip_labels(self.list_view.upcast_ref(), &mut before);
        if before.is_empty() {
            return false;
        }
        show_row_popover(
            &target,
            24.0,
            12.0,
            &row.node,
            &self.on_event,
            &self.row_popover_open,
        );
        let suppressed =
            self.row_popover_open.get() == 1 && before.iter().all(|l| !l.has_tooltip());
        // Dismiss any open popover parented under the list or its ancestors.
        let mut cur: Option<gtk::Widget> = Some(self.root.clone().upcast());
        while let Some(w) = cur {
            let mut c = w.first_child();
            while let Some(next) = c {
                if let Some(p) = next.downcast_ref::<gtk::PopoverMenu>()
                    && p.is_visible()
                {
                    p.popdown();
                }
                c = next.next_sibling();
            }
            cur = w.parent();
        }
        suppressed
    }

    #[cfg(test)]
    pub(crate) fn is_list_focused(&self) -> bool {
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
        while let Some(child) = self.summary_box.first_child() {
            self.summary_box.remove(&child);
        }
        let mut parts: Vec<(String, &'static str)> = Vec::new();
        if counts.different > 0 {
            parts.push((format!("{} different", counts.different), "warning"));
        }
        if counts.left_only > 0 {
            parts.push((format!("{} left only", counts.left_only), "dim-label"));
        }
        if counts.right_only > 0 {
            parts.push((format!("{} right only", counts.right_only), "dim-label"));
        }
        if counts.type_differs > 0 {
            parts.push((
                format!("{} type mismatch", counts.type_differs),
                "compare-status-error",
            ));
        }
        if counts.binary_differs > 0 {
            parts.push((
                format!("{} binary", counts.binary_differs),
                "compare-status-error",
            ));
        }
        if counts.too_large > 0 {
            parts.push((
                format!("{} too large", counts.too_large),
                "compare-status-error",
            ));
        }
        if counts.unreadable > 0 {
            parts.push((
                format!("{} unreadable", counts.unreadable),
                "compare-status-error",
            ));
        }
        if truncated {
            parts.push(("truncated".to_string(), "dim-label"));
        }

        if parts.is_empty() {
            let label = gtk::Label::new(Some("Folders are identical"));
            label.add_css_class("success");
            self.summary_box.append(&label);
            return;
        }
        for (idx, (text, class)) in parts.into_iter().enumerate() {
            if idx > 0 {
                let sep = gtk::Label::new(Some(" · "));
                sep.add_css_class("dim-label");
                self.summary_box.append(&sep);
            }
            let label = gtk::Label::new(Some(&text));
            label.add_css_class(class);
            self.summary_box.append(&label);
        }
    }

    pub(crate) fn selected_rel_path(&self) -> Option<PathBuf> {
        let idx = self.selection.selected() as usize;
        self.rows.borrow().get(idx).map(|r| r.node.rel_path.clone())
    }

    fn toggle_sort_column(&self, column: CompareSortColumn) {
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
        let (sort_col, sort_dir) = self.sort.get();
        let arrow = match sort_dir {
            SortDirection::Ascending => "▲",
            SortDirection::Descending => "▼",
        };
        for (column, title, _, label) in self.header_controls.iter() {
            if *column == sort_col {
                label.set_text(&format!("{title} {arrow}"));
                label.remove_css_class("dim-label");
            } else {
                label.set_text(title);
                label.add_css_class("dim-label");
            }
        }
    }

    fn rebuild_rows(&self) {
        let Some(tree) = self.current_tree.borrow().clone() else {
            return;
        };
        let prev_rel = self.selected_rel_path();
        let had_focus = self
            .list_view
            .root()
            .and_then(|r| r.focus())
            .is_some_and(|w| w == self.list_view || w.is_ancestor(&self.list_view));
        let filters = self.filters.get();
        let mut leaves = Vec::new();
        flatten_compare_nodes(&tree.nodes, &mut leaves);
        leaves.retain(|node| filters.includes(node.status));
        let (sort_col, sort_dir) = self.sort.get();
        sort_flat_nodes(&mut leaves, sort_col, sort_dir);
        let flat: Vec<RowData> = leaves.into_iter().map(|node| RowData { node }).collect();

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
        let is_empty = items.is_empty();
        self.store.splice(0, prev_len, &items);
        if is_empty {
            let any_total = !tree.nodes.is_empty();
            self.empty_label.set_text(if any_total {
                "No matching items"
            } else {
                "Folders are empty"
            });
            self.reset_filters_btn.set_visible(any_total);
            self.list_stack.set_visible_child_name("empty");
        } else {
            self.list_stack.set_visible_child_name("list");
        }
        if let Some(idx) = restore_idx {
            self.selection.set_selected(idx as u32);
            if had_focus {
                self.list_view
                    .scroll_to(idx as u32, gtk::ListScrollFlags::FOCUS, None);
            }
        }
        self.update_copy_buttons();
    }

    fn update_filter_indicator(&self) {
        if self.filters.get().all_status_shown() {
            self.filter_button.remove_css_class("warning");
        } else {
            self.filter_button.add_css_class("warning");
        }
    }

    fn update_copy_buttons(&self) {
        let has_focus = self
            .list_view
            .root()
            .and_then(|r| r.focus())
            .is_some_and(|w| w == self.list_view || w.is_ancestor(&self.list_view));
        self.update_copy_buttons_with_focus(has_focus);
    }

    fn update_copy_buttons_with_focus(&self, has_focus: bool) {
        let selected = self.selection.selected();
        let (enable_left, enable_right) = if !has_focus || selected == gtk::INVALID_LIST_POSITION {
            (false, false)
        } else {
            self.rows
                .borrow()
                .get(selected as usize)
                .map(|row| (can_copy_left(&row.node), can_copy_right(&row.node)))
                .unwrap_or((false, false))
        };
        self.copy_left_btn.set_sensitive(enable_left);
        self.copy_right_btn.set_sensitive(enable_right);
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
            show_row_popover(
                &widget,
                24.0,
                y,
                &row.node,
                &self.on_event,
                &self.row_popover_open,
            );
        } else {
            show_row_popover(
                self.list_view.upcast_ref(),
                24.0,
                24.0,
                &row.node,
                &self.on_event,
                &self.row_popover_open,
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
        if is_summary_openable(&node) {
            (self.on_event)(FolderCompareEvent::OpenSummary(node.rel_path));
            return;
        }
        if node.is_dir() {
            return;
        }
        match node.status {
            CompareStatus::Different | CompareStatus::LeftOnly | CompareStatus::RightOnly => {
                (self.on_event)(FolderCompareEvent::OpenPair(node.rel_path))
            }
            _ => {}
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
    status: gtk::Label,
    left_mod: gtk::Label,
    right_mod: gtk::Label,
}

struct HeaderWidgets {
    row: gtk::Box,
    controls: Rc<Vec<(CompareSortColumn, &'static str, gtk::Button, gtk::Label)>>,
}

/// Horizontal inset added around each row by Adwaita's `navigation-sidebar`
/// `ListView` (6px outer margin + 6px inner padding = 12px per side).
const SIDEBAR_ROW_INSET: i32 = 12;

fn build_column_header(groups: &ColumnSizeGroups) -> HeaderWidgets {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_margin_start(SIDEBAR_ROW_INSET + 8);
    row.set_margin_end(SIDEBAR_ROW_INSET + 12);
    row.set_margin_top(4);
    row.set_margin_bottom(4);

    let (name_btn, name_lbl) = sortable_header_button("Name", true, 0.0);
    let (loc_btn, loc_lbl) = sortable_header_button("Location", true, 0.0);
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

    row.append(&text_cols);
    row.append(&status_btn);
    row.append(&left_size_btn);
    row.append(&left_mod_btn);
    row.append(&right_size_btn);
    row.append(&right_mod_btn);

    let controls = Rc::new(vec![
        (CompareSortColumn::Name, "Name", name_btn, name_lbl),
        (CompareSortColumn::Location, "Location", loc_btn, loc_lbl),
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

    HeaderWidgets { row, controls }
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
    btn.set_cursor_from_name(Some("pointer"));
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

fn build_row_widget(groups: &ColumnSizeGroups, row_popover_open: &Rc<Cell<usize>>) -> RowWidgets {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    root.set_margin_start(8);
    root.set_margin_end(12);
    root.set_margin_top(2);
    root.set_margin_bottom(2);

    let name = gtk::Label::new(None);
    name.set_xalign(0.0);
    name.set_hexpand(true);
    name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    attach_ellipsized_tooltip(&name, row_popover_open);

    let location = gtk::Label::new(None);
    location.set_xalign(0.0);
    location.set_hexpand(true);
    location.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    location.add_css_class("dim-label");
    attach_ellipsized_tooltip(&location, row_popover_open);

    let status = fixed_cell_label(64, 0.5, false, None, &groups.status);
    let left_size = fixed_cell_label(84, 1.0, true, Some(row_popover_open), &groups.left_size);
    let left_mod = fixed_cell_label(112, 1.0, true, None, &groups.left_mod);
    let right_size = fixed_cell_label(84, 1.0, true, Some(row_popover_open), &groups.right_size);
    let right_mod = fixed_cell_label(112, 1.0, true, None, &groups.right_mod);

    let text_cols = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    text_cols.set_hexpand(true);
    text_cols.set_homogeneous(true);
    text_cols.append(&name);
    text_cols.append(&location);

    root.append(&text_cols);
    root.append(&status);
    root.append(&left_size);
    root.append(&left_mod);
    root.append(&right_size);
    root.append(&right_mod);
    RowWidgets {
        root,
        status,
        left_mod,
        right_mod,
    }
}

fn fixed_cell_label(
    width: i32,
    xalign: f32,
    numeric: bool,
    row_popover_open: Option<&Rc<Cell<usize>>>,
    group: &gtk::SizeGroup,
) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(xalign);
    label.set_width_request(width);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    if numeric {
        label.add_css_class("numeric");
    }
    if let Some(popover_open) = row_popover_open {
        attach_ellipsized_tooltip(&label, popover_open);
    }
    group.add_widget(&label);
    label
}

fn node_status_label(node: &CompareNode) -> &'static str {
    match node.status {
        CompareStatus::Identical => "Identical",
        CompareStatus::Different => "Different",
        CompareStatus::LeftOnly => "Left only",
        CompareStatus::RightOnly => "Right only",
        CompareStatus::TypeDiffers => "Type mismatch",
        CompareStatus::BinaryDiffers => "Binary differs",
        CompareStatus::TooLarge => "Too large",
        CompareStatus::Unreadable => "Unreadable",
    }
}

fn node_status_symbol(node: &CompareNode) -> (&'static str, Option<&'static str>) {
    match node.status {
        CompareStatus::Identical => ("\u{2714}\u{FE0E}", Some("compare-status-identical")),
        CompareStatus::Different => ("▲", Some("warning")),
        CompareStatus::LeftOnly => ("◧", Some("dim-label")),
        CompareStatus::RightOnly => ("◨", Some("dim-label")),
        CompareStatus::TypeDiffers | CompareStatus::BinaryDiffers => {
            ("▲", Some("compare-status-error"))
        }
        CompareStatus::TooLarge | CompareStatus::Unreadable => {
            ("\u{26A0}\u{FE0E}", Some("compare-status-error"))
        }
    }
}

fn attach_status_tooltip(
    label: &gtk::Label,
    item: &gtk::ListItem,
    row_popover_open: &Rc<Cell<usize>>,
) {
    label.set_has_tooltip(true);
    let item_weak = item.downgrade();
    let popover_open = row_popover_open.clone();
    label.connect_query_tooltip(move |_, _, _, _, tooltip| {
        if popover_open.get() > 0 {
            return false;
        }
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
    row_popover_open: &Rc<Cell<usize>>,
) {
    label.set_has_tooltip(true);
    let item_weak = item.downgrade();
    let popover_open = row_popover_open.clone();
    label.connect_query_tooltip(move |_, _, _, _, tooltip| {
        if popover_open.get() > 0 {
            return false;
        }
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

fn attach_ellipsized_tooltip(label: &gtk::Label, row_popover_open: &Rc<Cell<usize>>) {
    label.set_has_tooltip(true);
    let popover_open = row_popover_open.clone();
    label.connect_query_tooltip(move |label, _, _, _, tooltip| {
        if popover_open.get() > 0 {
            return false;
        }
        let Some(text) = crate::ui::ellipsized_tooltip_text(label) else {
            return false;
        };
        tooltip.set_text(Some(text.as_str()));
        true
    });
}

fn collect_tooltip_labels(root: &gtk::Widget, out: &mut Vec<gtk::Label>) {
    if let Some(label) = root.downcast_ref::<gtk::Label>()
        && label.has_tooltip()
    {
        out.push(label.clone());
    }
    let mut child = root.first_child();
    while let Some(next) = child {
        child = next.next_sibling();
        collect_tooltip_labels(&next, out);
    }
}

fn bind_row_widget(root: &gtk::Box, data: &RowData, alt_held: bool) {
    let text_cols = root.first_child().and_downcast::<gtk::Box>().unwrap();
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

    location.set_text(&node_location(&data.node.rel_path));
    if data.node.is_dir() {
        name.set_text(&format!("{}/", data.node.name));
    } else {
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

fn build_filter_toggle_row(label_text: &str, active: bool) -> (gtk::Button, gtk::Image) {
    let check = gtk::Image::from_icon_name("object-select-symbolic");
    check.set_opacity(if active { 1.0 } else { 0.0 });

    let label = gtk::Label::new(Some(label_text));
    label.set_xalign(0.0);
    label.set_hexpand(true);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.append(&check);
    content.append(&label);

    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.add_css_class("flat");
    button.add_css_class("based-tab-menu-check-row");
    (button, check)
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
    row_popover_open: &Rc<Cell<usize>>,
) {
    let is_one_sided = matches!(
        node.status,
        CompareStatus::LeftOnly | CompareStatus::RightOnly
    );
    let summary_openable = is_summary_openable(node);
    if node.is_dir() && !is_one_sided && !summary_openable {
        return;
    }
    let menu = gio::Menu::new();
    let actions = gio::SimpleActionGroup::new();
    let rel = node.rel_path.clone();

    if summary_openable {
        let act = gio::SimpleAction::new("open-summary", None);
        let on_event = on_event.clone();
        let rel = rel.clone();
        act.connect_activate(move |_, _| on_event(FolderCompareEvent::OpenSummary(rel.clone())));
        actions.add_action(&act);
        append_menu_item(&menu, "Open", "row.open-summary", "Return");
    } else if !node.is_dir() {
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
    let side_actions = row_side_actions(node);
    if can_copy_right(node) {
        let label = side_actions
            .right
            .map(|a| a.label())
            .unwrap_or("Copy to Right");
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
        append_menu_item(&menu, label, "row.copy-to-right", "<Alt>Right");
    }
    if can_copy_left(node) {
        let label = side_actions
            .left
            .map(|a| a.label())
            .unwrap_or("Copy to Left");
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
        append_menu_item(&menu, label, "row.copy-to-left", "<Alt>Left");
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

    let scope = target
        .ancestor(gtk::ListView::static_type())
        .unwrap_or_else(|| target.clone());
    let mut suppressed_labels = Vec::new();
    collect_tooltip_labels(&scope, &mut suppressed_labels);
    row_popover_open.set(row_popover_open.get().saturating_add(1));
    for label in &suppressed_labels {
        label.set_has_tooltip(false);
    }
    let suppressed_weak: Vec<glib::WeakRef<gtk::Label>> =
        suppressed_labels.iter().map(|l| l.downgrade()).collect();
    let popover_open = row_popover_open.clone();
    popover.connect_closed(move |_| {
        let next = popover_open.get().saturating_sub(1);
        popover_open.set(next);
        if next == 0 {
            for weak in &suppressed_weak {
                if let Some(label) = weak.upgrade() {
                    label.set_has_tooltip(true);
                }
            }
        }
    });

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
                "Type mismatch",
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
            // Cross-type overwrite (file <-> folder) is now supported.
            (
                Some(EntryKind::Dir),
                Some(EntryKind::File),
                CompareStatus::TypeDiffers,
                true,
                true,
            ),
            // Unsupported type mismatches remain non-copyable.
            (
                Some(EntryKind::Dir),
                Some(EntryKind::SymlinkDir),
                CompareStatus::TypeDiffers,
                false,
                false,
            ),
            (
                Some(EntryKind::File),
                Some(EntryKind::BrokenSymlink),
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
