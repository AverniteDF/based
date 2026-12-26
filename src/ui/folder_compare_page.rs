//! Folder Compare overview page: path bar, filter toggles, background-scan
//! progress/cancel strip, stale/error banner, and a flat, sortable `ListView`
//! displaying merged left/right entries.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::explorer::format_file_size;
use crate::core::folder_compare::{
    CompareCounts, CompareGroupCriterion, CompareNode, CompareSortColumn, CompareStatus,
    CompareTree, FolderCompareSelection, GroupSelectionCandidate, batch_menu_label, can_copy_left,
    can_copy_right, flatten_compare_nodes, is_summary_openable, matching_group_paths,
    matching_groups_for_row, node_location, plan_batch_candidates, row_side_actions,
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
    BatchCopy {
        rel_paths: Vec<PathBuf>,
        to_right: bool,
        skip_confirm: bool,
    },
    Refresh,
    RefreshPair(PathBuf),
    SwapSides,
    CancelScan,
    ToggleHidden(bool),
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
    batch_progress: Cell<Option<(usize, usize)>>,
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
    selection: gtk::MultiSelection,
    sel_state: RefCell<FolderCompareSelection>,
    multi_select_mode: Cell<bool>,
    syncing_selection: Cell<bool>,
    list_has_visible_focus: Cell<bool>,
    rows: RefCell<Vec<CompareNode>>,
    filters: Cell<Filters>,
    show_hidden: Cell<bool>,
    alt_held: Cell<bool>,
    row_popover_open: Rc<Cell<usize>>,
    timestamp_cells: Rc<RefCell<Vec<TimestampCell>>>,
    sort: Cell<(CompareSortColumn, SortDirection)>,
    header_controls: Rc<Vec<(CompareSortColumn, &'static str, gtk::Button, gtk::Label)>>,
    current_tree: RefCell<Option<CompareTree>>,
    on_event: Rc<dyn Fn(FolderCompareEvent)>,
    self_weak: RefCell<Weak<Self>>,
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

        let summary_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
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
        let selection = gtk::MultiSelection::new(Some(store.clone()));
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
            batch_progress: Cell::new(None),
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
            sel_state: RefCell::new(FolderCompareSelection::new()),
            multi_select_mode: Cell::new(false),
            syncing_selection: Cell::new(false),
            list_has_visible_focus: Cell::new(false),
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
            self_weak: RefCell::new(Weak::new()),
        });
        *this.self_weak.borrow_mut() = Rc::downgrade(&this);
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
                // Capture-phase primary click drives canonical multi-selection
                // state on button down (plain, Ctrl, Shift, Ctrl+Shift) and
                // double-click activation.
                let press_select = gtk::GestureClick::new();
                press_select.set_button(gdk::BUTTON_PRIMARY);
                press_select.set_propagation_phase(gtk::PropagationPhase::Capture);
                let select_page_weak = page_weak.clone();
                let item_weak = item.downgrade();
                press_select.connect_pressed(move |gesture, n_press, _, _| {
                    let Some(page) = select_page_weak.upgrade() else {
                        return;
                    };
                    let Some(item) = item_weak.upgrade() else {
                        return;
                    };
                    let pos = item.position();
                    if pos == gtk::INVALID_LIST_POSITION {
                        return;
                    }
                    let Some(rel_path) = page
                        .rows
                        .borrow()
                        .get(pos as usize)
                        .map(|n| n.rel_path.clone())
                    else {
                        return;
                    };
                    let mods = gesture.current_event_state();
                    let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                    let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
                    page.list_has_visible_focus.set(false);
                    if shift {
                        let visible = page.visible_rel_paths();
                        let prev_multi = page.multi_select_mode.get();
                        let mut sel = page.sel_state.borrow_mut();
                        sel.shift_range(&visible, &rel_path, ctrl);
                        page.multi_select_mode
                            .set(sel.len() >= 2 || (prev_multi && !sel.is_empty()));
                    } else if ctrl {
                        page.apply_ctrl_toggle(rel_path);
                    } else {
                        page.sel_state.borrow_mut().select_only(rel_path);
                        page.multi_select_mode.set(false);
                    }
                    page.list_view.grab_focus();
                    page.list_view
                        .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                    page.sync_model_selection();
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    if n_press == 2 && !ctrl && !shift {
                        page.activate_row(pos as usize);
                    }
                });
                row.root.add_controller(press_select);
                // Attach secondary-click context menu.
                let click = gtk::GestureClick::new();
                click.set_button(gdk::BUTTON_SECONDARY);
                let on_event = on_event.clone();
                let sec_page_weak = page_weak.clone();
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
                    let node = boxed.borrow::<CompareNode>().clone();
                    let Some(child) = item.child() else {
                        return;
                    };
                    let mods =
                        gesture.current_event_state() & gtk::accelerator_get_default_mod_mask();
                    if mods == gdk::ModifierType::ALT_MASK {
                        return;
                    }
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    if let Some(page) = sec_page_weak.upgrade() {
                        let trigger = if mods.contains(gdk::ModifierType::SHIFT_MASK) {
                            RowMenuTrigger::PointerSubmenu
                        } else {
                            RowMenuTrigger::Pointer(column_at_row_x(&child, x))
                        };
                        page.sel_state
                            .borrow_mut()
                            .handle_secondary_click(&node.rel_path);
                        page.sync_model_selection();
                        page.show_row_menu(&child, x, y, &node, trigger);
                    } else {
                        show_row_popover(
                            &child,
                            x,
                            y,
                            &node,
                            None,
                            None,
                            None,
                            &on_event,
                            &popover_open,
                        );
                    }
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
                let node = boxed.borrow::<CompareNode>();
                let Some(child) = item.child().and_then(|w| w.downcast::<gtk::Box>().ok()) else {
                    return;
                };
                let alt_held = page_weak.upgrade().is_some_and(|p| p.alt_held.get());
                bind_row_widget(&child, &node, alt_held);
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
            this.selection.connect_selection_changed(move |_, _, _| {
                if let Some(this) = weak.upgrade()
                    && !this.syncing_selection.get()
                {
                    this.reconcile_from_model();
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
                let tab = keyval == gdk::Key::Tab || keyval == gdk::Key::ISO_Left_Tab;
                let shift_tab = modifiers == gdk::ModifierType::SHIFT_MASK && tab;
                if tab && (modifiers.is_empty() || shift_tab) {
                    let forward = modifiers.is_empty() && keyval == gdk::Key::Tab;
                    this.leave_list_focus(forward);
                    return glib::Propagation::Stop;
                }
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
                if modifiers.contains(gdk::ModifierType::CONTROL_MASK)
                    && !modifiers.contains(gdk::ModifierType::ALT_MASK)
                    && !modifiers.contains(gdk::ModifierType::SUPER_MASK)
                {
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
                        gdk::Key::a | gdk::Key::A => {
                            let visible = this.visible_rel_paths();
                            let mut sel = this.sel_state.borrow_mut();
                            sel.select_all_visible(&visible);
                            this.multi_select_mode.set(sel.len() >= 2);
                            drop(sel);
                            this.sync_model_selection();
                            return glib::Propagation::Stop;
                        }
                        _ => return glib::Propagation::Proceed,
                    }
                }
                let no_ctrl_alt = !modifiers.contains(gdk::ModifierType::CONTROL_MASK)
                    && !modifiers.contains(gdk::ModifierType::ALT_MASK)
                    && !modifiers.contains(gdk::ModifierType::SUPER_MASK);
                if no_ctrl_alt {
                    let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
                    match keyval {
                        gdk::Key::Up | gdk::Key::Down => {
                            let delta = if keyval == gdk::Key::Up { -1 } else { 1 };
                            let visible = this.visible_rel_paths();
                            let prev_multi = this.multi_select_mode.get();
                            let next_idx = {
                                let mut sel = this.sel_state.borrow_mut();
                                let idx = sel.move_focus(&visible, delta, shift);
                                if shift {
                                    this.multi_select_mode
                                        .set(sel.len() >= 2 || (prev_multi && !sel.is_empty()));
                                } else {
                                    this.multi_select_mode.set(false);
                                }
                                idx
                            };
                            this.list_has_visible_focus.set(true);
                            this.sync_model_selection();
                            if let Some(idx) = next_idx {
                                this.list_view.scroll_to(
                                    idx as u32,
                                    gtk::ListScrollFlags::FOCUS,
                                    None,
                                );
                            }
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::space | gdk::Key::KP_Space if !shift => {
                            this.apply_space_toggle();
                            this.list_has_visible_focus.set(true);
                            this.sync_model_selection();
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::Escape if !shift => {
                            if !this.sel_state.borrow().is_empty() || this.multi_select_mode.get() {
                                this.sel_state.borrow_mut().clear();
                                this.multi_select_mode.set(false);
                                this.list_has_visible_focus.set(true);
                                this.sync_model_selection();
                                return glib::Propagation::Stop;
                            }
                            return glib::Propagation::Proceed;
                        }
                        gdk::Key::Return | gdk::Key::KP_Enter if !shift => {
                            if let Some(idx) = this.focused_index() {
                                this.activate_row(idx);
                                return glib::Propagation::Stop;
                            }
                        }
                        _ => {}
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
                    let visible_focus = this
                        .list_view
                        .root()
                        .and_downcast::<gtk::Window>()
                        .is_some_and(|w| w.property::<bool>("focus-visible"));
                    this.list_has_visible_focus.set(visible_focus);
                    if this.focused_index().is_none()
                        && let Some(first) = this.rows.borrow().first().map(|n| n.rel_path.clone())
                    {
                        this.sel_state.borrow_mut().set_focused(Some(first));
                    }
                    this.sync_row_focus_classes_with_focus(true);
                    this.update_copy_buttons_with_focus(true);
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            focus_ctrl.connect_leave(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.list_has_visible_focus.set(false);
                    this.sync_row_focus_classes_with_focus(false);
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
                    let node = boxed.borrow::<CompareNode>();
                    left_mod.set_text(&format_opt_date(node.mtime_left, held));
                    right_mod.set_text(&format_opt_date(node.mtime_right, held));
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
            let text = match self.batch_progress.get() {
                Some((current, total)) if total > 1 => format!("Copying {current} of {total}…"),
                _ => "Copying…".to_string(),
            };
            self.progress_label.set_text(&text);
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
        if !active {
            self.batch_progress.set(None);
        }
        self.sync_status_bar();
    }

    pub(crate) fn set_batch_progress(&self, progress: Option<(usize, usize)>) {
        self.batch_progress.set(progress);
        self.copying.set(progress.is_some());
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
            && self.sel_state.borrow().is_empty()
            && self.store.n_items() > 0
            && self
                .list_view
                .root()
                .and_then(|r| r.focus())
                .is_some_and(|w| w == self.list_view || w.is_ancestor(&self.list_view))
            && let Some(first) = self.rows.borrow().first().map(|n| n.rel_path.clone())
        {
            self.sel_state.borrow_mut().select_only(first);
            self.sync_model_selection();
            self.list_view
                .scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    pub(crate) fn is_content_widget(&self, widget: &gtk::Widget) -> bool {
        let mut current = Some(widget.clone());
        while let Some(w) = current {
            if w.is::<gtk::Scrollbar>() {
                return false;
            }
            if w == self.list_stack {
                return true;
            }
            if w == self.root {
                break;
            }
            current = w.parent();
        }
        false
    }

    pub(crate) fn tab_menu_anchor(
        &self,
        relative_to: &impl IsA<gtk::Widget>,
    ) -> Option<(i32, i32)> {
        let max_x = (self.list_stack.width() as f32 - 1.0).max(0.0);
        let max_y = (self.list_stack.height() as f32 - 1.0).max(0.0);
        if self.list_stack.visible_child_name().as_deref() == Some("list")
            && let Some(focused_idx) = self.focused_index()
            && let Some(row_widget) = self.row_widget_for(focused_idx as u32)
            && row_widget.is_mapped()
        {
            let row_y = (row_widget.height() as f32 / 2.0).max(1.0);
            if let Some(in_stack) =
                row_widget.compute_point(&self.list_stack, &gtk::graphene::Point::new(24.0, row_y))
                && in_stack.y() >= 0.0
                && in_stack.y() <= max_y + 1.0
            {
                let cx = in_stack.x().clamp(0.0, max_x);
                let cy = in_stack.y().clamp(0.0, max_y);
                return self
                    .list_stack
                    .compute_point(relative_to, &gtk::graphene::Point::new(cx, cy))
                    .map(|p| (p.x().round() as i32, p.y().round() as i32));
            }
        }
        let x = 24.0_f32.min(max_x);
        let y = 24.0_f32.min(max_y);
        self.list_stack
            .compute_point(relative_to, &gtk::graphene::Point::new(x, y))
            .map(|p| (p.x().round() as i32, p.y().round() as i32))
    }

    pub(crate) fn focus_list(&self) {
        self.list_view.grab_focus();
        if let Some(idx) = self.focused_index() {
            self.list_view
                .scroll_to(idx as u32, gtk::ListScrollFlags::FOCUS, None);
        } else if self.sel_state.borrow().is_empty()
            && let Some(first) = self.rows.borrow().first().map(|n| n.rel_path.clone())
        {
            self.sel_state.borrow_mut().select_only(first);
            self.sync_model_selection();
            self.list_view
                .scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
        }
        self.sync_row_focus_classes();
        self.update_copy_buttons();
    }

    fn visible_rel_paths(&self) -> Vec<PathBuf> {
        self.rows
            .borrow()
            .iter()
            .map(|n| n.rel_path.clone())
            .collect()
    }

    fn focused_index(&self) -> Option<usize> {
        let sel = self.sel_state.borrow();
        let focused = sel.focused()?;
        self.rows
            .borrow()
            .iter()
            .position(|n| n.rel_path == focused)
    }

    fn reconcile_from_model(&self) {
        let bitset = self.selection.selection();
        let rows = self.rows.borrow();
        let mut selected = Vec::new();
        let mut i = 0u64;
        while i < bitset.size() {
            let pos = bitset.nth(i as u32) as usize;
            if let Some(node) = rows.get(pos) {
                selected.push(node.rel_path.clone());
            }
            i += 1;
        }
        drop(rows);
        if selected.len() == 1 {
            self.sel_state.borrow_mut().select_only(selected[0].clone());
        } else if selected.is_empty() {
            self.sel_state.borrow_mut().clear();
        } else {
            let visible = self.visible_rel_paths();
            let mut sel = self.sel_state.borrow_mut();
            sel.clear();
            for path in selected {
                if visible.contains(&path) {
                    sel.ctrl_toggle(path);
                }
            }
        }
        self.sync_model_selection();
    }

    fn sync_model_selection(&self) {
        self.syncing_selection.set(true);
        let bitset = gtk::Bitset::new_empty();
        let show_multi_outline = {
            let sel = self.sel_state.borrow();
            let rows = self.rows.borrow();
            for (idx, node) in rows.iter().enumerate() {
                if sel.is_selected(&node.rel_path) {
                    bitset.add(idx as u32);
                }
            }
            let len = sel.len();
            let multi = len >= 2 || (self.multi_select_mode.get() && len >= 1);
            self.multi_select_mode.set(multi);
            multi
        };
        let all_mask = gtk::Bitset::new_range(0, self.store.n_items());
        self.selection.set_selection(&bitset, &all_mask);
        if show_multi_outline {
            self.list_view.add_css_class("compare-multi-select");
        } else {
            self.list_view.remove_css_class("compare-multi-select");
        }
        self.syncing_selection.set(false);
        self.sync_row_focus_classes();
        self.update_copy_buttons();
    }

    fn leave_list_focus(&self, forward: bool) {
        if forward {
            self.left_entry.grab_focus();
        } else if let Some((_, _, last_header, _)) = self.header_controls.last() {
            last_header.grab_focus();
        } else {
            self.refresh_button.grab_focus();
        }
        if let Some(window) = self.list_view.root().and_downcast::<gtk::Window>() {
            window.set_focus_visible(true);
        }
    }

    fn sync_row_focus_classes(&self) {
        let has_list_focus = self
            .list_view
            .root()
            .and_then(|r| r.focus())
            .is_some_and(|w| w == self.list_view || w.is_ancestor(&self.list_view));
        self.sync_row_focus_classes_with_focus(has_list_focus);
    }

    fn sync_row_focus_classes_with_focus(&self, has_list_focus: bool) {
        let focused_idx = if has_list_focus {
            self.focused_index().map(|i| i as u32)
        } else {
            None
        };
        self.timestamp_cells
            .borrow_mut()
            .retain(|(item_weak, _, _)| {
                let Some(item) = item_weak.upgrade() else {
                    return false;
                };
                if let Some(row_widget) = item.child().and_then(|c| c.parent()) {
                    if focused_idx == Some(item.position()) {
                        row_widget.add_css_class("compare-row-focused");
                    } else {
                        row_widget.remove_css_class("compare-row-focused");
                    }
                }
                true
            });
    }

    #[cfg(test)]
    pub(crate) fn select_rel_path(&self, rel_path: &Path) -> bool {
        let exists = self.rows.borrow().iter().any(|n| n.rel_path == rel_path);
        if !exists {
            return false;
        }
        self.sel_state
            .borrow_mut()
            .select_only(rel_path.to_path_buf());
        self.sync_model_selection();
        true
    }

    #[cfg(test)]
    pub(crate) fn selected_rel_paths_for_test(&self) -> Vec<PathBuf> {
        self.sel_state.borrow().selected().iter().cloned().collect()
    }

    fn apply_ctrl_toggle(&self, rel_path: PathBuf) {
        let prev_multi = self.multi_select_mode.get();
        let mut sel = self.sel_state.borrow_mut();
        if !prev_multi && sel.len() == 1 && sel.is_selected(&rel_path) {
            // Sole selected row outside multi-select: no-op
            // so it stays selected (and < / > stay enabled).
            sel.set_focused(Some(rel_path));
        } else {
            sel.ctrl_toggle(rel_path);
        }
        self.multi_select_mode
            .set(sel.len() >= 2 || (prev_multi && !sel.is_empty()));
    }

    fn apply_space_toggle(&self) {
        let prev_multi = self.multi_select_mode.get();
        let mut sel = self.sel_state.borrow_mut();
        let sole_selected_focused =
            !prev_multi && sel.len() == 1 && sel.focused().is_some_and(|f| sel.is_selected(f));
        if !sole_selected_focused {
            sel.toggle_focused();
        }
        self.multi_select_mode
            .set(sel.len() >= 2 || (prev_multi && !sel.is_empty()));
    }

    #[cfg(test)]
    pub(crate) fn ctrl_toggle_rel_path_for_test(&self, rel_path: &Path) -> bool {
        let exists = self.rows.borrow().iter().any(|n| n.rel_path == rel_path);
        if !exists {
            return false;
        }
        self.apply_ctrl_toggle(rel_path.to_path_buf());
        self.sync_model_selection();
        true
    }

    #[cfg(test)]
    pub(crate) fn space_toggle_for_test(&self) {
        self.apply_space_toggle();
        self.sync_model_selection();
    }

    #[cfg(test)]
    pub(crate) fn leave_list_focus_for_test(&self, forward: bool) {
        self.leave_list_focus(forward);
    }

    #[cfg(test)]
    pub(crate) fn focused_widget_is_left_entry_for_test(&self) -> bool {
        self.list_view
            .root()
            .and_downcast::<gtk::Window>()
            .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w))
            .is_some_and(|w| w == self.left_entry || w.is_ancestor(&self.left_entry))
    }

    #[cfg(test)]
    pub(crate) fn focused_widget_is_header_for_test(&self) -> bool {
        self.list_view
            .root()
            .and_downcast::<gtk::Window>()
            .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w))
            .is_some_and(|w| {
                self.header_controls
                    .iter()
                    .any(|(_, _, btn, _)| w == *btn || w.is_ancestor(btn))
            })
    }

    #[cfg(test)]
    pub(crate) fn focus_list_for_test(&self) {
        self.list_view.grab_focus();
    }

    #[cfg(test)]
    pub(crate) fn has_multi_select_class_for_test(&self) -> bool {
        self.list_view.has_css_class("compare-multi-select")
    }

    #[cfg(test)]
    pub(crate) fn list_stack_for_test(&self) -> &gtk::Stack {
        &self.list_stack
    }

    #[cfg(test)]
    pub(crate) fn row_widget_for_rel_path_for_test(&self, rel_path: &Path) -> Option<gtk::Widget> {
        let pos = self
            .rows
            .borrow()
            .iter()
            .position(|n| n.rel_path == rel_path)?;
        self.row_widget_for(pos as u32)
    }

    #[cfg(test)]
    pub(crate) fn left_entry_for_test(&self) -> &gtk::Entry {
        &self.left_entry
    }

    #[cfg(test)]
    pub(crate) fn filter_button_for_test(&self) -> &gtk::MenuButton {
        &self.filter_button
    }

    #[cfg(test)]
    pub(crate) fn header_button_for_test(&self) -> &gtk::Button {
        &self.header_controls[0].2
    }

    #[cfg(test)]
    pub(crate) fn set_all_status_filters_for_test(&self, show: bool) {
        self.filters.set(Filters {
            show_identical: show,
            show_different: show,
            show_left_only: show,
            show_right_only: show,
            show_issues: show,
        });
        self.update_filter_indicator();
        self.rebuild_rows();
    }

    #[cfg(test)]
    pub(crate) fn has_visible_row_popover_for_test(&self) -> bool {
        !self.visible_row_popovers().is_empty()
    }

    #[cfg(test)]
    pub(crate) fn row_tooltip_suppression_smoke(&self) -> bool {
        let Some(node) = self.rows.borrow().first().cloned() else {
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
            &node,
            None,
            None,
            None,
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
    fn visible_row_popovers(&self) -> Vec<gtk::PopoverMenu> {
        fn walk(widget: &gtk::Widget, out: &mut Vec<gtk::PopoverMenu>) {
            if let Some(p) = widget.downcast_ref::<gtk::PopoverMenu>()
                && p.is_visible()
            {
                out.push(p.clone());
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                walk(&next, out);
            }
        }
        let mut out = Vec::new();
        walk(self.root.upcast_ref(), &mut out);
        out
    }

    #[cfg(test)]
    pub(crate) fn select_group_hybrid_menu_smoke(&self, rel_path: &Path) {
        let pos = self
            .rows
            .borrow()
            .iter()
            .position(|n| n.rel_path == rel_path)
            .expect("target row should exist");
        let node = self.rows.borrow()[pos].clone();
        assert!(self.select_rel_path(rel_path));
        self.focus_list();
        let row_widget = self
            .row_widget_for(pos as u32)
            .expect("realized row widget should exist");
        let row_box = row_widget
            .downcast_ref::<gtk::Box>()
            .expect("row widget should be a gtk::Box");
        wait_for_row_layout(&row_widget, row_box);

        // 1. Column hit-testing maps every column's allocated center x cleanly.
        assert_eq!(column_at_row_x(&row_widget, -1.0), None);
        let mut location_x = None;
        for (col, label) in row_column_widgets(row_box) {
            let bounds = label
                .compute_bounds(&row_widget)
                .expect("column label bounds should compute");
            let cx = (bounds.x() + bounds.width() / 2.0) as f64;
            assert_eq!(
                column_at_row_x(&row_widget, cx),
                Some(col),
                "center x={cx} should hit {col:?}"
            );
            if col == CompareSortColumn::Location {
                location_x = Some(cx);
            }
        }
        let loc_x = location_x.expect("Location column x should be computed");
        let target_loc = node_location(rel_path);
        let expected_loc_paths: Vec<PathBuf> = {
            let mut set = std::collections::BTreeSet::new();
            for n in self.rows.borrow().iter() {
                if node_location(&n.rel_path) == target_loc {
                    set.insert(n.rel_path.clone());
                }
            }
            set.into_iter().collect()
        };
        assert!(
            expected_loc_paths.len() >= 2,
            "test fixture needs >=2 rows in {target_loc:?}"
        );

        // 2. Pointer right-click over Location shows a single flat item (no submenu).
        let y = (row_widget.height() as f64 / 2.0).max(1.0);
        self.show_row_menu(
            &row_widget,
            loc_x,
            y,
            &node,
            RowMenuTrigger::Pointer(column_at_row_x(&row_widget, loc_x)),
        );
        let popovers = self.visible_row_popovers();
        let ptr_popover = popovers
            .last()
            .cloned()
            .expect("pointer row popover should be visible");
        let model = ptr_popover
            .menu_model()
            .expect("pointer popover should have menu model");
        assert_eq!(model.n_items(), 2, "expected main + group sections");
        let group_sec = model
            .item_link(1, gio::MENU_LINK_SECTION)
            .expect("second section should exist");
        let expected_flat = format!("Select Group ({})", expected_loc_paths.len());
        let flat_label = group_sec
            .item_attribute_value(0, gio::MENU_ATTRIBUTE_LABEL, None)
            .and_then(|v| v.str().map(str::to_string));
        assert_eq!(group_sec.n_items(), 1);
        assert_eq!(flat_label.as_deref(), Some(expected_flat.as_str()));
        assert!(group_sec.item_link(0, gio::MENU_LINK_SUBMENU).is_none());

        // Activate flat action and verify selection + multi-select + focus.
        let _ = ptr_popover.activate_action("row.select-group", None);
        ptr_popover.popdown();
        assert_eq!(self.selected_rel_paths_for_test(), expected_loc_paths);
        assert!(self.has_multi_select_class_for_test());
        assert_eq!(self.selected_rel_path().as_deref(), Some(rel_path));

        // 3. Re-opening pointer menu over Location omits redundant already-selected group.
        self.show_row_menu(
            &row_widget,
            loc_x,
            y,
            &node,
            RowMenuTrigger::Pointer(Some(CompareSortColumn::Location)),
        );
        let popovers = self.visible_row_popovers();
        let redundant_popover = popovers
            .last()
            .cloned()
            .expect("redundant row popover should be visible");
        let redundant_sections = redundant_popover
            .menu_model()
            .map(|m| m.n_items())
            .unwrap_or(0);
        redundant_popover.popdown();
        assert_eq!(
            redundant_sections, 1,
            "already-selected group should be omitted"
        );

        // 4. Shift+right-click and keyboard Menu/Shift+F10 both show the
        //    "Select Group" submenu including Extension.
        for trigger in [RowMenuTrigger::PointerSubmenu, RowMenuTrigger::Keyboard] {
            assert!(self.select_rel_path(rel_path));
            match trigger {
                RowMenuTrigger::PointerSubmenu => {
                    self.show_row_menu(&row_widget, loc_x, y, &node, trigger);
                }
                RowMenuTrigger::Keyboard => {
                    self.open_context_menu_for_selected();
                }
                RowMenuTrigger::Pointer(_) => unreachable!(),
            }
            let popovers = self.visible_row_popovers();
            let sub_popover = popovers
                .last()
                .cloned()
                .expect("submenu row popover should be visible");
            let sub_model = sub_popover
                .menu_model()
                .expect("submenu popover should have menu model");
            assert_eq!(
                sub_model.n_items(),
                2,
                "expected main + Select Group sections"
            );
            let sub_sec = sub_model
                .item_link(1, gio::MENU_LINK_SECTION)
                .expect("second section should exist");
            let submenu_title = sub_sec
                .item_attribute_value(0, gio::MENU_ATTRIBUTE_LABEL, None)
                .and_then(|v| v.str().map(str::to_string));
            let submenu = sub_sec
                .item_link(0, gio::MENU_LINK_SUBMENU)
                .expect("submenu trigger should use a submenu");
            assert_eq!(submenu_title.as_deref(), Some("Select Group"));
            assert!(submenu.n_items() >= 1);
            let expected_sub_loc = format!("Location ({})", expected_loc_paths.len());
            let mut loc_action = None;
            let mut has_ext_entry = false;
            for i in 0..submenu.n_items() {
                let lbl = submenu
                    .item_attribute_value(i, gio::MENU_ATTRIBUTE_LABEL, None)
                    .and_then(|v| v.str().map(str::to_string));
                if lbl.as_deref().is_some_and(|s| s.starts_with("Extension (")) {
                    has_ext_entry = true;
                }
                if lbl.as_deref() == Some(expected_sub_loc.as_str()) {
                    loc_action = submenu
                        .item_attribute_value(i, gio::MENU_ATTRIBUTE_ACTION, None)
                        .and_then(|v| v.str().map(str::to_string));
                }
            }
            assert!(
                has_ext_entry,
                "Extension item should appear in Select Group submenu for .txt row"
            );
            let loc_action =
                loc_action.expect("Location item should appear in Select Group submenu");
            let _ = sub_popover.activate_action(&loc_action, None);
            sub_popover.popdown();
            assert_eq!(self.selected_rel_paths_for_test(), expected_loc_paths);
            assert!(self.has_multi_select_class_for_test());
        }
    }

    #[cfg(test)]
    pub(crate) fn is_list_focused(&self) -> bool {
        self.list_view
            .root()
            .and_downcast::<gtk::Window>()
            .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w))
            .is_some_and(|w| w == self.list_view || w.is_ancestor(&self.list_view))
    }

    /// Select (or, when 2+ rows are selected, focus only) the next `Different`
    /// file row after `after_rel_path` (wrapping to the first if none follows).
    pub(crate) fn select_next_diff(&self, after_rel_path: Option<&Path>) {
        let found = {
            let rows = self.rows.borrow();
            let start = after_rel_path
                .and_then(|target| rows.iter().position(|n| n.rel_path == target))
                .map(|idx| idx + 1)
                .unwrap_or(0);
            let is_diff_file =
                |n: &CompareNode| !n.is_dir() && n.status == CompareStatus::Different;
            rows[start..]
                .iter()
                .position(is_diff_file)
                .map(|off| start + off)
                .or_else(|| rows[..start].iter().position(is_diff_file))
                .map(|idx| (idx, rows[idx].rel_path.clone()))
        };
        if let Some((idx, rel_path)) = found {
            {
                let mut sel = self.sel_state.borrow_mut();
                if sel.should_select_next_diff() {
                    sel.select_only(rel_path);
                } else {
                    sel.set_focused(Some(rel_path));
                }
            }
            self.sync_model_selection();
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
            label.add_css_class("compare-summary-pill");
            label.add_css_class("success");
            self.summary_box.append(&label);
            return;
        }
        for (text, class) in parts {
            let label = gtk::Label::new(Some(&text));
            label.add_css_class("compare-summary-pill");
            label.add_css_class(class);
            self.summary_box.append(&label);
        }
    }

    #[cfg(test)]
    pub(crate) fn selected_rel_path(&self) -> Option<PathBuf> {
        let sel = self.sel_state.borrow();
        if let Some(focused) = sel.focused() {
            return Some(focused.to_path_buf());
        }
        sel.selected().iter().next().cloned()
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
        let visible_paths: Vec<PathBuf> = leaves.iter().map(|n| n.rel_path.clone()).collect();
        let items: Vec<glib::BoxedAnyObject> = leaves
            .iter()
            .cloned()
            .map(glib::BoxedAnyObject::new)
            .collect();
        *self.rows.borrow_mut() = leaves;

        self.sel_state
            .borrow_mut()
            .reconcile_visible(&visible_paths);
        let prev_len = self.store.n_items();
        let is_empty = items.is_empty();
        self.syncing_selection.set(true);
        self.store.splice(0, prev_len, &items);
        self.syncing_selection.set(false);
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
        self.sync_model_selection();
        if had_focus && let Some(idx) = self.focused_index() {
            self.list_view
                .scroll_to(idx as u32, gtk::ListScrollFlags::FOCUS, None);
        }
        // Store splice rebinds visible row widgets asynchronously, so refresh
        // the focus-outline class on idle for sorting, status filters, and resets.
        let weak_idle = self.self_weak.borrow().clone();
        if weak_idle.strong_count() > 0 {
            glib::idle_add_local_once(move || {
                if let Some(this) = weak_idle.upgrade() {
                    this.sync_row_focus_classes();
                }
            });
        }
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
        let (enable_left, enable_right) = if !has_focus {
            (false, false)
        } else {
            let sel = self.sel_state.borrow();
            let rows = self.rows.borrow();
            let mut left = false;
            let mut right = false;
            for node in rows.iter() {
                if sel.is_selected(&node.rel_path) {
                    left |= can_copy_left(node);
                    right |= can_copy_right(node);
                    if left && right {
                        break;
                    }
                }
            }
            (left, right)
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

    fn apply_group_selection(&self, paths: Vec<PathBuf>, focus: PathBuf, focus_visible: bool) {
        let visible: HashSet<PathBuf> = self
            .rows
            .borrow()
            .iter()
            .map(|n| n.rel_path.clone())
            .collect();
        let filtered: Vec<PathBuf> = paths.into_iter().filter(|p| visible.contains(p)).collect();
        if filtered.is_empty() {
            return;
        }
        {
            let mut sel = self.sel_state.borrow_mut();
            sel.select_group(filtered, focus);
            self.multi_select_mode.set(sel.len() >= 2);
        }
        self.list_has_visible_focus.set(focus_visible);
        self.sync_model_selection();
        let weak = self.self_weak.borrow().clone();
        glib::idle_add_local_once(move || {
            let Some(page) = weak.upgrade() else {
                return;
            };
            page.list_view.grab_focus();
            if focus_visible
                && let Some(window) = page.list_view.root().and_downcast::<gtk::Window>()
            {
                window.set_focus_visible(true);
            }
            page.sync_row_focus_classes();
            page.update_copy_buttons();
        });
    }

    fn show_row_menu(
        &self,
        target: &gtk::Widget,
        x: f64,
        y: f64,
        node: &CompareNode,
        trigger: RowMenuTrigger,
    ) {
        let (batch, group_menu) = {
            let sel = self.sel_state.borrow();
            let rows = self.rows.borrow();
            let batch = if sel.len() > 1 {
                let empty_reserved = HashSet::new();
                let right_candidates =
                    plan_batch_candidates(&rows, sel.selected(), true, &empty_reserved);
                let right_count = right_candidates.len();
                let right_overwrites = right_candidates
                    .iter()
                    .filter(|n| n.kind_right.is_some())
                    .count();
                let left_candidates =
                    plan_batch_candidates(&rows, sel.selected(), false, &empty_reserved);
                let left_count = left_candidates.len();
                let left_overwrites = left_candidates
                    .iter()
                    .filter(|n| n.kind_left.is_some())
                    .count();
                let selected_snapshot: Vec<PathBuf> = sel.selected().iter().cloned().collect();
                Some(BatchMenuInfo {
                    selected_snapshot,
                    right_count,
                    right_overwrites,
                    left_count,
                    left_overwrites,
                })
            } else {
                None
            };
            let group_menu = match trigger {
                RowMenuTrigger::Pointer(Some(col)) => matching_group_paths(
                    &rows,
                    node,
                    CompareGroupCriterion::from_column(col),
                    sel.selected(),
                    local_date_key,
                )
                .map(RowGroupMenu::Flat),
                RowMenuTrigger::Pointer(None) => None,
                RowMenuTrigger::PointerSubmenu | RowMenuTrigger::Keyboard => {
                    let groups =
                        matching_groups_for_row(&rows, node, sel.selected(), local_date_key);
                    (!groups.is_empty()).then_some(RowGroupMenu::Submenu(groups))
                }
            };
            (batch, group_menu)
        };
        let on_select_group: Option<Rc<dyn Fn(Vec<PathBuf>)>> = group_menu.as_ref().map(|_| {
            let weak = self.self_weak.borrow().clone();
            let focus = node.rel_path.clone();
            let focus_visible = matches!(trigger, RowMenuTrigger::Keyboard);
            let cb: Rc<dyn Fn(Vec<PathBuf>)> = Rc::new(move |paths| {
                if let Some(page) = weak.upgrade() {
                    page.apply_group_selection(paths, focus.clone(), focus_visible);
                }
            });
            cb
        });
        show_row_popover(
            target,
            x,
            y,
            node,
            batch.as_ref(),
            group_menu.as_ref(),
            on_select_group,
            &self.on_event,
            &self.row_popover_open,
        );
    }

    fn open_context_menu_for_selected(&self) {
        let Some(focused_idx) = self.focused_index() else {
            return;
        };
        let Some(node) = self.rows.borrow().get(focused_idx).cloned() else {
            return;
        };
        if let Some(widget) = self.row_widget_for(focused_idx as u32) {
            let y = (widget.height() as f64 / 2.0).max(1.0);
            self.show_row_menu(&widget, 24.0, y, &node, RowMenuTrigger::Keyboard);
        } else {
            self.show_row_menu(
                self.list_view.upcast_ref(),
                24.0,
                24.0,
                &node,
                RowMenuTrigger::Keyboard,
            );
        }
    }

    fn refresh_selected(&self) {
        let Some(focused_idx) = self.focused_index() else {
            return;
        };
        let Some(rel_path) = self
            .rows
            .borrow()
            .get(focused_idx)
            .map(|n| n.rel_path.clone())
        else {
            return;
        };
        (self.on_event)(FolderCompareEvent::RefreshPair(rel_path));
    }

    fn copy_selected(&self, to_right: bool, skip_confirm: bool) {
        let sel = self.sel_state.borrow();
        if sel.is_empty() {
            return;
        }
        let rows = self.rows.borrow();
        let any_eligible = rows.iter().any(|node| {
            sel.is_selected(&node.rel_path)
                && if to_right {
                    can_copy_right(node)
                } else {
                    can_copy_left(node)
                }
        });
        if !any_eligible {
            return;
        }
        let rel_paths: Vec<PathBuf> = sel.selected().iter().cloned().collect();
        drop(rows);
        drop(sel);
        if rel_paths.len() == 1 {
            let rel_path = rel_paths.into_iter().next().unwrap();
            if to_right {
                (self.on_event)(FolderCompareEvent::CopyToRight {
                    rel_path,
                    skip_confirm,
                });
            } else {
                (self.on_event)(FolderCompareEvent::CopyToLeft {
                    rel_path,
                    skip_confirm,
                });
            }
        } else {
            (self.on_event)(FolderCompareEvent::BatchCopy {
                rel_paths,
                to_right,
                skip_confirm,
            });
        }
    }

    fn activate_row(&self, index: usize) {
        let Some(node) = self.rows.borrow().get(index).cloned() else {
            return;
        };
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
        let text = node_status_label(&boxed.borrow::<CompareNode>());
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
        let time = pick(&boxed.borrow::<CompareNode>());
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

#[cfg(test)]
fn wait_for_row_layout(row_widget: &gtk::Widget, row_box: &gtk::Box) {
    use std::time::{Duration, Instant};

    let context = gtk::glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        for _ in 0..100 {
            if !context.pending() {
                break;
            }
            context.iteration(false);
        }
        let laid_out = row_widget.width() > 0
            && row_column_widgets(row_box).iter().all(|(_, label)| {
                label
                    .compute_bounds(row_widget)
                    .is_some_and(|bounds| bounds.width() > 0.0)
            });
        if laid_out {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for Folder Compare row layout"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn row_column_widgets(root: &gtk::Box) -> [(CompareSortColumn, gtk::Label); 7] {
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
    [
        (CompareSortColumn::Name, name),
        (CompareSortColumn::Location, location),
        (CompareSortColumn::Status, status),
        (CompareSortColumn::LeftSize, left_size),
        (CompareSortColumn::LeftModified, left_mod),
        (CompareSortColumn::RightSize, right_size),
        (CompareSortColumn::RightModified, right_mod),
    ]
}

fn column_at_row_x(row_root: &gtk::Widget, x: f64) -> Option<CompareSortColumn> {
    let row_box = row_root.downcast_ref::<gtk::Box>()?;
    let x = x as f32;
    for (col, label) in row_column_widgets(row_box) {
        if let Some(bounds) = label.compute_bounds(row_root)
            && x >= bounds.x()
            && x <= bounds.x() + bounds.width()
        {
            return Some(col);
        }
    }
    None
}

fn bind_row_widget(root: &gtk::Box, node: &CompareNode, alt_held: bool) {
    let [
        (_, name),
        (_, location),
        (_, status),
        (_, left_size),
        (_, left_mod),
        (_, right_size),
        (_, right_mod),
    ] = row_column_widgets(root);

    location.set_text(&node_location(&node.rel_path));
    if node.is_dir() {
        name.set_text(&format!("{}/", node.name));
    } else {
        name.set_text(&node.name);
    }

    let (symbol, class) = node_status_symbol(node);
    status.set_text(symbol);
    status.remove_css_class("warning");
    status.remove_css_class("compare-status-identical");
    status.remove_css_class("compare-status-error");
    status.remove_css_class("dim-label");
    if let Some(css) = class {
        status.add_css_class(css);
    }

    left_size.set_text(&format_opt_size(node.size_left));
    right_size.set_text(&format_opt_size(node.size_right));
    left_mod.set_text(&format_opt_date(node.mtime_left, alt_held));
    right_mod.set_text(&format_opt_date(node.mtime_right, alt_held));
}

fn format_opt_size(size: Option<u64>) -> String {
    size.map(format_file_size)
        .unwrap_or_else(|| "—".to_string())
}

fn local_date_key(time: SystemTime) -> Option<(i32, i32, i32)> {
    let secs = time.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    let dt = glib::DateTime::from_unix_local(secs).ok()?;
    Some(dt.ymd())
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

#[derive(Clone, Copy)]
enum RowMenuTrigger {
    Pointer(Option<CompareSortColumn>),
    PointerSubmenu,
    Keyboard,
}

enum RowGroupMenu {
    Flat(GroupSelectionCandidate),
    Submenu(Vec<GroupSelectionCandidate>),
}

struct BatchMenuInfo {
    selected_snapshot: Vec<PathBuf>,
    right_count: usize,
    right_overwrites: usize,
    left_count: usize,
    left_overwrites: usize,
}

#[allow(clippy::too_many_arguments)]
fn show_row_popover(
    target: &gtk::Widget,
    x: f64,
    y: f64,
    node: &CompareNode,
    batch: Option<&BatchMenuInfo>,
    group_menu: Option<&RowGroupMenu>,
    on_select_group: Option<Rc<dyn Fn(Vec<PathBuf>)>>,
    on_event: &Rc<dyn Fn(FolderCompareEvent)>,
    row_popover_open: &Rc<Cell<usize>>,
) {
    let is_one_sided = matches!(
        node.status,
        CompareStatus::LeftOnly | CompareStatus::RightOnly
    );
    let summary_openable = is_summary_openable(node);
    let has_batch_actions = batch.is_some_and(|b| b.left_count > 0 || b.right_count > 0);
    let has_group_actions = group_menu.is_some();
    if node.is_dir()
        && !is_one_sided
        && !summary_openable
        && !has_batch_actions
        && !has_group_actions
    {
        return;
    }
    let menu = gio::Menu::new();
    let main_section = gio::Menu::new();
    let actions = gio::SimpleActionGroup::new();
    let rel = node.rel_path.clone();

    if summary_openable {
        let act = gio::SimpleAction::new("open-summary", None);
        let on_event = on_event.clone();
        let rel = rel.clone();
        act.connect_activate(move |_, _| on_event(FolderCompareEvent::OpenSummary(rel.clone())));
        actions.add_action(&act);
        append_menu_item(&main_section, "Open", "row.open-summary", "Return");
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
            append_menu_item(&main_section, label, "row.open-pair", "Return");
        }
    }
    let side_actions = row_side_actions(node);
    if let Some(batch) = batch {
        if batch.right_count > 0 {
            let label = if batch.right_count > 1 {
                batch_menu_label(true, batch.right_count, batch.right_overwrites)
            } else if batch.right_overwrites > 0 {
                "Overwrite Right…".to_string()
            } else {
                "Copy to Right".to_string()
            };
            let act = gio::SimpleAction::new("copy-to-right", None);
            let on_event = on_event.clone();
            let snapshot = batch.selected_snapshot.clone();
            act.connect_activate(move |_, _| {
                on_event(FolderCompareEvent::BatchCopy {
                    rel_paths: snapshot.clone(),
                    to_right: true,
                    skip_confirm: false,
                })
            });
            actions.add_action(&act);
            append_menu_item(&main_section, &label, "row.copy-to-right", "<Alt>Right");
        }
        if batch.left_count > 0 {
            let label = if batch.left_count > 1 {
                batch_menu_label(false, batch.left_count, batch.left_overwrites)
            } else if batch.left_overwrites > 0 {
                "Overwrite Left…".to_string()
            } else {
                "Copy to Left".to_string()
            };
            let act = gio::SimpleAction::new("copy-to-left", None);
            let on_event = on_event.clone();
            let snapshot = batch.selected_snapshot.clone();
            act.connect_activate(move |_, _| {
                on_event(FolderCompareEvent::BatchCopy {
                    rel_paths: snapshot.clone(),
                    to_right: false,
                    skip_confirm: false,
                })
            });
            actions.add_action(&act);
            append_menu_item(&main_section, &label, "row.copy-to-left", "<Alt>Left");
        }
    } else {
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
            append_menu_item(&main_section, label, "row.copy-to-right", "<Alt>Right");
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
            append_menu_item(&main_section, label, "row.copy-to-left", "<Alt>Left");
        }
    }
    let refresh = gio::SimpleAction::new("refresh", None);
    let on_event = on_event.clone();
    refresh.connect_activate(move |_, _| on_event(FolderCompareEvent::RefreshPair(rel.clone())));
    actions.add_action(&refresh);
    append_menu_item(&main_section, "Refresh", "row.refresh", "<Alt>F5");
    menu.append_section(None, &main_section);

    if let (Some(group_menu), Some(on_select_group)) = (group_menu, on_select_group) {
        let group_section = gio::Menu::new();
        match group_menu {
            RowGroupMenu::Flat(candidate) => {
                let act = gio::SimpleAction::new("select-group", None);
                let paths = candidate.paths.clone();
                act.connect_activate(move |_, _| on_select_group(paths.clone()));
                actions.add_action(&act);
                group_section.append(Some(&candidate.flat_menu_label()), Some("row.select-group"));
            }
            RowGroupMenu::Submenu(candidates) => {
                let sub = gio::Menu::new();
                for (idx, candidate) in candidates.iter().enumerate() {
                    let action_name = format!("select-group-{idx}");
                    let act = gio::SimpleAction::new(&action_name, None);
                    let paths = candidate.paths.clone();
                    let on_select_group = on_select_group.clone();
                    act.connect_activate(move |_, _| on_select_group(paths.clone()));
                    actions.add_action(&act);
                    sub.append(
                        Some(&candidate.submenu_item_label()),
                        Some(&format!("row.{action_name}")),
                    );
                }
                group_section.append_submenu(Some("Select Group"), &sub);
            }
        }
        menu.append_section(None, &group_section);
    }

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
    popover.connect_closed(move |pop| {
        let next = popover_open.get().saturating_sub(1);
        popover_open.set(next);
        if next == 0 {
            for weak in &suppressed_weak {
                if let Some(label) = weak.upgrade() {
                    label.set_has_tooltip(true);
                }
            }
        }
        let pop_weak = pop.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(pop) = pop_weak.upgrade()
                && pop.parent().is_some()
            {
                pop.unparent();
            }
        });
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
