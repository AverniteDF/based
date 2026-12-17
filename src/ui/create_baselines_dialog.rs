//! Modal **Create Baselines** dialog for creating baselines in bulk from the
//! Folder Sidebar context menu.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::baseline_batch::{
    self, CandidateTree, CheckState, NodeId, ScanOptions, ScanResult,
};
use crate::core::baseline_store::BaselineStore;
use crate::core::explorer::MAX_RECURSIVE_ENTRIES;
use crate::core::textstats::format_thousands;

const AUTO_EXPAND_ALL_THRESHOLD: usize = 200;
const SCAN_POLL_INTERVAL: Duration = Duration::from_millis(15);

type ConfirmCallback = Box<dyn FnOnce(Vec<(PathBuf, PathBuf)>)>;

struct BoundRow {
    expander: glib::WeakRef<gtk::TreeExpander>,
    node_id: Cell<Option<NodeId>>,
    check: gtk::CheckButton,
    count_label: gtk::Label,
}

pub(crate) struct CreateBaselinesDialog {
    pub(crate) dialog: adw::Dialog,
    stack: gtk::Stack,
    spinner: gtk::Spinner,
    scanning_label: gtk::Label,
    scroller: gtk::ScrolledWindow,
    list_view: gtk::ListView,
    truncated_label: gtk::Label,
    footer_note: gtk::Box,
    footer_note_icon: gtk::Image,
    footer_note_label: gtk::Label,
    cancel_button: gtk::Button,
    create_button: gtk::Button,
    tree: RefCell<Option<CandidateTree>>,
    selection: RefCell<Option<gtk::SingleSelection>>,
    bound_rows: RefCell<Vec<Rc<BoundRow>>>,
    syncing_checks: Cell<bool>,
    scan_cancel: Arc<AtomicBool>,
    limit: usize,
    on_confirm: RefCell<Option<ConfirmCallback>>,
    #[cfg(test)]
    scan_finished: Cell<bool>,
}

/// Present the **Create Baselines** dialog over `parent`.
pub(crate) fn present(
    parent: &adw::ApplicationWindow,
    store: BaselineStore,
    roots: Vec<PathBuf>,
    excluded_roots: Vec<PathBuf>,
    on_confirm: impl FnOnce(Vec<(PathBuf, PathBuf)>) + 'static,
) {
    let state = CreateBaselinesDialog::new(
        store,
        roots,
        excluded_roots,
        MAX_RECURSIVE_ENTRIES,
        Box::new(on_confirm),
    );
    state.dialog.present(Some(parent));
}

impl CreateBaselinesDialog {
    pub(crate) fn new(
        store: BaselineStore,
        roots: Vec<PathBuf>,
        excluded_roots: Vec<PathBuf>,
        limit: usize,
        on_confirm: ConfirmCallback,
    ) -> Rc<Self> {
        let dialog = adw::Dialog::builder()
            .title("Create Baselines")
            .content_width(560)
            .content_height(520)
            .build();

        let header = adw::HeaderBar::new();

        // Scanning page
        let scanning_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
        scanning_box.set_valign(gtk::Align::Center);
        scanning_box.set_halign(gtk::Align::Center);
        let spinner = gtk::Spinner::new();
        spinner.set_spinning(true);
        spinner.set_size_request(28, 28);
        let scanning_label = gtk::Label::new(Some("Scanning files…"));
        scanning_label.add_css_class("dim-label");
        scanning_box.append(&spinner);
        scanning_box.append(&scanning_label);

        // Empty result page
        let empty_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty_box.set_valign(gtk::Align::Center);
        empty_box.set_halign(gtk::Align::Center);
        let empty_label = gtk::Label::new(Some("No files need a baseline"));
        empty_label.add_css_class("dim-label");
        empty_box.append(&empty_label);

        // Result tree page
        let results_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        results_box.set_margin_top(12);
        results_box.set_margin_bottom(8);
        results_box.set_margin_start(12);
        results_box.set_margin_end(12);

        let list_view =
            gtk::ListView::new(None::<gtk::SelectionModel>, None::<gtk::ListItemFactory>);
        list_view.add_css_class("explorer-tree");
        list_view.set_single_click_activate(false);

        let scroller = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&list_view)
            .build();
        scroller.add_css_class("explorer-tree-scroller");
        scroller.add_css_class("card");

        let truncated_label = gtk::Label::new(None);
        truncated_label.add_css_class("dim-label");
        truncated_label.add_css_class("caption");
        truncated_label.set_xalign(0.0);
        truncated_label.set_visible(false);

        results_box.append(&scroller);
        results_box.append(&truncated_label);

        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        stack.add_named(&scanning_box, Some("scanning"));
        stack.add_named(&empty_box, Some("empty"));
        stack.add_named(&results_box, Some("results"));
        stack.set_visible_child_name("scanning");

        // Footer bar: optional left-aligned status note + right-aligned buttons.
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        footer.set_hexpand(true);
        footer.set_margin_top(8);
        footer.set_margin_bottom(12);
        footer.set_margin_start(12);
        footer.set_margin_end(12);

        // Children are not pointer targets and the tooltip lives only on the
        // container, so hover over the whole note is one tooltip footprint.
        let footer_note_icon = gtk::Image::from_icon_name("edit-copy-symbolic");
        footer_note_icon.add_css_class("dim-label");
        footer_note_icon.set_pixel_size(16);
        footer_note_icon.set_valign(gtk::Align::Center);
        footer_note_icon.set_can_target(false);
        footer_note_icon.set_visible(false);

        let footer_note_label = gtk::Label::new(None);
        footer_note_label.add_css_class("dim-label");
        footer_note_label.set_xalign(0.0);
        footer_note_label.set_valign(gtk::Align::Center);
        footer_note_label.set_can_target(false);
        footer_note_label.set_visible(false);

        let footer_note = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        footer_note.set_margin_start(12);
        footer_note.set_valign(gtk::Align::Center);
        footer_note.append(&footer_note_icon);
        footer_note.append(&footer_note_label);

        let footer_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        footer_spacer.set_hexpand(true);

        let cancel_button = gtk::Button::with_label("Cancel");
        let create_button = gtk::Button::with_label("Create Baselines");
        create_button.add_css_class("suggested-action");
        create_button.set_sensitive(false);

        footer.append(&footer_note);
        footer.append(&footer_spacer);
        footer.append(&cancel_button);
        footer.append(&create_button);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&stack);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&footer);

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&header);
        toolbar_view.set_content(Some(&content));
        dialog.set_child(Some(&toolbar_view));

        let scan_cancel = Arc::new(AtomicBool::new(false));

        let state = Rc::new(Self {
            dialog,
            stack,
            spinner,
            scanning_label,
            scroller,
            list_view,
            truncated_label,
            footer_note,
            footer_note_icon,
            footer_note_label,
            cancel_button,
            create_button,
            tree: RefCell::new(None),
            selection: RefCell::new(None),
            bound_rows: RefCell::new(Vec::new()),
            syncing_checks: Cell::new(false),
            scan_cancel,
            limit,
            on_confirm: RefCell::new(Some(on_confirm)),
            #[cfg(test)]
            scan_finished: Cell::new(false),
        });

        state.wire_signals();
        state.start_scan(store, roots, excluded_roots);
        state
    }

    fn wire_signals(self: &Rc<Self>) {
        // Cancel / Close button
        {
            let weak = Rc::downgrade(self);
            self.cancel_button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.scan_cancel.store(true, Ordering::Relaxed);
                    state.dialog.close();
                }
            });
        }

        // Primary Create button
        {
            let weak = Rc::downgrade(self);
            self.create_button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.confirm_and_close();
                }
            });
        }

        // Keep `state` alive until the dialog closes, then cancel scan & release.
        {
            let keep_alive = RefCell::new(Some(Rc::clone(self)));
            self.dialog.connect_closed(move |_| {
                if let Some(state) = keep_alive.borrow_mut().take() {
                    state.scan_cancel.store(true, Ordering::Relaxed);
                    state.spinner.set_spinning(false);
                    state.on_confirm.borrow_mut().take();
                }
            });
        }

        // Dialog-level keyboard handling: Ctrl+Up/Down scroll tree, Left/Right on footer buttons.
        {
            let key_controller = gtk::EventControllerKey::new();
            key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            key_controller.connect_key_pressed(move |_, key, _, mods| {
                let Some(state) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if mods.contains(gdk::ModifierType::CONTROL_MASK)
                    && !mods.intersects(
                        gdk::ModifierType::ALT_MASK
                            | gdk::ModifierType::SHIFT_MASK
                            | gdk::ModifierType::SUPER_MASK,
                    )
                {
                    match key {
                        gdk::Key::Up => {
                            state
                                .scroller
                                .emit_scroll_child(gtk::ScrollType::StepBackward, false);
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::Down => {
                            state
                                .scroller
                                .emit_scroll_child(gtk::ScrollType::StepForward, false);
                            return glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                }
                if !mods.intersects(
                    gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK,
                ) && matches!(key, gdk::Key::Left | gdk::Key::Right)
                    && state.create_button.is_visible()
                    && state.create_button.is_sensitive()
                {
                    if state.cancel_button.has_focus() {
                        state.focus_widget(&state.create_button);
                        return glib::Propagation::Stop;
                    } else if state.create_button.has_focus() {
                        state.focus_widget(&state.cancel_button);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            self.dialog.add_controller(key_controller);
        }

        // Tree ListView keyboard handling: Left/Right collapse/expand, Space toggles checkbox.
        {
            let key_controller = gtk::EventControllerKey::new();
            key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            key_controller.connect_key_pressed(move |_, key, _, mods| {
                if mods.intersects(
                    gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK,
                ) {
                    return glib::Propagation::Proceed;
                }
                let Some(state) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                match key {
                    gdk::Key::space => {
                        if let Some(node_id) = state.selected_node_id() {
                            state.toggle_node(node_id);
                            state.set_focus_visible();
                            return glib::Propagation::Stop;
                        }
                    }
                    gdk::Key::Right => {
                        if let Some(row) = state.selected_tree_row()
                            && row.is_expandable()
                            && !row.is_expanded()
                        {
                            row.set_expanded(true);
                            state.set_focus_visible();
                            return glib::Propagation::Stop;
                        }
                    }
                    gdk::Key::Left => {
                        if let Some(row) = state.selected_tree_row() {
                            if row.is_expandable() && row.is_expanded() {
                                row.set_expanded(false);
                                state.set_focus_visible();
                                return glib::Propagation::Stop;
                            } else if let Some(parent) = row.parent()
                                && let Some(sel) = state.selection.borrow().as_ref()
                            {
                                let pos = parent.position();
                                sel.set_selected(pos);
                                state
                                    .list_view
                                    .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                                state.set_focus_visible();
                                return glib::Propagation::Stop;
                            }
                        }
                    }
                    _ => {}
                }
                glib::Propagation::Proceed
            });
            self.list_view.add_controller(key_controller);
        }
    }

    fn start_scan(
        self: &Rc<Self>,
        store: BaselineStore,
        roots: Vec<PathBuf>,
        excluded_roots: Vec<PathBuf>,
    ) {
        let cancel = self.scan_cancel.clone();
        let progress = Arc::new(AtomicUsize::new(0));
        let worker_progress = progress.clone();
        let limit = self.limit;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result = baseline_batch::scan_candidates_with_progress(
                &store,
                &ScanOptions {
                    roots: &roots,
                    excluded_roots: &excluded_roots,
                    limit,
                },
                &cancel,
                &worker_progress,
            );
            let _ = tx.send(result);
        });

        let weak = Rc::downgrade(self);
        let mut last_progress_tick = Instant::now();
        glib::timeout_add_local(SCAN_POLL_INTERVAL, move || {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            match rx.try_recv() {
                Ok(Ok(scan_result)) => {
                    state.apply_scan_result(scan_result);
                    glib::ControlFlow::Break
                }
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                    state.spinner.set_spinning(false);
                    #[cfg(test)]
                    state.scan_finished.set(true);
                    glib::ControlFlow::Break
                }
                Err(TryRecvError::Empty) => {
                    if last_progress_tick.elapsed() >= Duration::from_secs(1) {
                        last_progress_tick = Instant::now();
                        let count = progress.load(Ordering::Relaxed);
                        if count > 0 {
                            state.scanning_label.set_text(&format!(
                                "Scanning files… ({})",
                                format_thousands(count)
                            ));
                        }
                    }
                    glib::ControlFlow::Continue
                }
            }
        });
    }

    fn set_footer_note(&self, already_baselined: usize, truncated: bool) {
        if already_baselined == 0 {
            self.footer_note_icon.set_visible(false);
            self.footer_note_label.set_visible(false);
            self.footer_note_label.set_text("");
            self.footer_note.set_tooltip_text(None);
            return;
        }
        let tooltip = match (truncated, already_baselined) {
            (false, 1) => "1 file already has a baseline".to_string(),
            (false, n) => format!("{} files already have baselines", format_thousands(n)),
            (true, 1) => "At least 1 file already has a baseline".to_string(),
            (true, n) => format!(
                "At least {} files already have baselines",
                format_thousands(n)
            ),
        };
        let suffix = if truncated { "+" } else { "" };
        self.footer_note_label.set_text(&format!(
            "× {}{suffix}",
            format_thousands(already_baselined)
        ));
        self.footer_note.set_tooltip_text(Some(&tooltip));
        self.footer_note_icon.set_visible(true);
        self.footer_note_label.set_visible(true);
    }

    fn apply_scan_result(self: &Rc<Self>, result: ScanResult) {
        self.spinner.set_spinning(false);
        #[cfg(test)]
        self.scan_finished.set(true);

        if result.tree.is_empty() {
            self.set_footer_note(0, false);
            self.stack.set_visible_child_name("empty");
            self.cancel_button.set_label("Close");
            self.create_button.set_visible(false);
            self.focus_widget(&self.cancel_button);
            return;
        }

        self.set_footer_note(result.already_baselined, result.truncated);

        let expand_all = result.tree.total_nodes() <= AUTO_EXPAND_ALL_THRESHOLD;
        let root_ids = result.tree.roots().to_vec();
        *self.tree.borrow_mut() = Some(result.tree);

        let root_store = list_store_for_ids(&root_ids);
        let weak_for_children = Rc::downgrade(self);
        let tree_model = gtk::TreeListModel::new(root_store, false, false, move |item| {
            let state = weak_for_children.upgrade()?;
            let node_id = parse_node_id(item)?;
            let tree = state.tree.borrow();
            let node = tree.as_ref()?.node(node_id);
            if !node.is_dir || node.children.is_empty() {
                return None;
            }
            Some(list_store_for_ids(&node.children).upcast())
        });

        // Apply initial expansion policy (default-unchecked folders stay collapsed).
        self.apply_initial_expansion(&tree_model, expand_all);

        let selection = gtk::SingleSelection::new(Some(tree_model));
        selection.set_autoselect(true);
        selection.set_can_unselect(false);

        let factory = self.build_factory();
        self.list_view.set_factory(Some(&factory));
        self.list_view.set_model(Some(&selection));
        *self.selection.borrow_mut() = Some(selection);

        if result.truncated {
            self.truncated_label.set_text(&format!(
                "Only the first {} files were scanned.",
                format_thousands(self.limit)
            ));
            self.truncated_label.set_visible(true);
        } else {
            self.truncated_label.set_visible(false);
        }

        self.update_create_button();
        self.stack.set_visible_child_name("results");

        // Initial focus on the tree's first row once results arrive.
        if let Some(sel) = self.selection.borrow().as_ref()
            && sel.n_items() > 0
        {
            sel.set_selected(0);
            self.list_view
                .scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
        }
        self.focus_widget(&self.list_view);
    }

    fn apply_initial_expansion(&self, tree_model: &gtk::TreeListModel, expand_all: bool) {
        let tree_ref = self.tree.borrow();
        let Some(tree) = tree_ref.as_ref() else {
            return;
        };
        let mut idx = 0u32;
        while idx < tree_model.n_items() {
            if let Some(row) = tree_model.row(idx)
                && let Some(item) = row.item()
                && let Some(node_id) = parse_node_id(&item)
            {
                let node = tree.node(node_id);
                let should_expand =
                    node.is_dir && !node.default_unchecked && (expand_all || row.depth() == 0);
                if should_expand {
                    row.set_expanded(true);
                }
            }
            idx += 1;
        }
    }

    fn build_factory(self: &Rc<Self>) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();

        let weak_setup = Rc::downgrade(self);
        factory.connect_setup(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let expander = gtk::TreeExpander::new();
            expander.set_indent_for_icon(false);

            let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);

            let check = gtk::CheckButton::new();
            check.set_focusable(false);
            check.set_valign(gtk::Align::Center);

            let icon = gtk::Image::new();
            icon.set_valign(gtk::Align::Center);

            let name_label = gtk::Label::new(None);
            name_label.set_xalign(0.0);
            name_label.set_hexpand(true);
            name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

            let count_label = gtk::Label::new(None);
            count_label.add_css_class("dim-label");
            count_label.add_css_class("numeric");
            count_label.set_valign(gtk::Align::Center);
            count_label.set_visible(false);

            row_box.append(&check);
            row_box.append(&icon);
            row_box.append(&name_label);
            row_box.append(&count_label);

            expander.set_child(Some(&row_box));
            list_item.set_child(Some(&expander));

            let bound = Rc::new(BoundRow {
                expander: expander.downgrade(),
                node_id: Cell::new(None),
                check: check.clone(),
                count_label,
            });
            if let Some(state) = weak_setup.upgrade() {
                state.bound_rows.borrow_mut().push(bound.clone());
            }

            let weak_toggle = weak_setup.clone();
            let bound_for_toggle = bound.clone();
            check.connect_toggled(move |_| {
                let Some(state) = weak_toggle.upgrade() else {
                    return;
                };
                if state.syncing_checks.get() {
                    return;
                }
                if let Some(node_id) = bound_for_toggle.node_id.get() {
                    state.toggle_node(node_id);
                }
            });
        });

        let weak_bind = Rc::downgrade(self);
        factory.connect_bind(move |_, list_item| {
            let Some(state) = weak_bind.upgrade() else {
                return;
            };
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(tree_row) = list_item
                .item()
                .and_then(|o| o.downcast::<gtk::TreeListRow>().ok())
            else {
                return;
            };
            let Some(expander) = list_item
                .child()
                .and_then(|w| w.downcast::<gtk::TreeExpander>().ok())
            else {
                return;
            };
            expander.set_list_row(Some(&tree_row));

            let Some(node_id) = tree_row.item().and_then(|item| parse_node_id(&item)) else {
                return;
            };
            let Some(row_box) = expander.child().and_then(|w| w.downcast::<gtk::Box>().ok()) else {
                return;
            };
            let check = row_box
                .first_child()
                .and_then(|w| w.downcast::<gtk::CheckButton>().ok());
            let icon = check
                .as_ref()
                .and_then(|w| w.next_sibling())
                .and_then(|w| w.downcast::<gtk::Image>().ok());
            let name_label = icon
                .as_ref()
                .and_then(|w| w.next_sibling())
                .and_then(|w| w.downcast::<gtk::Label>().ok());
            let count_label = name_label
                .as_ref()
                .and_then(|w| w.next_sibling())
                .and_then(|w| w.downcast::<gtk::Label>().ok());

            let (Some(check), Some(icon), Some(name_label), Some(count_label)) =
                (check, icon, name_label, count_label)
            else {
                return;
            };

            // Record the bound node_id for this expander.
            for row in state.bound_rows.borrow().iter() {
                if row.expander.upgrade().as_ref() == Some(&expander) {
                    row.node_id.set(Some(node_id));
                    break;
                }
            }

            let tree_ref = state.tree.borrow();
            let Some(tree) = tree_ref.as_ref() else {
                return;
            };
            let node = tree.node(node_id);
            icon.set_icon_name(Some(if node.is_dir {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            }));
            name_label.set_text(&node.name);
            state.sync_row_widgets(tree, node_id, &check, &count_label);
        });

        let weak_unbind = Rc::downgrade(self);
        factory.connect_unbind(move |_, list_item| {
            let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            if let Some(expander) = list_item
                .child()
                .and_then(|w| w.downcast::<gtk::TreeExpander>().ok())
            {
                expander.set_list_row(None);
                if let Some(state) = weak_unbind.upgrade() {
                    for row in state.bound_rows.borrow().iter() {
                        if row.expander.upgrade().as_ref() == Some(&expander) {
                            row.node_id.set(None);
                            break;
                        }
                    }
                }
            }
        });

        factory
    }

    fn sync_row_widgets(
        &self,
        tree: &CandidateTree,
        node_id: NodeId,
        check: &gtk::CheckButton,
        count_label: &gtk::Label,
    ) {
        let was_syncing = self.syncing_checks.replace(true);
        match tree.state(node_id) {
            CheckState::Checked => {
                check.set_inconsistent(false);
                check.set_active(true);
            }
            CheckState::Unchecked => {
                check.set_inconsistent(false);
                check.set_active(false);
            }
            CheckState::Mixed => {
                check.set_active(false);
                check.set_inconsistent(true);
            }
        }
        self.syncing_checks.set(was_syncing);

        if tree.node(node_id).is_dir {
            let (checked, total) = tree.counts(node_id);
            count_label.set_text(&format!("{checked}/{total}"));
            count_label.set_visible(true);
        } else {
            count_label.set_visible(false);
        }
    }

    fn refresh_visible_rows(&self) {
        let tree_ref = self.tree.borrow();
        let Some(tree) = tree_ref.as_ref() else {
            return;
        };
        let mut rows = self.bound_rows.borrow_mut();
        rows.retain(|row| row.expander.upgrade().is_some());
        for row in rows.iter() {
            if let Some(node_id) = row.node_id.get() {
                self.sync_row_widgets(tree, node_id, &row.check, &row.count_label);
            }
        }
    }

    fn toggle_node(&self, node_id: NodeId) {
        if let Some(tree) = self.tree.borrow_mut().as_mut() {
            tree.toggle(node_id);
        }
        self.refresh_visible_rows();
        self.update_create_button();
    }

    fn update_create_button(&self) {
        let count = self
            .tree
            .borrow()
            .as_ref()
            .map_or(0, CandidateTree::total_checked);
        let label = if count == 1 {
            "Create Baseline (1)".to_string()
        } else {
            format!("Create Baselines ({count})")
        };
        self.create_button.set_label(&label);
        self.create_button.set_sensitive(count > 0);
    }

    fn confirm_and_close(&self) {
        let files = self
            .tree
            .borrow()
            .as_ref()
            .map(CandidateTree::checked_files)
            .unwrap_or_default();
        let callback = self.on_confirm.borrow_mut().take();
        self.dialog.close();
        if let Some(on_confirm) = callback {
            on_confirm(files);
        }
    }

    fn selected_tree_row(&self) -> Option<gtk::TreeListRow> {
        self.selection
            .borrow()
            .as_ref()?
            .selected_item()?
            .downcast::<gtk::TreeListRow>()
            .ok()
    }

    fn selected_node_id(&self) -> Option<NodeId> {
        let row = self.selected_tree_row()?;
        let item = row.item()?;
        parse_node_id(&item)
    }

    fn set_focus_visible(&self) {
        if let Some(window) = self
            .dialog
            .root()
            .and_then(|r| r.downcast::<gtk::Window>().ok())
        {
            window.set_focus_visible(true);
        }
    }

    fn focus_widget(&self, widget: &impl IsA<gtk::Widget>) {
        widget.grab_focus();
        self.set_focus_visible();
    }

    #[cfg(test)]
    pub(crate) fn scan_finished(&self) -> bool {
        self.scan_finished.get()
    }

    #[cfg(test)]
    pub(crate) fn visible_page_name(&self) -> Option<String> {
        self.stack.visible_child_name().map(|s| s.to_string())
    }

    #[cfg(test)]
    pub(crate) fn create_button_label(&self) -> Option<String> {
        self.create_button.label().map(|s| s.to_string())
    }

    #[cfg(test)]
    pub(crate) fn footer_note_text(&self) -> Option<String> {
        let text = self.footer_note_label.text();
        (!text.is_empty()).then(|| text.to_string())
    }

    #[cfg(test)]
    pub(crate) fn footer_note_tooltip(&self) -> Option<String> {
        self.footer_note.tooltip_text().map(|tip| tip.to_string())
    }

    #[cfg(test)]
    pub(crate) fn footer_note_icon_tooltip(&self) -> Option<String> {
        self.footer_note_icon
            .tooltip_text()
            .map(|tip| tip.to_string())
    }

    #[cfg(test)]
    pub(crate) fn footer_note_label_tooltip(&self) -> Option<String> {
        self.footer_note_label
            .tooltip_text()
            .map(|tip| tip.to_string())
    }

    #[cfg(test)]
    pub(crate) fn footer_note_icon_name(&self) -> Option<String> {
        self.footer_note_icon
            .icon_name()
            .map(|name| name.to_string())
    }

    #[cfg(test)]
    pub(crate) fn toggle_node_by_name_for_test(&self, name: &str) -> bool {
        let target = {
            let tree_ref = self.tree.borrow();
            let Some(tree) = tree_ref.as_ref() else {
                return false;
            };
            (0..tree.total_nodes())
                .map(NodeId)
                .find(|&id| tree.node(id).name == name)
        };
        if let Some(id) = target {
            self.toggle_node(id);
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn click_create_for_test(&self) {
        self.create_button.emit_clicked();
    }
}

fn list_store_for_ids(ids: &[NodeId]) -> gio::ListStore {
    let store = gio::ListStore::new::<gtk::StringObject>();
    for id in ids {
        store.append(&gtk::StringObject::new(&id.0.to_string()));
    }
    store
}

fn parse_node_id(item: &glib::Object) -> Option<NodeId> {
    let obj = item.downcast_ref::<gtk::StringObject>()?;
    obj.string().parse::<usize>().ok().map(NodeId)
}
