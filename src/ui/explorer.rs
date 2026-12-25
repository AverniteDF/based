//! Optional, collapsible folder-scoped File Explorer sidebar.
//!
//! Backed by `gtk::ListView` + `gtk::SingleSelection` + `gtk::TreeListModel`,
//! loading subdirectories lazily only when a folder row is expanded.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::baseline_store::{BaselineStore, FolderBaselineStatus};
use crate::core::explorer::{
    self, ExplorerEntry, FileIndexEntry, FileSearchSortColumn, RecursiveListing,
};
use crate::core::recent::RecentDocuments;
use crate::core::trash::{self, SortDirection, TrashEntry, TrashSortColumn, TrashStore};
use crate::ui::display_path;

const HIDDEN_SHOWN_ICON: &str = "view-reveal-symbolic";
const HIDDEN_CONCEALED_ICON: &str = "view-conceal-symbolic";
const AUTO_REFRESH_INTERVAL_SECS: u32 = 3;
const POPOVER_MIN_WIDTH: i32 = 240;
const POPOVER_MAX_WIDTH: i32 = 560;
const TRASH_POPOVER_MIN_WIDTH: i32 = 620;
const TRASH_POPOVER_MAX_WIDTH: i32 = 880;
const SEARCH_POPOVER_MIN_WIDTH: i32 = 620;
const SEARCH_POPOVER_MAX_WIDTH: i32 = 900;
const SEARCH_POPOVER_MAX_ROWS: usize = 200;

type BaselineInputs = (BaselineStore, HashMap<PathBuf, String>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipboardOp {
    Cut,
    Copy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExplorerClipboard {
    op: ClipboardOp,
    entries: Vec<ExplorerEntry>,
}

pub(crate) enum ExplorerAction {
    OpenFiles(Vec<PathBuf>),
    OpenAsRoot(PathBuf),
    OpenParentFolder,
    FindInFolder(PathBuf),
    NewFile {
        parent_dir: PathBuf,
    },
    NewFolder {
        parent_dir: PathBuf,
    },
    Rename {
        path: PathBuf,
        is_dir: bool,
    },
    MoveEntries {
        entries: Vec<ExplorerEntry>,
        dest_dir: PathBuf,
    },
    CopyEntries {
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
    },
    CopyName(PathBuf),
    CopyFullPath(PathBuf),
    CopyFullPathWithToast(PathBuf),
    DeleteEntries(Vec<ExplorerEntry>),
    CreateBaselines(Vec<PathBuf>),
    TrashOpenFile(PathBuf),
    TrashRestoreEntries(Vec<TrashEntry>),
    TrashDeleteEntries(Vec<TrashEntry>),
    TrashEmpty,
    OpenTrashFolder,
    OpenTerminal(PathBuf),
    ListingError(String),
    ReturnFocus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListingState {
    Ready,
    Deferred,
    Loading,
}

type OnSelectFolder = Rc<dyn Fn(&Path, bool)>;

pub(crate) struct ExplorerPanel {
    pub(crate) root: gtk::Box,
    pub(crate) top_bar: gtk::Box,
    pub(crate) folder_popover: gtk::Popover,
    pub(crate) diffs_popover: gtk::Popover,
    pub(crate) item_popover: gtk::Popover,
    pub(crate) search_popover: gtk::Popover,
    pub(crate) trash_popover: gtk::Popover,
    pub(crate) folder_button: gtk::Button,
    pub(crate) up_button: gtk::Button,
    pub(crate) diffs_button: gtk::Button,
    diffs_symbol: gtk::Label,
    diffs_count_label: gtk::Label,
    folder_label: gtk::Label,
    pub(crate) hidden_toggle_button: gtk::Button,
    #[cfg(test)]
    pub(crate) trash_button: gtk::Button,
    scroller: gtk::ScrolledWindow,
    list_view: gtk::ListView,
    root_folder: RefCell<Option<PathBuf>>,
    listing_state: Cell<ListingState>,
    listing_generation: Cell<u64>,
    shown: Cell<bool>,
    show_hidden: Cell<bool>,
    selection: Rc<RefCell<Option<gtk::MultiSelection>>>,
    check_mode: Rc<Cell<bool>>,
    selection_anchor: Rc<Cell<Option<u32>>>,
    tree_model: RefCell<Option<gtk::TreeListModel>>,
    last_listing: RefCell<Vec<(PathBuf, Vec<ExplorerEntry>)>>,
    active_file_path: Rc<RefCell<Option<PathBuf>>>,
    diffed_files: RefCell<Vec<PathBuf>>,
    diff_refresh: DiffRefresh,
    auto_refresh_timer: RefCell<Option<glib::SourceId>>,
    clipboard: Rc<RefCell<Option<ExplorerClipboard>>>,
    clipboard_flash_gen: Rc<Cell<u64>>,
    trash_store: TrashStore,
    recent_folders: RefCell<RecentDocuments>,
    recent_folders_enabled: Cell<bool>,
    search_sort: Cell<(FileSearchSortColumn, SortDirection)>,
    search_recursive: Cell<bool>,
    trash_sort: Cell<(TrashSortColumn, SortDirection)>,
    item_popover_action_chosen: Rc<Cell<bool>>,
    item_popover_focus_pos: Rc<Cell<Option<u32>>>,
    folder_popover_row_focused: Cell<bool>,
    on_open_file: Rc<dyn Fn(&Path)>,
    on_select_folder: OnSelectFolder,
    baseline_inputs: Box<dyn Fn(&Path) -> BaselineInputs>,
    on_action: Rc<dyn Fn(ExplorerAction)>,
    #[cfg(test)]
    last_delete_button: RefCell<Option<gtk::Button>>,
}

struct DiffRefresh {
    panel: Weak<ExplorerPanel>,
    generation: Cell<u64>,
    running: Cell<bool>,
    open_on_completion: Cell<bool>,
}

impl ExplorerPanel {
    pub(crate) fn new(
        trash_store: TrashStore,
        recent_folders: RecentDocuments,
        on_open_file: impl Fn(&Path) + 'static,
        on_select_folder: impl Fn(&Path, bool) + 'static,
        baseline_inputs: impl Fn(&Path) -> BaselineInputs + 'static,
        on_action: impl Fn(ExplorerAction) + 'static,
        on_folder_context_menu: impl Fn(&gtk::Popover) + 'static,
    ) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("explorer-panel");
        root.set_size_request(180, -1);
        root.set_visible(false);

        let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        top_bar.add_css_class("explorer-top-bar");

        let folder_label = gtk::Label::new(None);
        folder_label.set_xalign(0.0);
        folder_label.set_hexpand(true);
        folder_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let folder_button = gtk::Button::new();
        folder_button.set_child(Some(&folder_label));
        folder_button.add_css_class("flat");
        folder_button.set_focus_on_click(false);
        folder_button.set_valign(gtk::Align::Center);
        folder_button.set_hexpand(true);
        folder_button.set_halign(gtk::Align::Fill);
        top_bar.append(&folder_button);

        let up_button = gtk::Button::from_icon_name("go-up-symbolic");
        up_button.add_css_class("flat");
        up_button.set_focus_on_click(false);
        up_button.set_valign(gtk::Align::Center);
        up_button.set_action_name(Some("win.parent-folder"));
        top_bar.append(&up_button);

        let folder_popover = gtk::Popover::new();
        folder_popover.add_css_class("explorer-folder-popover");
        folder_popover.add_css_class("based-trim-popover");
        folder_popover.set_parent(&folder_button);
        folder_button.set_has_tooltip(true);
        {
            let label = folder_label.clone();
            let popover = folder_popover.clone();
            folder_button.connect_query_tooltip(move |_, _, _, _, tooltip| {
                if !popover.is_visible() && label.layout().is_ellipsized() {
                    tooltip.set_text(Some(label.text().as_str()));
                    true
                } else {
                    false
                }
            });
        }
        {
            let popover = folder_popover.clone();
            let key_controller = gtk::EventControllerKey::new();
            key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            key_controller.connect_key_pressed(move |_, key, _, state| {
                let mods = state
                    & (gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK);
                if mods == (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK)
                    && matches!(key, gdk::Key::o | gdk::Key::O)
                {
                    popover.popdown();
                    let _ = popover.activate_action("win.open-folder", None);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            folder_popover.add_controller(key_controller);
        }
        {
            let popover = folder_popover.clone();
            folder_button.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }

        let selection: Rc<RefCell<Option<gtk::MultiSelection>>> = Rc::new(RefCell::new(None));
        let check_mode = Rc::new(Cell::new(false));
        let selection_anchor = Rc::new(Cell::new(None));
        let clipboard: Rc<RefCell<Option<ExplorerClipboard>>> = Rc::new(RefCell::new(None));
        let active_file_path: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
        let on_action: Rc<dyn Fn(ExplorerAction)> = Rc::new(on_action);

        let factory = build_row_factory(
            selection.clone(),
            check_mode.clone(),
            selection_anchor.clone(),
            clipboard.clone(),
            active_file_path.clone(),
            trash_store.clone(),
        );
        let list_view = gtk::ListView::new(None::<gtk::SelectionModel>, Some(factory));
        list_view.set_single_click_activate(false);
        list_view.add_css_class("navigation-sidebar");
        list_view.add_css_class("explorer-tree");

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("based-plain-scroll");
        scroller.add_css_class("explorer-tree-scroller");
        scroller.set_child(Some(&list_view));
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let item_popover = gtk::Popover::new();
        item_popover.set_has_arrow(false);
        item_popover.set_position(gtk::PositionType::Right);
        item_popover.add_css_class("explorer-item-popover");
        item_popover.add_css_class("based-trim-popover");
        item_popover.set_parent(&root);
        let item_popover_action_chosen = Rc::new(Cell::new(false));
        let item_popover_focus_pos = Rc::new(Cell::new(None));
        {
            let root_weak = root.downgrade();
            let list_view_weak = list_view.downgrade();
            let action_chosen = item_popover_action_chosen.clone();
            let focus_pos = item_popover_focus_pos.clone();
            item_popover.connect_closed(move |popover| {
                if action_chosen.replace(false) {
                    focus_pos.set(None);
                    return;
                }
                let popover_weak = popover.downgrade();
                let root_weak = root_weak.clone();
                let list_view_weak = list_view_weak.clone();
                let focus_pos = focus_pos.clone();
                glib::idle_add_local_once(move || {
                    let (Some(root), Some(list_view)) =
                        (root_weak.upgrade(), list_view_weak.upgrade())
                    else {
                        return;
                    };
                    if !root.is_visible()
                        || popover_weak
                            .upgrade()
                            .is_some_and(|popover| popover.is_visible())
                    {
                        return;
                    }
                    let focus = list_view
                        .root()
                        .and_then(|r| r.downcast::<gtk::Window>().ok())
                        .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w));
                    // Treat an ancestor of the sidebar (e.g. GtkPaned, where
                    // GTK falls back when the popover unmaps) as not being an
                    // intentional focus move to another widget.
                    let focus_elsewhere = focus.as_ref().is_some_and(|w| {
                        !w.is_ancestor(&root)
                            && w != root.upcast_ref::<gtk::Widget>()
                            && !root.is_ancestor(w)
                    });
                    let target_pos = focus_pos.take();
                    if !focus_elsewhere {
                        if let Some(pos) = target_pos {
                            focus_list_row(&list_view, pos);
                        } else {
                            list_view.grab_focus();
                        }
                    }
                });
            });
        }
        crate::ui::install_popover_menu_navigation(&item_popover, Some("based-sidebar-menu-keys"));
        {
            let popover = item_popover.clone();
            root.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }

        let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        status_bar.add_css_class("status-bar");

        let diffs_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let diffs_symbol = gtk::Label::new(Some("△"));
        diffs_symbol.add_css_class("caption");
        diffs_symbol.add_css_class("diffs-delta");
        diffs_box.append(&diffs_symbol);

        let diffs_count_label = gtk::Label::new(None);
        diffs_count_label.set_xalign(0.0);
        diffs_count_label.add_css_class("caption");
        diffs_count_label.set_visible(false);
        diffs_box.append(&diffs_count_label);

        let diffs_button = gtk::Button::new();
        diffs_button.set_child(Some(&diffs_box));
        diffs_button.add_css_class("flat");
        diffs_button.add_css_class("status-bar-button");
        diffs_button.add_css_class("diffs-clean-button");
        diffs_button.set_focus_on_click(false);
        diffs_button.set_valign(gtk::Align::Center);
        diffs_button.set_tooltip_text(Some("No baselines"));
        status_bar.append(&diffs_button);

        let diffs_popover = gtk::Popover::new();
        diffs_popover.add_css_class("explorer-diffs-popover");
        diffs_popover.add_css_class("based-trim-popover");
        diffs_popover.set_position(gtk::PositionType::Top);
        diffs_popover.set_parent(&diffs_button);
        crate::ui::suppress_tooltip_while_popover_open(&diffs_button, &diffs_popover);
        crate::ui::install_popover_menu_navigation(&diffs_popover, Some("based-diffs-menu-keys"));
        {
            let popover = diffs_popover.clone();
            diffs_button.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }

        let status_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        status_spacer.set_hexpand(true);
        status_bar.append(&status_spacer);

        let search_button = gtk::Button::from_icon_name("system-search-symbolic");
        search_button.add_css_class("flat");
        search_button.add_css_class("status-bar-button");
        search_button.set_focus_on_click(false);
        search_button.set_valign(gtk::Align::Center);
        search_button.set_cursor_from_name(Some("pointer"));
        search_button.set_tooltip_text(Some("Search"));
        status_bar.append(&search_button);

        let search_popover = gtk::Popover::new();
        search_popover.add_css_class("explorer-search-popover");
        search_popover.add_css_class("based-trim-popover");
        search_popover.set_position(gtk::PositionType::Top);
        search_popover.set_parent(&search_button);
        crate::ui::suppress_tooltip_while_popover_open(&search_button, &search_popover);
        {
            let popover = search_popover.clone();
            search_button.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }

        let hidden_toggle_button = gtk::Button::from_icon_name(HIDDEN_CONCEALED_ICON);
        hidden_toggle_button.add_css_class("flat");
        hidden_toggle_button.add_css_class("status-bar-button");
        hidden_toggle_button.set_focus_on_click(false);
        hidden_toggle_button.set_valign(gtk::Align::Center);
        hidden_toggle_button.set_cursor_from_name(Some("pointer"));
        hidden_toggle_button.set_tooltip_text(Some("Show Hidden Files"));
        hidden_toggle_button.set_action_name(Some("win.explorer-show-hidden"));
        status_bar.append(&hidden_toggle_button);

        let trash_button = gtk::Button::from_icon_name("user-trash-symbolic");
        trash_button.add_css_class("flat");
        trash_button.add_css_class("status-bar-button");
        trash_button.set_focus_on_click(false);
        trash_button.set_valign(gtk::Align::Center);
        trash_button.set_cursor_from_name(Some("pointer"));
        trash_button.set_tooltip_text(Some("Trash"));
        status_bar.append(&trash_button);

        let trash_popover = gtk::Popover::new();
        trash_popover.add_css_class("explorer-trash-popover");
        trash_popover.add_css_class("based-trim-popover");
        trash_popover.set_position(gtk::PositionType::Top);
        trash_popover.set_parent(&trash_button);
        crate::ui::suppress_tooltip_while_popover_open(&trash_button, &trash_popover);
        {
            let popover = trash_popover.clone();
            trash_button.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }

        root.append(&top_bar);
        root.append(&scroller);
        root.append(&status_bar);

        let this = Rc::new_cyclic(|weak| Self {
            root: root.clone(),
            top_bar,
            folder_popover,
            diffs_popover,
            item_popover,
            search_popover,
            trash_popover,
            folder_button: folder_button.clone(),
            up_button,
            diffs_button: diffs_button.clone(),
            diffs_symbol,
            diffs_count_label,
            folder_label,
            hidden_toggle_button,
            #[cfg(test)]
            trash_button: trash_button.clone(),
            scroller: scroller.clone(),
            list_view: list_view.clone(),
            root_folder: RefCell::new(None),
            listing_state: Cell::new(ListingState::Ready),
            listing_generation: Cell::new(0),
            shown: Cell::new(false),
            show_hidden: Cell::new(false),
            selection,
            check_mode,
            selection_anchor,
            tree_model: RefCell::new(None),
            last_listing: RefCell::new(Vec::new()),
            active_file_path,
            diffed_files: RefCell::new(Vec::new()),
            diff_refresh: DiffRefresh {
                panel: weak.clone(),
                generation: Cell::new(0),
                running: Cell::new(false),
                open_on_completion: Cell::new(false),
            },
            auto_refresh_timer: RefCell::new(None),
            clipboard,
            clipboard_flash_gen: Rc::new(Cell::new(0)),
            trash_store,
            recent_folders: RefCell::new(recent_folders),
            recent_folders_enabled: Cell::new(true),
            search_sort: Cell::new((FileSearchSortColumn::Modified, SortDirection::Descending)),
            search_recursive: Cell::new(false),
            trash_sort: Cell::new((TrashSortColumn::Deleted, SortDirection::Descending)),
            item_popover_action_chosen,
            item_popover_focus_pos,
            folder_popover_row_focused: Cell::new(false),
            on_open_file: Rc::new(on_open_file),
            on_select_folder: Rc::new(on_select_folder),
            baseline_inputs: Box::new(baseline_inputs),
            on_action,
            #[cfg(test)]
            last_delete_button: RefCell::new(None),
        });

        {
            let weak = Rc::downgrade(&this);
            root.connect_destroy(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.stop_auto_refresh();
                }
            });
        }

        {
            let weak = Rc::downgrade(&this);
            folder_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_folder_popover();
                }
            });
            let right_click = gtk::GestureClick::new();
            right_click.set_button(gdk::BUTTON_SECONDARY);
            let weak = Rc::downgrade(&this);
            let button_weak = folder_button.downgrade();
            right_click.connect_pressed(move |gesture, _, x, y| {
                let (Some(this), Some(button)) = (weak.upgrade(), button_weak.upgrade()) else {
                    return;
                };
                let Some(root) = this.root_folder() else {
                    return;
                };
                gesture.set_state(gtk::EventSequenceState::Claimed);
                let terminal = gio::SimpleAction::new("open-terminal", None);
                let terminal_path = root.clone();
                let on_terminal = this.on_action.clone();
                terminal.connect_activate(move |_, _| {
                    on_terminal(ExplorerAction::OpenTerminal(terminal_path.clone()));
                });
                let on_action = this.on_action.clone();
                let copy_path = root.clone();
                let popover = crate::ui::build_copy_path_popover(
                    &button,
                    x,
                    y,
                    &root,
                    true,
                    move |kind| match kind {
                        crate::ui::CopyPathKind::FullPath => {
                            on_action(ExplorerAction::CopyFullPath(copy_path.clone()));
                        }
                        crate::ui::CopyPathKind::FileName | crate::ui::CopyPathKind::FolderName => {
                            on_action(ExplorerAction::CopyName(copy_path.clone()));
                        }
                    },
                    vec![("Open in Terminal", terminal)],
                );
                on_folder_context_menu(popover.upcast_ref());
                crate::ui::popup_menu_popover(&popover, None);
            });
            folder_button.add_controller(right_click);
        }

        {
            let weak = Rc::downgrade(&this);
            diffs_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.diff_refresh.open_on_completion.set(true);
                    this.refresh_diffs();
                }
            });
        }

        {
            let weak = Rc::downgrade(&this);
            search_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_search_popover();
                }
            });
        }

        {
            let weak = Rc::downgrade(&this);
            trash_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_trash_popover();
                }
            });
        }

        {
            let weak = Rc::downgrade(&this);
            list_view.connect_activate(move |_, pos| {
                if let Some(this) = weak.upgrade() {
                    this.activate_row(pos);
                }
            });
        }

        {
            let gesture = gtk::GestureClick::new();
            gesture.set_button(3);
            gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(&this);
            gesture.connect_pressed(move |gesture, _, x, y| {
                if let Some(this) = weak.upgrade()
                    && this.open_context_popover_at(x, y)
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            });
            scroller.add_controller(gesture);
        }

        {
            let keys = gtk::EventControllerKey::new();
            keys.set_name(Some("based-explorer-tree-keys"));
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(&this);
            keys.connect_key_pressed(move |_, key, _, state| {
                let mods = state
                    & (gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK);
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let tab = key == gdk::Key::Tab || key == gdk::Key::ISO_Left_Tab;
                let shift_tab = mods == gdk::ModifierType::SHIFT_MASK
                    && (key == gdk::Key::Tab || key == gdk::Key::ISO_Left_Tab);
                if tab && (mods.is_empty() || shift_tab) {
                    let forward = mods.is_empty() && key == gdk::Key::Tab;
                    this.leave_tree_focus(forward);
                    return glib::Propagation::Stop;
                }
                if mods.is_empty() {
                    if matches!(
                        key,
                        gdk::Key::Up
                            | gdk::Key::Down
                            | gdk::Key::KP_Up
                            | gdk::Key::KP_Down
                            | gdk::Key::Page_Up
                            | gdk::Key::Page_Down
                            | gdk::Key::KP_Page_Up
                            | gdk::Key::KP_Page_Down
                            | gdk::Key::Home
                            | gdk::Key::End
                            | gdk::Key::KP_Home
                            | gdk::Key::KP_End
                    ) && this.check_mode.replace(false)
                        && let Some(sel) = this.selection.borrow().as_ref()
                    {
                        sync_selection_icons_for(&this.list_view, sel, false);
                    }
                    let handled = match key {
                        gdk::Key::Return | gdk::Key::KP_Enter => this.activate_selected(),
                        gdk::Key::space => {
                            this.activate_selected_with_space();
                            true
                        }
                        gdk::Key::Right | gdk::Key::KP_Right => this.navigate_right(),
                        gdk::Key::Left | gdk::Key::KP_Left | gdk::Key::BackSpace => {
                            this.navigate_left()
                        }
                        gdk::Key::Menu => this.open_context_popover_for_selected(),
                        gdk::Key::Delete => this.open_armed_delete_for_selected(),
                        gdk::Key::F2 => this.rename_selected(),
                        gdk::Key::Escape => this.handle_tree_escape(),
                        _ => false,
                    };
                    if handled {
                        return glib::Propagation::Stop;
                    }
                } else if mods == gdk::ModifierType::SHIFT_MASK {
                    if key == gdk::Key::F10 && this.open_context_popover_for_selected() {
                        return glib::Propagation::Stop;
                    }
                } else if mods == gdk::ModifierType::CONTROL_MASK {
                    let handled = match key {
                        gdk::Key::x | gdk::Key::X => this.cut_selected(),
                        gdk::Key::c | gdk::Key::C => this.copy_selected(),
                        gdk::Key::v | gdk::Key::V => this.paste_into_selected(),
                        _ => false,
                    };
                    if handled {
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            list_view.add_controller(keys);
        }

        {
            let panel_keys = gtk::EventControllerKey::new();
            panel_keys.set_name(Some("based-explorer-panel-keys"));
            panel_keys.set_propagation_phase(gtk::PropagationPhase::Bubble);
            let weak = Rc::downgrade(&this);
            panel_keys.connect_key_pressed(move |_, key, _, state| {
                let mods = state
                    & (gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK);
                let shift_tab = mods == gdk::ModifierType::SHIFT_MASK
                    && (key == gdk::Key::Tab || key == gdk::Key::ISO_Left_Tab);
                if shift_tab
                    && let Some(this) = weak.upgrade()
                    && this
                        .root
                        .root()
                        .and_then(|root| root.downcast::<gtk::Window>().ok())
                        .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window))
                        .is_some_and(|focus| {
                            this.diffs_button.upcast_ref::<gtk::Widget>() == &focus
                        })
                {
                    this.focus_tree();
                    return glib::Propagation::Stop;
                }
                if mods.is_empty()
                    && key == gdk::Key::Escape
                    && let Some(this) = weak.upgrade()
                    && this.handle_panel_escape()
                {
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            root.add_controller(panel_keys);
        }

        this
    }

    pub(crate) fn root_folder(&self) -> Option<PathBuf> {
        self.root_folder.borrow().clone()
    }

    pub(crate) fn has_folder(&self) -> bool {
        self.root_folder.borrow().is_some()
    }

    #[cfg(test)]
    pub(crate) fn is_listing_pending(&self) -> bool {
        self.listing_state.get() != ListingState::Ready
    }

    #[cfg(test)]
    pub(crate) fn is_listing_loading(&self) -> bool {
        self.listing_state.get() == ListingState::Loading
    }

    #[cfg(test)]
    pub(crate) fn row_count(&self) -> u32 {
        self.tree_model
            .borrow()
            .as_ref()
            .map_or(0, |model| model.n_items())
    }

    pub(crate) fn set_shown(&self, shown: bool) {
        self.shown.set(shown);
        self.root.set_visible(shown);
    }

    pub(crate) fn is_shown(&self) -> bool {
        self.shown.get()
    }

    /// Return the parent of the sidebar root, or `None` at the filesystem
    /// root or when the trash root's parent would leave the trash.
    pub(crate) fn parent_folder(&self) -> Option<PathBuf> {
        let root = self.root_folder()?;
        let parent = root.parent()?;
        if self.trash_store.is_inside_trash(&root) && !self.trash_store.is_inside_trash(parent) {
            return None;
        }
        Some(parent.to_path_buf())
    }

    /// True when `widget` is the sidebar file tree (`list_view`) or a row
    /// inside it (excluding top-bar and status-bar buttons).
    pub(crate) fn is_tree_widget(&self, widget: &gtk::Widget) -> bool {
        widget == self.list_view.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&self.list_view)
    }

    /// True when `widget` is anywhere inside the Folder Sidebar panel (the file
    /// tree, top-bar buttons, or status-bar buttons).
    pub(crate) fn is_sidebar_widget(&self, widget: &gtk::Widget) -> bool {
        widget == self.root.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&self.root)
    }

    /// Derive Compare dialog pre-population from the focused Folder Sidebar
    /// widget when keyboard focus is inside the sidebar tree or root folder
    /// button. Returns `(kind, left, optional_right)` for non-Trash entries.
    pub(crate) fn compare_context(
        &self,
        focus: Option<&gtk::Widget>,
    ) -> Option<(
        crate::core::recent_comparisons::CompareKind,
        PathBuf,
        Option<PathBuf>,
    )> {
        use crate::core::recent_comparisons::CompareKind;
        let widget = focus?;
        if self.is_tree_widget(widget) {
            let entries: Vec<ExplorerEntry> = self
                .selected_entries()
                .into_iter()
                .map(|(_, entry)| entry)
                .filter(|entry| !self.trash_store.is_inside_trash(&entry.path))
                .collect();
            match entries.as_slice() {
                [only] => {
                    let kind = if only.is_dir {
                        CompareKind::Folder
                    } else {
                        CompareKind::File
                    };
                    Some((kind, only.path.clone(), None))
                }
                [first, second] if first.is_dir == second.is_dir => {
                    let kind = if first.is_dir {
                        CompareKind::Folder
                    } else {
                        CompareKind::File
                    };
                    Some((kind, first.path.clone(), Some(second.path.clone())))
                }
                _ => None,
            }
        } else if widget == self.folder_button.upcast_ref::<gtk::Widget>()
            || widget.is_ancestor(&self.folder_button)
        {
            let root = self.root_folder.borrow().clone()?;
            if self.trash_store.is_inside_trash(&root) {
                None
            } else {
                Some((CompareKind::Folder, root, None))
            }
        } else {
            None
        }
    }

    fn focus_is_on_selected_row(&self) -> bool {
        self.has_selection()
            && self
                .list_view
                .root()
                .and_then(|root| root.downcast::<gtk::Window>().ok())
                .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window))
                .is_some_and(|focus| self.is_tree_widget(&focus))
    }

    pub(crate) fn contains_path(&self, path: &Path) -> bool {
        self.root_folder
            .borrow()
            .as_deref()
            .is_some_and(|root| path.starts_with(root))
    }

    pub(crate) fn set_show_hidden(&self, show: bool) {
        self.hidden_toggle_button.set_icon_name(if show {
            HIDDEN_SHOWN_ICON
        } else {
            HIDDEN_CONCEALED_ICON
        });
        self.hidden_toggle_button.set_tooltip_text(Some(if show {
            "Hide Hidden Files"
        } else {
            "Show Hidden Files"
        }));
        if self.show_hidden.replace(show) != show
            && (self.shown.get() || self.listing_state.get() == ListingState::Ready)
        {
            self.refresh();
        }
    }

    pub(crate) fn set_folder(&self, dir: &Path, record_recent: bool) -> Result<(), String> {
        self.load_folder(dir, record_recent)
    }

    pub(crate) fn restore_folder(&self, dir: &Path, list_immediately: bool) -> Result<(), String> {
        let canonical =
            std::fs::canonicalize(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        let meta = std::fs::metadata(&canonical)
            .map_err(|err| format!("{}: {err}", canonical.display()))?;
        if !meta.is_dir() {
            return Err(format!("{}: not a directory", canonical.display()));
        }
        self.apply_root_header(&canonical);
        *self.tree_model.borrow_mut() = None;
        *self.selection.borrow_mut() = None;
        self.list_view.set_model(None::<&gtk::SelectionModel>);
        self.last_listing.borrow_mut().clear();
        let generation = self.bump_listing_generation();
        if list_immediately {
            self.listing_state.set(ListingState::Loading);
            self.spawn_initial_listing(canonical, generation);
        } else {
            self.listing_state.set(ListingState::Deferred);
        }
        Ok(())
    }

    fn bump_listing_generation(&self) -> u64 {
        let next = self.listing_generation.get().wrapping_add(1);
        self.listing_generation.set(next);
        next
    }

    fn spawn_initial_listing(&self, root: PathBuf, generation: u64) {
        let show_hidden = self.show_hidden.get();
        let worker_root = root.clone();
        let weak = self.diff_refresh.panel.clone();
        glib::MainContext::default().spawn_local(async move {
            let result =
                gio::spawn_blocking(move || explorer::list_directory(&worker_root, show_hidden))
                    .await;
            let Some(panel) = weak.upgrade() else {
                return;
            };
            if panel.listing_generation.get() != generation
                || panel.root_folder.borrow().as_deref() != Some(root.as_path())
            {
                return;
            }
            match result {
                Ok(Ok(listing)) => {
                    panel.listing_state.set(ListingState::Ready);
                    panel.install_tree_model(listing.entries.clone());
                    *panel.last_listing.borrow_mut() = vec![(root, listing.entries)];
                    panel.sync_active_file_styles();
                }
                Ok(Err(err)) => {
                    if panel.shown.get() {
                        panel.listing_state.set(ListingState::Ready);
                        (panel.on_action)(ExplorerAction::ListingError(err));
                    } else {
                        panel.listing_state.set(ListingState::Deferred);
                    }
                }
                Err(_) => {
                    panel.listing_state.set(ListingState::Deferred);
                }
            }
        });
    }

    /// Perform the deferred initial directory listing if one is pending.
    pub(crate) fn ensure_listed(&self) -> Result<(), String> {
        match self.listing_state.get() {
            ListingState::Ready | ListingState::Loading => return Ok(()),
            ListingState::Deferred => {}
        }
        let Some(root) = self.root_folder.borrow().clone() else {
            self.listing_state.set(ListingState::Ready);
            return Ok(());
        };
        self.bump_listing_generation();
        let listing = explorer::list_directory(&root, self.show_hidden.get())?;
        self.listing_state.set(ListingState::Ready);
        self.install_tree_model(listing.entries.clone());
        *self.last_listing.borrow_mut() = vec![(root, listing.entries)];
        self.sync_active_file_styles();
        Ok(())
    }

    fn apply_root_header(&self, canonical: &Path) {
        let folder_name = explorer::folder_display_name(canonical);
        let button_text = if folder_name.ends_with('/') {
            folder_name
        } else {
            format!("{folder_name}/")
        };
        self.folder_label.set_text(&button_text);
        let previous = self.root_folder.replace(Some(canonical.to_path_buf()));
        if previous.as_deref() != Some(canonical) {
            self.diff_refresh.open_on_completion.set(false);
            self.diffs_popover.popdown();
            self.apply_diff_status(FolderBaselineStatus::default());
        }
    }

    fn load_folder(&self, dir: &Path, record_recent: bool) -> Result<(), String> {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let listing = explorer::list_directory(&canonical, self.show_hidden.get())?;

        self.apply_root_header(&canonical);
        self.bump_listing_generation();
        self.listing_state.set(ListingState::Ready);
        if record_recent
            && self.recent_folders_enabled.get()
            && !self.trash_store.is_inside_trash(&canonical)
        {
            self.recent_folders.borrow().record(&canonical);
        }

        self.install_tree_model(listing.entries.clone());
        *self.last_listing.borrow_mut() = vec![(canonical, listing.entries)];
        Ok(())
    }

    pub(crate) fn refresh_diffs(&self) {
        let generation = self.diff_refresh.generation.get().wrapping_add(1);
        self.diff_refresh.generation.set(generation);
        self.start_diff_refresh();
    }

    fn start_diff_refresh(&self) {
        if self.diff_refresh.running.get() || !self.root.is_visible() {
            return;
        }
        let Some(root) = self.root_folder() else {
            return;
        };
        self.diff_refresh.running.set(true);
        let generation = self.diff_refresh.generation.get();
        let (store, mut open) = (self.baseline_inputs)(&root);
        let worker_root = root.clone();
        let weak = self.diff_refresh.panel.clone();
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || {
                store.diffed_files_under(&worker_root, |path| open.remove(path))
            })
            .await;
            let Some(panel) = weak.upgrade() else {
                return;
            };
            panel.diff_refresh.running.set(false);
            if !panel.root.is_visible() {
                return;
            }
            if generation != panel.diff_refresh.generation.get()
                || panel.root_folder().as_deref() != Some(&root)
            {
                // Incoming changes collapse into one request with fresh tab text.
                panel.start_diff_refresh();
                return;
            }
            let open = panel.diff_refresh.open_on_completion.replace(false);
            if let Ok(status) = result {
                panel.apply_diff_status(status);
                if open {
                    panel.open_diffs_popover();
                }
            }
        });
    }

    fn apply_diff_status(&self, status: FolderBaselineStatus) {
        let count = status.diffed.len();
        if !status.has_baselines {
            self.diffs_symbol.set_text("△");
            self.diffs_symbol.remove_css_class("diffs-clean");
            self.diffs_symbol.remove_css_class("diffs-dirty");
            self.diffs_button.add_css_class("diffs-clean-button");
            self.diffs_button.set_cursor_from_name(None);
            self.diffs_count_label.set_visible(false);
            self.diffs_count_label.set_text("");
            self.diffs_button.set_tooltip_text(Some("No baselines"));
        } else if count == 0 {
            self.diffs_symbol.set_text("▲");
            self.diffs_symbol.add_css_class("diffs-clean");
            self.diffs_symbol.remove_css_class("diffs-dirty");
            self.diffs_button.add_css_class("diffs-clean-button");
            self.diffs_button.set_cursor_from_name(None);
            self.diffs_count_label.set_visible(false);
            self.diffs_count_label.set_text("");
            self.diffs_button.set_tooltip_text(Some("Baselines synced"));
        } else {
            self.diffs_symbol.set_text("▲");
            self.diffs_symbol.remove_css_class("diffs-clean");
            self.diffs_symbol.add_css_class("diffs-dirty");
            self.diffs_button.remove_css_class("diffs-clean-button");
            self.diffs_button.set_cursor_from_name(Some("pointer"));
            self.diffs_count_label.set_text(&format!("× {count}"));
            self.diffs_count_label.set_visible(true);
            self.diffs_button
                .set_tooltip_text(Some("Unsynced baselines"));
        }
        *self.diffed_files.borrow_mut() = status.diffed;
    }

    fn open_diffs_popover(&self) {
        let Some(root) = self.root_folder.borrow().clone() else {
            return;
        };
        let files = self.diffed_files.borrow().clone();
        if files.is_empty() {
            return;
        }

        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.set_margin_top(6);
        list.set_margin_bottom(6);
        list.set_margin_start(6);
        list.set_margin_end(6);
        let diffs_header = crate::ui::popover_header_label("Unsynced baselines");
        diffs_header.set_margin_bottom(4);
        list.append(&diffs_header);
        list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        // Suppress spurious first-map hover (`PRELIGHT`) from compositor
        // crossing events while the pointer is still stationary on the button
        // that opened this popover; restore normal hover on the first real
        // pointer motion inside the list.
        let pointer_moved = Rc::new(Cell::new(false));
        {
            let moved = pointer_moved.clone();
            let initial_pos: Cell<Option<(f64, f64)>> = Cell::new(None);
            let list_weak = list.downgrade();
            let motion = gtk::EventControllerMotion::new();
            motion.set_propagation_phase(gtk::PropagationPhase::Capture);
            motion.connect_motion(move |_, x, y| {
                if moved.get() {
                    return;
                }
                match initial_pos.get() {
                    None => initial_pos.set(Some((x, y))),
                    Some((ix, iy)) if (x - ix).abs() >= 0.5 || (y - iy).abs() >= 0.5 => {
                        moved.set(true);
                        if let Some(list) = list_weak.upgrade()
                            && let Some(picked) = list.pick(x, y, gtk::PickFlags::DEFAULT)
                        {
                            let button = if picked.is::<gtk::Button>() {
                                Some(picked)
                            } else {
                                picked.ancestor(gtk::Button::static_type())
                            };
                            if let Some(btn) = button
                                && btn.has_css_class("explorer-diff-item")
                            {
                                btn.set_state_flags(gtk::StateFlags::PRELIGHT, false);
                            }
                        }
                    }
                    _ => {}
                }
            });
            list.add_controller(motion);
        }

        for path in &files {
            let rel = path
                .strip_prefix(&root)
                .unwrap_or(path)
                .display()
                .to_string();
            let label = gtk::Label::new(Some(&rel));
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);

            let button = gtk::Button::new();
            button.set_child(Some(&label));
            button.add_css_class("flat");
            button.add_css_class("explorer-diff-item");
            button.set_focus_on_click(false);
            button.set_halign(gtk::Align::Fill);
            button.set_tooltip_text(Some(&path.display().to_string()));
            {
                let moved = pointer_moved.clone();
                button.connect_state_flags_changed(move |btn, _| {
                    if !moved.get() && btn.state_flags().contains(gtk::StateFlags::PRELIGHT) {
                        btn.unset_state_flags(gtk::StateFlags::PRELIGHT);
                    }
                });
            }
            let popover = self.diffs_popover.clone();
            let on_open = self.on_open_file.clone();
            let target = path.clone();
            button.connect_clicked(move |_| {
                popover.popdown();
                on_open(&target);
            });
            {
                let on_action = self.on_action.clone();
                let copy_path = path.clone();
                crate::ui::attach_right_click_copy_full_path(&button, path.clone(), move || {
                    on_action(ExplorerAction::CopyFullPathWithToast(copy_path.clone()));
                });
            }
            list.append(&button);
        }

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_child(Some(&list));
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_width(true);
        scroller.set_max_content_width(POPOVER_MAX_WIDTH);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(crate::ui::popover_max_list_height(&self.root, 24));

        self.diffs_popover.set_child(Some(&scroller));
        crate::ui::popup_menu_popover(&self.diffs_popover, None);
    }

    pub(crate) fn open_search_popover(self: &Rc<Self>) {
        let Some(filter_entry) = self.rebuild_search_popover() else {
            return;
        };
        self.search_popover.popup();
        let entry_weak = filter_entry.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(entry) = entry_weak.upgrade() {
                crate::ui::focus_popover_menu_item(&entry);
            }
        });
    }

    fn next_search_sort(
        &self,
        column: FileSearchSortColumn,
    ) -> (FileSearchSortColumn, SortDirection) {
        let (current_col, current_dir) = self.search_sort.get();
        let next_dir = if current_col == column {
            current_dir.toggle()
        } else if matches!(
            column,
            FileSearchSortColumn::Modified | FileSearchSortColumn::Size
        ) {
            SortDirection::Descending
        } else {
            SortDirection::Ascending
        };
        let next = (column, next_dir);
        self.search_sort.set(next);
        next
    }

    fn rebuild_search_popover(self: &Rc<Self>) -> Option<gtk::Entry> {
        let root = self.root_folder.borrow().clone()?;
        let (sort_col, sort_dir) = self.search_sort.get();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_size_request(SEARCH_POPOVER_MIN_WIDTH, -1);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(8);
        content.set_margin_end(8);

        let breadcrumbs_box = adw::WrapBox::new();
        breadcrumbs_box.set_child_spacing(2);
        breadcrumbs_box.set_line_spacing(2);
        content.append(&breadcrumbs_box);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let name_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let location_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let size_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let modified_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let make_sort_header = |hexpand: bool, xalign: f32| -> (gtk::Button, gtk::Label) {
            let label = gtk::Label::new(None);
            label.set_xalign(xalign);
            label.add_css_class("caption");
            let btn = gtk::Button::new();
            btn.set_child(Some(&label));
            btn.add_css_class("flat");
            btn.add_css_class("explorer-trash-header");
            btn.set_focus_on_click(false);
            btn.set_halign(gtk::Align::Fill);
            btn.set_hexpand(hexpand);
            (btn, label)
        };

        let (name_hdr, name_lbl) = make_sort_header(false, 0.0);
        name_group.add_widget(&name_hdr);
        header.append(&name_hdr);

        let (loc_hdr, loc_lbl) = make_sort_header(true, 0.0);
        location_group.add_widget(&loc_hdr);
        header.append(&loc_hdr);

        let (size_hdr, size_lbl) = make_sort_header(false, 1.0);
        size_group.add_widget(&size_hdr);
        header.append(&size_hdr);

        let (mod_hdr, mod_lbl) = make_sort_header(false, 0.0);
        modified_group.add_widget(&mod_hdr);
        header.append(&mod_hdr);

        let header_labels = Rc::new(vec![
            (FileSearchSortColumn::Name, "Name", name_lbl),
            (FileSearchSortColumn::Location, "Location", loc_lbl),
            (FileSearchSortColumn::Size, "Size", size_lbl),
            (FileSearchSortColumn::Modified, "Modified", mod_lbl),
        ]);
        update_sort_header_labels(&header_labels, sort_col, sort_dir);

        content.append(&header);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_child(Some(&list));
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_vexpand(true);
        scroller.set_propagate_natural_width(true);
        scroller.set_max_content_width(SEARCH_POPOVER_MAX_WIDTH - 16);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(crate::ui::popover_max_list_height(&self.root, 160));
        content.append(&scroller);

        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Filter"));
        entry.set_width_chars(20);
        entry.set_hexpand(true);
        entry.set_halign(gtk::Align::Fill);
        entry.set_valign(gtk::Align::Center);

        let sync_button = gtk::Button::with_label("Sync Sidebar");
        sync_button.add_css_class("flat");
        sync_button.add_css_class("explorer-other-folder-button");
        sync_button.add_css_class("explorer-sync-button");
        sync_button.set_focus_on_click(false);
        sync_button.set_valign(gtk::Align::Center);
        sync_button.set_sensitive(false);

        let recursive_check = gtk::CheckButton::with_label("Recursive");
        recursive_check.add_css_class("based-labeled-check");
        recursive_check.set_active(self.search_recursive.get());
        recursive_check.set_focus_on_click(false);
        recursive_check.set_valign(gtk::Align::Center);
        recursive_check.set_tooltip_text(Some("Include subfolders"));

        let count_label = gtk::Label::new(None);
        count_label.set_xalign(1.0);
        count_label.set_valign(gtk::Align::Center);
        count_label.add_css_class("dim-label");
        count_label.add_css_class("caption");
        count_label.add_css_class("explorer-trash-date");

        footer.append(&entry);
        footer.append(&sync_button);
        footer.append(&recursive_check);
        footer.append(&count_label);
        content.append(&footer);

        let state = Rc::new(SearchPopoverState {
            content: content.clone(),
            breadcrumbs_box,
            sync_button: sync_button.clone(),
            scroller,
            list,
            filter_entry: entry.clone(),
            count_label,
            size_groups: SearchSizeGroups {
                name: name_group,
                location: location_group,
                size: size_group,
                modified: modified_group,
            },
            browse_dir: RefCell::new(root),
            indexed_rows: RefCell::new(Vec::new()),
            truncated: Cell::new(false),
            filter_query: RefCell::new(String::new()),
            first_match: RefCell::new(None),
            min_width_floor: Cell::new(SEARCH_POPOVER_MIN_WIDTH),
            min_height_floor: Cell::new(0),
        });

        reload_search_popover(self, &state);

        {
            let weak = Rc::downgrade(self);
            let state = state.clone();
            sync_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    let dir = state.browse_dir.borrow().clone();
                    (this.on_select_folder)(&dir, false);
                    update_search_sync_button(&this, &state);
                }
            });
        }

        for (btn, column) in [
            (name_hdr, FileSearchSortColumn::Name),
            (loc_hdr, FileSearchSortColumn::Location),
            (size_hdr, FileSearchSortColumn::Size),
            (mod_hdr, FileSearchSortColumn::Modified),
        ] {
            let weak = Rc::downgrade(self);
            let header_labels = header_labels.clone();
            let state = state.clone();
            btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    ratchet_search_popover(&state);
                    let (next_col, next_dir) = this.next_search_sort(column);
                    update_sort_header_labels(&header_labels, next_col, next_dir);
                    populate_search_rows(&this, &state);
                }
            });
        }

        {
            let weak = Rc::downgrade(self);
            let state = state.clone();
            recursive_check.connect_toggled(move |check| {
                if let Some(this) = weak.upgrade() {
                    this.search_recursive.set(check.is_active());
                    ratchet_search_popover(&state);
                    reload_search_popover(&this, &state);
                    state.scroller.vadjustment().set_value(0.0);
                }
            });
        }

        {
            let weak = Rc::downgrade(self);
            let state = state.clone();
            entry.connect_changed(move |entry| {
                ratchet_search_popover(&state);
                let query = entry.text().trim().to_string();
                *state.filter_query.borrow_mut() = query;
                if let Some(this) = weak.upgrade() {
                    populate_search_rows(&this, &state);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let state = state.clone();
            entry.connect_activate(move |_| {
                if let Some(this) = weak.upgrade()
                    && let Some((path, is_dir)) = state.first_match.borrow().clone()
                {
                    if is_dir {
                        navigate_search_popover(&this, &state, &path);
                    } else {
                        this.search_popover.popdown();
                        (this.on_open_file)(&path);
                    }
                }
            });
        }
        {
            let entry_weak = entry.downgrade();
            let pop_weak = self.search_popover.downgrade();
            let keys = gtk::EventControllerKey::new();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    if let Some(entry) = entry_weak.upgrade()
                        && !entry.text().is_empty()
                    {
                        entry.set_text("");
                        return glib::Propagation::Stop;
                    }
                    if let Some(pop) = pop_weak.upgrade() {
                        pop.popdown();
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            entry.add_controller(keys);
        }

        crate::ui::clear_initial_popover_prelight(&content);
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(SEARCH_POPOVER_MAX_WIDTH);
        clamp.set_tightening_threshold(SEARCH_POPOVER_MAX_WIDTH);
        clamp.set_child(Some(&content));
        self.search_popover.set_child(Some(&clamp));
        Some(entry)
    }

    pub(crate) fn open_trash_popover(self: &Rc<Self>) {
        let filter_entry = self.rebuild_trash_popover();
        self.trash_popover.popup();
        if let Some(entry) = filter_entry {
            let entry_weak = entry.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(entry) = entry_weak.upgrade() {
                    crate::ui::focus_popover_menu_item(&entry);
                }
            });
        }
    }

    pub(crate) fn refresh_trash_popover_if_open(self: &Rc<Self>) {
        if self.trash_popover.is_visible() {
            let _ = self.rebuild_trash_popover();
        }
    }

    fn next_trash_sort(&self, column: TrashSortColumn) -> (TrashSortColumn, SortDirection) {
        let (current_col, current_dir) = self.trash_sort.get();
        let next_dir = if current_col == column {
            current_dir.toggle()
        } else if column == TrashSortColumn::Deleted {
            SortDirection::Descending
        } else {
            SortDirection::Ascending
        };
        let next = (column, next_dir);
        self.trash_sort.set(next);
        next
    }

    fn rebuild_trash_popover(self: &Rc<Self>) -> Option<gtk::Entry> {
        let entries = self.trash_store.list();
        let (sort_col, sort_dir) = self.trash_sort.get();

        let is_empty = entries.is_empty();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_size_request(
            if is_empty {
                POPOVER_MIN_WIDTH
            } else {
                TRASH_POPOVER_MIN_WIDTH
            },
            -1,
        );
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(8);
        content.set_margin_end(8);

        let armed_btn: ArmedTrashButton = Rc::new(RefCell::new(None));
        let filter_query: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        let min_width_floor = Rc::new(Cell::new(TRASH_POPOVER_MIN_WIDTH));
        let min_height_floor = Rc::new(Cell::new(0));
        let mut trash_list_and_groups: Option<(gtk::Box, Rc<TrashSizeGroups>)> = None;

        if is_empty {
            let empty = gtk::Label::new(Some("Trash is empty"));
            empty.add_css_class("dim-label");
            empty.set_xalign(0.0);
            empty.set_margin_start(6);
            empty.set_margin_end(6);
            empty.set_margin_top(4);
            empty.set_margin_bottom(4);
            content.append(&empty);
        } else {
            let item_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
            let location_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
            let deleted_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
            let actions_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);

            let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let make_sort_header = |hexpand: bool| -> (gtk::Button, gtk::Label) {
                let label = gtk::Label::new(None);
                label.set_xalign(0.0);
                label.add_css_class("caption");
                let btn = gtk::Button::new();
                btn.set_child(Some(&label));
                btn.add_css_class("flat");
                btn.add_css_class("explorer-trash-header");
                btn.set_focus_on_click(false);
                btn.set_halign(gtk::Align::Fill);
                btn.set_hexpand(hexpand);
                (btn, label)
            };

            let (item_hdr, item_lbl) = make_sort_header(false);
            item_group.add_widget(&item_hdr);
            header.append(&item_hdr);

            let (loc_hdr, loc_lbl) = make_sort_header(true);
            location_group.add_widget(&loc_hdr);
            header.append(&loc_hdr);

            let (del_hdr, del_lbl) = make_sort_header(false);
            deleted_group.add_widget(&del_hdr);
            header.append(&del_hdr);

            let actions_hdr = gtk::Label::new(Some("Actions"));
            actions_hdr.set_xalign(1.0);
            actions_hdr.add_css_class("caption");
            actions_hdr.add_css_class("dim-label");
            actions_hdr.add_css_class("explorer-trash-header");
            actions_group.add_widget(&actions_hdr);
            header.append(&actions_hdr);

            let header_labels = Rc::new(vec![
                (TrashSortColumn::Item, "Name", item_lbl),
                (TrashSortColumn::Location, "Location", loc_lbl),
                (TrashSortColumn::Deleted, "Deleted", del_lbl),
            ]);
            update_sort_header_labels(&header_labels, sort_col, sort_dir);

            content.append(&header);
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

            let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let size_groups = Rc::new(TrashSizeGroups {
                item: item_group,
                location: location_group,
                deleted: deleted_group,
                actions: actions_group,
            });
            populate_trash_rows(self, &list, &size_groups, &armed_btn, "");
            trash_list_and_groups = Some((list.clone(), size_groups.clone()));

            for (btn, column) in [
                (item_hdr, TrashSortColumn::Item),
                (loc_hdr, TrashSortColumn::Location),
                (del_hdr, TrashSortColumn::Deleted),
            ] {
                let weak = Rc::downgrade(self);
                let header_labels = header_labels.clone();
                let list = list.clone();
                let size_groups = size_groups.clone();
                let armed_btn = armed_btn.clone();
                let filter_query = filter_query.clone();
                let content = content.clone();
                let min_width_floor = min_width_floor.clone();
                let min_height_floor = min_height_floor.clone();
                btn.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        crate::ui::ratchet_min_width(&content, &min_width_floor);
                        crate::ui::ratchet_min_height(&content, &min_height_floor);
                        let (next_col, next_dir) = this.next_trash_sort(column);
                        update_sort_header_labels(&header_labels, next_col, next_dir);
                        let query = filter_query.borrow().clone();
                        populate_trash_rows(&this, &list, &size_groups, &armed_btn, &query);
                    }
                });
            }

            let scroller = gtk::ScrolledWindow::new();
            scroller.set_child(Some(&list));
            scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scroller.set_vexpand(true);
            scroller.set_propagate_natural_width(true);
            scroller.set_max_content_width(TRASH_POPOVER_MAX_WIDTH - 16);
            scroller.set_propagate_natural_height(true);
            scroller.set_max_content_height(crate::ui::popover_max_list_height(&self.root, 150));
            content.append(&scroller);
        }

        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let open_folder_btn = popover_action_button("Open Trash Folder in Sidebar");
        {
            let popover = self.trash_popover.clone();
            let on_action = self.on_action.clone();
            open_folder_btn.connect_clicked(move |_| {
                popover.popdown();
                on_action(ExplorerAction::OpenTrashFolder);
            });
        }

        let filter_entry = if let Some((list, size_groups)) = trash_list_and_groups {
            let footer = gtk::CenterBox::new();

            let entry = gtk::Entry::new();
            entry.set_placeholder_text(Some("Filter"));
            entry.set_width_chars(18);
            entry.set_halign(gtk::Align::Start);
            entry.set_valign(gtk::Align::Center);
            entry.set_margin_end(8);
            {
                let weak = Rc::downgrade(self);
                let armed_btn = armed_btn.clone();
                let filter_query = filter_query.clone();
                let content = content.clone();
                let min_width_floor = min_width_floor.clone();
                let min_height_floor = min_height_floor.clone();
                entry.connect_changed(move |entry| {
                    crate::ui::ratchet_min_width(&content, &min_width_floor);
                    crate::ui::ratchet_min_height(&content, &min_height_floor);
                    let query = entry.text().trim().to_lowercase();
                    *filter_query.borrow_mut() = query.clone();
                    if let Some(this) = weak.upgrade() {
                        populate_trash_rows(&this, &list, &size_groups, &armed_btn, &query);
                    }
                });
            }
            {
                let entry_weak = entry.downgrade();
                let pop_weak = self.trash_popover.downgrade();
                let keys = gtk::EventControllerKey::new();
                keys.connect_key_pressed(move |_, key, _, _| {
                    if key == gdk::Key::Escape {
                        if let Some(entry) = entry_weak.upgrade()
                            && !entry.text().is_empty()
                        {
                            entry.set_text("");
                            return glib::Propagation::Stop;
                        }
                        if let Some(pop) = pop_weak.upgrade() {
                            pop.popdown();
                            return glib::Propagation::Stop;
                        }
                    }
                    glib::Propagation::Proceed
                });
                entry.add_controller(keys);
            }
            footer.set_start_widget(Some(&entry));

            open_folder_btn.set_hexpand(false);
            open_folder_btn.set_halign(gtk::Align::Center);
            footer.set_center_widget(Some(&open_folder_btn));

            let empty_btn = gtk::Button::with_label("Empty Trash");
            empty_btn.add_css_class("flat");
            empty_btn.add_css_class("explorer-other-folder-button");
            empty_btn.set_focus_on_click(false);
            empty_btn.set_halign(gtk::Align::End);
            empty_btn.set_valign(gtk::Align::Center);
            let armed = armed_btn.clone();
            let on_action = self.on_action.clone();
            let weak = Rc::downgrade(self);
            empty_btn.connect_clicked(move |btn| {
                let is_armed = armed
                    .borrow()
                    .as_ref()
                    .is_some_and(|(path, _)| path.is_none());
                if is_armed {
                    armed.borrow_mut().take();
                    on_action(ExplorerAction::TrashEmpty);
                    if let Some(this) = weak.upgrade() {
                        this.refresh_trash_popover_if_open();
                    }
                } else {
                    if let Some((_, prev)) = armed.borrow_mut().take() {
                        prev.remove_css_class("error");
                    }
                    btn.add_css_class("error");
                    *armed.borrow_mut() = Some((None, btn.clone()));
                }
            });
            footer.set_end_widget(Some(&empty_btn));
            content.append(&footer);
            Some(entry)
        } else {
            content.append(&open_folder_btn);
            None
        };

        let max_width = if is_empty {
            POPOVER_MAX_WIDTH
        } else {
            TRASH_POPOVER_MAX_WIDTH
        };
        crate::ui::clear_initial_popover_prelight(&content);
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(max_width);
        clamp.set_tightening_threshold(max_width);
        clamp.set_child(Some(&content));
        self.trash_popover.set_child(Some(&clamp));
        filter_entry
    }

    /// Start or stop the periodic background check for folder changes.
    /// Runs only while the Explorer panel is visible.
    pub(crate) fn set_auto_refresh(self: &Rc<Self>, enabled: bool) {
        if !enabled {
            self.stop_auto_refresh();
            return;
        }
        if self.auto_refresh_timer.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let source_id = glib::timeout_add_seconds_local(AUTO_REFRESH_INTERVAL_SECS, move || {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !this.root.is_visible() {
                let _ = this.auto_refresh_timer.borrow_mut().take();
                return glib::ControlFlow::Break;
            }
            this.poll_changes();
            glib::ControlFlow::Continue
        });
        *self.auto_refresh_timer.borrow_mut() = Some(source_id);
    }

    fn stop_auto_refresh(&self) {
        self.diff_refresh.open_on_completion.set(false);
        if let Some(source_id) = self.auto_refresh_timer.borrow_mut().take() {
            source_id.remove();
        }
    }

    pub(crate) fn toggle_folder_popover(self: &Rc<Self>) {
        if self.folder_popover.is_visible() {
            self.folder_popover.popdown();
        } else {
            self.open_folder_popover();
        }
    }

    fn open_folder_popover(self: &Rc<Self>) {
        self.folder_popover_row_focused
            .set(self.focus_is_on_selected_row());
        if let Some(entry) = self.rebuild_folder_popover() {
            self.folder_popover.popup();
            let entry = entry.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(entry) = entry.upgrade() {
                    crate::ui::focus_popover_menu_item(&entry);
                }
            });
        }
    }

    fn rebuild_folder_popover(self: &Rc<Self>) -> Option<gtk::Entry> {
        self.rebuild_folder_popover_with_focus(None)
    }

    fn rebuild_folder_popover_with_focus(
        self: &Rc<Self>,
        focus_recent: Option<usize>,
    ) -> Option<gtk::Entry> {
        let root = self.root_folder.borrow().clone()?;
        let focus_first = self.folder_popover_row_focused.get();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_size_request(POPOVER_MIN_WIDTH, -1);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        let breadcrumbs_box = adw::WrapBox::new();
        breadcrumbs_box.set_child_spacing(2);
        breadcrumbs_box.set_line_spacing(2);
        {
            let popover = self.folder_popover.clone();
            let on_select = self.on_select_folder.clone();
            populate_breadcrumbs_box(&breadcrumbs_box, &root, &self.on_action, move |target| {
                popover.popdown();
                on_select(target, focus_first);
            });
        }
        let breadcrumb_buttons: Vec<gtk::Widget> =
            std::iter::successors(breadcrumbs_box.first_child(), |w| w.next_sibling())
                .filter(|w| w.is::<gtk::Button>() && w.get_visible() && w.is_sensitive())
                .collect();
        content.append(&breadcrumbs_box);

        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let location_row = build_folder_location_row(
            root.clone(),
            Some("Browse… (Shift+Ctrl+O)"),
            {
                let popover = self.folder_popover.clone();
                let on_select = self.on_select_folder.clone();
                move |target| {
                    popover.popdown();
                    on_select(target, focus_first);
                }
            },
            {
                let popover = self.folder_popover.clone();
                move |button| {
                    popover.popdown();
                    let _ = button.activate_action("win.open-folder", None);
                }
            },
        );
        let path_entry = location_row
            .first_child()
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .expect("location row starts with path entry");
        let browse_btn = location_row
            .last_child()
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .expect("location row ends with browse button");
        content.append(&location_row);

        let recent_dirs: Vec<PathBuf> = self
            .recent_directories()
            .into_iter()
            .filter(|dir| dir != &root)
            .collect();
        let mut recent_rows: Vec<(gtk::Button, gtk::Button)> = Vec::new();
        if !recent_dirs.is_empty() {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let home = glib::home_dir();
            let recent_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
            for (index, dir) in recent_dirs.into_iter().enumerate() {
                let (row, open_btn, remove_btn) = build_recent_folder_row(
                    &dir,
                    &home,
                    {
                        let popover = self.folder_popover.clone();
                        let on_select = self.on_select_folder.clone();
                        let target = dir.clone();
                        move || {
                            popover.popdown();
                            on_select(&target, focus_first);
                        }
                    },
                    {
                        let weak = Rc::downgrade(self);
                        let target = dir.clone();
                        move || {
                            if let Some(this) = weak.upgrade() {
                                this.recent_folders.borrow().remove(&target);
                                let _ = this.rebuild_folder_popover_with_focus(Some(index));
                            }
                        }
                    },
                );
                {
                    let on_action = self.on_action.clone();
                    let copy_path = dir.clone();
                    crate::ui::attach_right_click_copy_full_path(&open_btn, dir, move || {
                        on_action(ExplorerAction::CopyFullPathWithToast(copy_path.clone()));
                    });
                }
                recent_rows.push((open_btn, remove_btn));
                recent_list.append(&row);
            }
            content.append(&recent_list);
        }

        {
            let recent_rows_nav = recent_rows.clone();
            let path_entry_nav = path_entry.clone();
            let nav_keys = gtk::EventControllerKey::new();
            nav_keys.set_name(Some("based-folder-popover-nav"));
            nav_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            nav_keys.connect_key_pressed(move |_, key, _, modifiers| {
                if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) {
                    return glib::Propagation::Proceed;
                }
                if matches!(key, gtk::gdk::Key::Delete | gtk::gdk::Key::KP_Delete) {
                    if let Some((_, remove_btn)) = recent_rows_nav
                        .iter()
                        .find(|(open, remove)| open.is_focus() || remove.is_focus())
                    {
                        remove_btn.emit_clicked();
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                let mut rows: Vec<Vec<gtk::Widget>> = Vec::new();
                if !breadcrumb_buttons.is_empty() {
                    rows.push(breadcrumb_buttons.clone());
                }
                rows.push(vec![
                    path_entry_nav.clone().upcast(),
                    browse_btn.clone().upcast(),
                ]);
                for (open, remove) in &recent_rows_nav {
                    rows.push(vec![open.clone().upcast(), remove.clone().upcast()]);
                }
                crate::ui::handle_row_grid_navigation(&rows, key, modifiers)
            });
            content.add_controller(nav_keys);
        }

        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(POPOVER_MAX_WIDTH);
        clamp.set_tightening_threshold(POPOVER_MAX_WIDTH);
        clamp.set_child(Some(&content));
        self.folder_popover.set_child(Some(&clamp));

        if let Some(index) = focus_recent {
            let target: gtk::Widget = recent_rows
                .get(index.min(recent_rows.len().saturating_sub(1)))
                .map(|(open, _)| open.clone().upcast())
                .unwrap_or_else(|| path_entry.clone().upcast());
            glib::idle_add_local_once(move || {
                crate::ui::focus_popover_menu_item(&target);
            });
        }
        Some(path_entry)
    }

    fn recent_directories(&self) -> Vec<PathBuf> {
        if !self.recent_folders_enabled.get() {
            return Vec::new();
        }
        self.recent_folders.borrow().pruned_directories()
    }

    pub(crate) fn existing_recent_folders(&self) -> Vec<PathBuf> {
        self.recent_directories()
    }

    pub(crate) fn set_recent_folders_enabled(&self, enabled: bool) {
        self.recent_folders_enabled.set(enabled);
    }

    pub(crate) fn clear_recent_folders(&self) -> io::Result<()> {
        self.recent_folders.borrow().clear()
    }

    #[cfg(test)]
    pub(crate) fn set_recent_folders_for_test(&self, recent: RecentDocuments) {
        *self.recent_folders.borrow_mut() = recent;
    }

    /// Present a modal dialog with a path entry, a **Browse…** button, and the
    /// list of remembered recent folders that still exist on disk.
    pub(crate) fn open_recent_folders_dialog(
        self: &Rc<Self>,
        parent: &impl IsA<gtk::Widget>,
        base_dir: PathBuf,
        on_browse: impl Fn() + 'static,
    ) -> adw::Dialog {
        let dialog = adw::Dialog::builder()
            .title("Open Folder")
            .content_width(440)
            .build();
        let on_browse: Rc<dyn Fn()> = Rc::new(on_browse);

        {
            let dialog_weak = dialog.downgrade();
            let on_browse = on_browse.clone();
            let key_controller = gtk::EventControllerKey::new();
            key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            key_controller.connect_key_pressed(move |_, key, _, state| {
                let mods = state
                    & (gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK);
                if mods == (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK)
                    && matches!(key, gdk::Key::o | gdk::Key::O)
                {
                    if let Some(dialog) = dialog_weak.upgrade() {
                        dialog.close();
                    }
                    on_browse();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            dialog.add_controller(key_controller);
        }

        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        let location_row = build_folder_location_row(
            base_dir,
            None,
            {
                let dialog_weak = dialog.downgrade();
                let on_select = self.on_select_folder.clone();
                move |target| {
                    if let Some(dialog) = dialog_weak.upgrade() {
                        dialog.close();
                    }
                    on_select(target, false);
                }
            },
            {
                let dialog_weak = dialog.downgrade();
                let on_browse = on_browse.clone();
                move |_| {
                    if let Some(dialog) = dialog_weak.upgrade() {
                        dialog.close();
                    }
                    on_browse();
                }
            },
        );
        let path_entry = location_row
            .first_child()
            .and_then(|w| w.downcast::<gtk::Entry>().ok())
            .expect("location row starts with path entry");
        let browse_btn = location_row
            .last_child()
            .and_then(|w| w.downcast::<gtk::Button>().ok())
            .expect("location row ends with browse button");
        content.append(&location_row);

        let toasts = adw::ToastOverlay::new();
        let recent_container = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let recent_rows: Rc<RefCell<Vec<(gtk::Button, gtk::Button)>>> =
            Rc::new(RefCell::new(Vec::new()));
        populate_recent_folders_dialog_list(
            self,
            &dialog,
            &toasts,
            &recent_container,
            &path_entry,
            &recent_rows,
            None,
        );
        content.append(&recent_container);

        {
            let recent_rows_nav = Rc::clone(&recent_rows);
            let path_entry_nav = path_entry.clone();
            let nav_keys = gtk::EventControllerKey::new();
            nav_keys.set_name(Some("based-recent-folders-dialog-nav"));
            nav_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            nav_keys.connect_key_pressed(move |_, key, _, modifiers| {
                if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) {
                    return glib::Propagation::Proceed;
                }
                if matches!(key, gtk::gdk::Key::Delete | gtk::gdk::Key::KP_Delete) {
                    let target = recent_rows_nav
                        .borrow()
                        .iter()
                        .find(|(open, remove)| open.is_focus() || remove.is_focus())
                        .map(|(_, remove)| remove.clone());
                    if let Some(remove_btn) = target {
                        remove_btn.emit_clicked();
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                let mut rows: Vec<Vec<gtk::Widget>> = vec![vec![
                    path_entry_nav.clone().upcast(),
                    browse_btn.clone().upcast(),
                ]];
                for (open, remove) in recent_rows_nav.borrow().iter() {
                    rows.push(vec![open.clone().upcast(), remove.clone().upcast()]);
                }
                crate::ui::handle_row_grid_navigation(&rows, key, modifiers)
            });
            content.add_controller(nav_keys);
        }

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&adw::HeaderBar::new());
        toolbar_view.set_content(Some(&content));
        toasts.set_child(Some(&toolbar_view));
        dialog.set_child(Some(&toasts));

        dialog.present(Some(parent));
        let entry_weak = path_entry.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(entry) = entry_weak.upgrade() {
                entry.grab_focus();
            }
        });
        dialog
    }

    pub(crate) fn refresh(&self) {
        let expanded = self.expanded_directories();
        let selected = self.selected_paths();
        let was_check_mode = self.check_mode.get();
        self.refresh_preserving_state(&expanded, &selected, was_check_mode);
    }

    /// Refresh the tree while rewriting any expanded directory and selected
    /// paths beneath `old_dir` to `new_dir` so expanded subtrees and selections
    /// stay intact after a folder rename or move.
    pub(crate) fn refresh_after_dir_rename(&self, old_dir: &Path, new_dir: &Path) {
        let rewrite = |path: PathBuf| {
            if let Ok(rel) = path.strip_prefix(old_dir) {
                new_dir.join(rel)
            } else {
                path
            }
        };
        let expanded: Vec<PathBuf> = self
            .expanded_directories()
            .into_iter()
            .map(&rewrite)
            .collect();
        let selected: HashSet<PathBuf> = self.selected_paths().into_iter().map(rewrite).collect();
        let was_check_mode = self.check_mode.get();
        self.refresh_preserving_state(&expanded, &selected, was_check_mode);
    }

    /// Refresh the tree and ensure `dir` (when inside the current root) is
    /// expanded so a newly created child is immediately visible.
    pub(crate) fn refresh_and_expand(&self, dir: &Path) {
        let mut expanded = self.expanded_directories();
        if !expanded.iter().any(|existing| existing == dir) {
            expanded.push(dir.to_path_buf());
        }
        let selected = self.selected_paths();
        let was_check_mode = self.check_mode.get();
        self.refresh_preserving_state(&expanded, &selected, was_check_mode);
    }

    fn refresh_preserving_state(
        &self,
        expanded: &[PathBuf],
        selected: &HashSet<PathBuf>,
        was_check_mode: bool,
    ) {
        if self.listing_state.get() == ListingState::Deferred && !self.shown.get() {
            return;
        }
        self.item_popover.popdown();
        let Some(root) = self.root_folder.borrow().clone() else {
            return;
        };
        let show_hidden = self.show_hidden.get();
        if let Ok(listing) = explorer::list_directory(&root, show_hidden) {
            self.bump_listing_generation();
            self.listing_state.set(ListingState::Ready);
            self.install_tree_model(listing.entries);
            self.restore_expanded_directories(expanded);
            self.restore_selection_by_paths(selected, was_check_mode);
            let captured = self.capture_listing(&root, &self.expanded_directories());
            *self.last_listing.borrow_mut() = captured;
            self.sync_active_file_styles();
        }
        self.refresh_diffs();
    }

    fn poll_changes(&self) {
        match self.listing_state.get() {
            ListingState::Loading => return,
            ListingState::Deferred => {
                if self.shown.get() {
                    let _ = self.ensure_listed();
                    self.refresh_diffs();
                }
                return;
            }
            ListingState::Ready => {}
        }
        let Some(root) = self.root_folder.borrow().clone() else {
            return;
        };
        let expanded = self.expanded_directories();
        let current = self.capture_listing(&root, &expanded);
        let disk_changed = {
            let prev = self.last_listing.borrow();
            current.iter().any(|(dir, entries)| {
                prev.iter()
                    .find(|(prev_dir, _)| prev_dir == dir)
                    .is_some_and(|(_, prev_entries)| prev_entries != entries)
            })
        };
        if disk_changed && let Some((_, root_entries)) = current.first() {
            let selected = self.selected_paths();
            let was_check_mode = self.check_mode.get();
            self.install_tree_model(root_entries.clone());
            self.restore_expanded_directories(&expanded);
            self.restore_selection_by_paths(&selected, was_check_mode);
            let updated = self.capture_listing(&root, &self.expanded_directories());
            *self.last_listing.borrow_mut() = updated;
            self.sync_active_file_styles();
        } else {
            *self.last_listing.borrow_mut() = current;
        }
        if disk_changed || !self.diff_refresh.running.get() {
            self.refresh_diffs();
        }
    }

    fn selected_paths(&self) -> HashSet<PathBuf> {
        self.selected_entries()
            .into_iter()
            .map(|(_, entry)| entry.path)
            .collect()
    }

    fn restore_selection_by_paths(&self, paths: &HashSet<PathBuf>, was_check_mode: bool) {
        if paths.is_empty() {
            return;
        }
        let (Some(tree_model), Some(selection)) = (
            self.tree_model.borrow().clone(),
            self.selection.borrow().clone(),
        ) else {
            return;
        };
        let mut matched = 0usize;
        let mut first_pos = None;
        for pos in 0..tree_model.n_items() {
            let Some(row) = tree_model.row(pos) else {
                continue;
            };
            let Some(entry) = entry_from_tree_row(&row) else {
                continue;
            };
            if paths.contains(&entry.path) {
                selection.select_item(pos, false);
                if first_pos.is_none() {
                    first_pos = Some(pos);
                }
                matched += 1;
            }
        }
        self.check_mode
            .set(matched >= 2 || (was_check_mode && matched >= 1));
        sync_selection_icons_for(&self.list_view, &selection, self.check_mode.get());
        if let Some(pos) = first_pos {
            self.selection_anchor.set(Some(pos));
            self.list_view
                .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
        }
    }

    fn expanded_directories(&self) -> Vec<PathBuf> {
        let Some(tree_model) = self.tree_model.borrow().clone() else {
            return Vec::new();
        };
        let mut expanded = Vec::new();
        for pos in 0..tree_model.n_items() {
            let Some(row) = tree_model.row(pos) else {
                continue;
            };
            if !row.is_expanded() {
                continue;
            }
            let Some(item) = row.item() else {
                continue;
            };
            let Ok(boxed) = item.downcast::<glib::BoxedAnyObject>() else {
                continue;
            };
            let entry = boxed.borrow::<ExplorerEntry>();
            if entry.is_dir {
                expanded.push(entry.path.clone());
            }
        }
        expanded
    }

    fn restore_expanded_directories(&self, expanded: &[PathBuf]) {
        if expanded.is_empty() {
            return;
        }
        let Some(tree_model) = self.tree_model.borrow().clone() else {
            return;
        };
        let targets: HashSet<&Path> = expanded.iter().map(PathBuf::as_path).collect();
        let mut pos = 0;
        while pos < tree_model.n_items() {
            if let Some(row) = tree_model.row(pos)
                && let Some(item) = row.item()
                && let Ok(boxed) = item.downcast::<glib::BoxedAnyObject>()
            {
                let should_expand = {
                    let entry = boxed.borrow::<ExplorerEntry>();
                    entry.is_dir && targets.contains(entry.path.as_path())
                };
                if should_expand && !row.is_expanded() {
                    row.set_expanded(true);
                }
            }
            pos += 1;
        }
    }

    fn capture_listing(
        &self,
        root: &Path,
        expanded: &[PathBuf],
    ) -> Vec<(PathBuf, Vec<ExplorerEntry>)> {
        let show_hidden = self.show_hidden.get();
        let mut captured = Vec::with_capacity(1 + expanded.len());
        if let Ok(listing) = explorer::list_directory(root, show_hidden) {
            captured.push((root.to_path_buf(), listing.entries));
        }
        for dir in expanded {
            if let Ok(listing) = explorer::list_directory(dir, show_hidden) {
                captured.push((dir.clone(), listing.entries));
            }
        }
        captured
    }

    fn install_tree_model(&self, entries: Vec<ExplorerEntry>) {
        let root_store = store_from_entries(entries);
        let show_hidden = self.show_hidden.get();
        let tree_model = gtk::TreeListModel::new(root_store, false, false, move |item| {
            let boxed = item.downcast_ref::<glib::BoxedAnyObject>()?;
            let entry = boxed.borrow::<ExplorerEntry>();
            if !entry.is_dir {
                return None;
            }
            let listing = explorer::list_directory(&entry.path, show_hidden).ok()?;
            Some(store_from_entries(listing.entries).upcast())
        });
        let selection = gtk::MultiSelection::new(Some(tree_model.clone()));
        self.check_mode.set(false);
        self.selection_anchor.set(None);
        self.list_view.remove_css_class("explorer-check-mode");
        {
            let list_view = self.list_view.clone();
            let check_mode = self.check_mode.clone();
            let selection_anchor = self.selection_anchor.clone();
            selection.connect_selection_changed(move |sel, _, _| {
                let sel_set = sel.selection();
                let count = sel_set.size();
                if count >= 2 {
                    check_mode.set(true);
                } else if count == 0 {
                    check_mode.set(false);
                    selection_anchor.set(None);
                } else if count == 1 {
                    selection_anchor.set(Some(sel_set.nth(0)));
                }
                sync_selection_icons_for(&list_view, sel, check_mode.get());
            });
        }

        *self.tree_model.borrow_mut() = Some(tree_model);
        *self.selection.borrow_mut() = Some(selection.clone());
        self.list_view.set_model(Some(&selection));
    }

    fn activate_row(&self, pos: u32) {
        let Some(tree_model) = self.tree_model.borrow().clone() else {
            return;
        };
        let Some(row) = tree_model.row(pos) else {
            return;
        };
        let Some(item) = row.item() else {
            return;
        };
        let Ok(boxed) = item.downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let (path, is_dir) = {
            let entry = boxed.borrow::<ExplorerEntry>();
            (entry.path.clone(), entry.is_dir)
        };
        if is_dir {
            (self.on_action)(ExplorerAction::OpenAsRoot(path));
        } else {
            (self.on_open_file)(&path);
        }
    }

    fn toggle_row_expansion(&self, pos: u32) {
        let Some(tree_model) = self.tree_model.borrow().clone() else {
            return;
        };
        let Some(row) = tree_model.row(pos) else {
            return;
        };
        row.set_expanded(!row.is_expanded());
        self.list_view
            .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
        self.focus_tree();
    }

    /// Mark the row matching `path` (or clear the mark when `None`) as the
    /// active tab's file without changing the user's deliberate sidebar
    /// selection or stealing keyboard focus.
    pub(crate) fn set_active_file(&self, path: Option<&Path>) {
        let target = path.map(|p| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
        *self.active_file_path.borrow_mut() = target;
        self.sync_active_file_styles();
    }

    #[cfg(test)]
    pub(crate) fn row_icon_name_for_test(&self, path: &Path) -> Option<String> {
        let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut stack = vec![self.list_view.clone().upcast::<gtk::Widget>()];
        while let Some(widget) = stack.pop() {
            if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>()
                && let Some(row) = expander.list_row()
                && let Some(entry) = entry_from_tree_row(&row)
            {
                let entry_canon = entry.path.canonicalize().unwrap_or(entry.path);
                if entry_canon == target {
                    return expander
                        .child()
                        .and_then(|w| w.first_child())
                        .and_then(|w| w.downcast::<gtk::Image>().ok())
                        .and_then(|img| img.icon_name())
                        .map(|s| s.to_string());
                }
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                stack.push(next);
            }
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn row_has_active_file_class(&self, path: &Path) -> bool {
        let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut stack = vec![self.list_view.clone().upcast::<gtk::Widget>()];
        while let Some(widget) = stack.pop() {
            if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>()
                && let Some(row) = expander.list_row()
                && let Some(entry) = entry_from_tree_row(&row)
            {
                let entry_canon = entry.path.canonicalize().unwrap_or(entry.path);
                if entry_canon == target {
                    return expander.has_css_class("explorer-active-file");
                }
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                stack.push(next);
            }
        }
        false
    }

    fn sync_active_file_styles(&self) {
        let active = self.active_file_path.borrow().clone();
        let mut stack = vec![self.list_view.clone().upcast::<gtk::Widget>()];
        while let Some(widget) = stack.pop() {
            if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>() {
                let matches = active.as_deref().is_some_and(|target| {
                    expander
                        .list_row()
                        .and_then(|row| entry_from_tree_row(&row))
                        .is_some_and(|entry| {
                            let entry_canon = entry.path.canonicalize().unwrap_or(entry.path);
                            entry_canon == target
                        })
                });
                if matches {
                    expander.add_css_class("explorer-active-file");
                } else {
                    expander.remove_css_class("explorer-active-file");
                }
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                stack.push(next);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn is_check_mode_for_test(&self) -> bool {
        self.check_mode.get()
    }

    #[cfg(test)]
    pub(crate) fn has_cut_clipboard_for_test(&self) -> bool {
        self.clipboard
            .borrow()
            .as_ref()
            .is_some_and(|c| c.op == ClipboardOp::Cut)
    }

    #[cfg(test)]
    pub(crate) fn list_view_for_test(&self) -> &gtk::ListView {
        &self.list_view
    }

    #[cfg(test)]
    pub(crate) fn select_path_for_test(&self, path: &Path) {
        let (Some(tree_model), Some(selection)) = (
            self.tree_model.borrow().clone(),
            self.selection.borrow().clone(),
        ) else {
            return;
        };
        let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        for pos in 0..tree_model.n_items() {
            let Some(row) = tree_model.row(pos) else {
                continue;
            };
            let Some(entry) = entry_from_tree_row(&row) else {
                continue;
            };
            let entry_canon = entry.path.canonicalize().unwrap_or(entry.path);
            if entry_canon == target {
                self.check_mode.set(false);
                selection.select_item(pos, true);
                sync_selection_icons_for(&self.list_view, &selection, false);
                return;
            }
        }
        self.check_mode.set(false);
        selection.unselect_all();
    }

    #[cfg(test)]
    pub(crate) fn click_row_icon_for_test(&self, path: &Path, ctrl: bool) {
        let (Some(tree_model), Some(selection)) = (
            self.tree_model.borrow().clone(),
            self.selection.borrow().clone(),
        ) else {
            return;
        };
        let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        for pos in 0..tree_model.n_items() {
            let Some(row) = tree_model.row(pos) else {
                continue;
            };
            let Some(entry) = entry_from_tree_row(&row) else {
                continue;
            };
            let entry_canon = entry.path.canonicalize().unwrap_or(entry.path);
            if entry_canon == target {
                apply_icon_click(&selection, &self.check_mode, &self.list_view, pos, ctrl);
                return;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn ctrl_click_row_label_for_test(&self, path: &Path) {
        let (Some(tree_model), Some(selection)) = (
            self.tree_model.borrow().clone(),
            self.selection.borrow().clone(),
        ) else {
            return;
        };
        let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        for pos in 0..tree_model.n_items() {
            let Some(row) = tree_model.row(pos) else {
                continue;
            };
            let Some(entry) = entry_from_tree_row(&row) else {
                continue;
            };
            let entry_canon = entry.path.canonicalize().unwrap_or(entry.path);
            if entry_canon == target {
                apply_ctrl_click(&selection, &self.check_mode, &self.list_view, pos);
                return;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn add_path_to_selection_for_test(&self, path: &Path) {
        let (Some(tree_model), Some(selection)) = (
            self.tree_model.borrow().clone(),
            self.selection.borrow().clone(),
        ) else {
            return;
        };
        let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        for pos in 0..tree_model.n_items() {
            let Some(row) = tree_model.row(pos) else {
                continue;
            };
            let Some(entry) = entry_from_tree_row(&row) else {
                continue;
            };
            let entry_canon = entry.path.canonicalize().unwrap_or(entry.path);
            if entry_canon == target {
                selection.select_item(pos, false);
                return;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn selected_positions_for_test(&self) -> Vec<u32> {
        let Some(selection) = self.selection.borrow().clone() else {
            return Vec::new();
        };
        let bitset = selection.selection();
        let Some((iter, first)) = gtk::BitsetIter::init_first(&bitset) else {
            return Vec::new();
        };
        let mut positions = vec![first];
        positions.extend(iter);
        positions
    }

    #[cfg(test)]
    pub(crate) fn selected_paths_for_test(&self) -> Vec<PathBuf> {
        self.selected_entries()
            .into_iter()
            .map(|(_, entry)| entry.path)
            .collect()
    }

    fn open_context_popover_at(&self, x: f64, y: f64) -> bool {
        if self.item_popover.is_visible() {
            self.item_popover.popdown();
        }
        let Some(root) = self.root_folder.borrow().clone() else {
            return false;
        };
        let rect = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
        match row_at_point(&self.scroller, x, y) {
            RowHit::Ignore => false,
            RowHit::Row(tree_row) => {
                let pos = tree_row.position();
                if let Some(selection) = self.selection.borrow().as_ref()
                    && !selection.is_selected(pos)
                {
                    self.check_mode.set(false);
                    selection.select_item(pos, true);
                    sync_selection_icons_for(&self.list_view, selection, false);
                }
                self.selection_anchor.set(Some(pos));
                self.item_popover_focus_pos.set(Some(pos));
                self.list_view
                    .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                let selected = self.selected_entries();
                if selected.len() > 1 {
                    let entries: Vec<ExplorerEntry> =
                        selected.into_iter().map(|(_, entry)| entry).collect();
                    self.popup_multi_item_popover(&entries, &rect, false);
                    return true;
                }
                let Some(entry) = entry_from_tree_row(&tree_row) else {
                    return false;
                };
                self.popup_item_popover(&entry, &rect, false);
                true
            }
            RowHit::Empty => {
                self.item_popover_focus_pos.set(None);
                self.popup_empty_popover(&root, &rect)
            }
        }
    }

    fn selected_entries(&self) -> Vec<(u32, ExplorerEntry)> {
        let (Some(tree_model), Some(selection)) = (
            self.tree_model.borrow().clone(),
            self.selection.borrow().clone(),
        ) else {
            return Vec::new();
        };
        selected_entries_from(&tree_model, &selection)
    }

    fn single_selected_entry(&self) -> Option<(u32, ExplorerEntry)> {
        let mut selected = self.selected_entries();
        if selected.len() == 1 {
            selected.pop()
        } else {
            None
        }
    }

    /// Open the context popover for the currently selected row(s) (or empty
    /// list space when nothing is selected), triggered by the Menu key or
    /// Shift+F10.
    pub(crate) fn open_context_popover_for_selected(&self) -> bool {
        if self.item_popover.is_visible() {
            self.item_popover.popdown();
        }
        let Some(root) = self.root_folder.borrow().clone() else {
            return false;
        };
        let selected = self.selected_entries();
        if selected.is_empty() {
            self.item_popover_focus_pos.set(None);
            return self.popup_empty_popover(&root, &gdk::Rectangle::new(12, 12, 1, 1));
        }
        let first_pos = selected[0].0;
        self.item_popover_focus_pos.set(Some(first_pos));
        let rect = row_bounds_in_scroller(&self.list_view, &self.scroller, first_pos)
            .unwrap_or_else(|| gdk::Rectangle::new(12, 12, 1, 1));
        if selected.len() == 1 {
            self.popup_item_popover(&selected[0].1, &rect, false);
        } else {
            let entries: Vec<ExplorerEntry> = selected.into_iter().map(|(_, e)| e).collect();
            self.popup_multi_item_popover(&entries, &rect, false);
        }
        true
    }

    /// Open the item popover for the currently selected row(s) with Delete
    /// already armed and focused. Returns false for nested items inside a
    /// trashed folder (which cannot be individually deleted).
    pub(crate) fn open_armed_delete_for_selected(&self) -> bool {
        let selected = self.selected_entries();
        if selected.is_empty() {
            return false;
        }
        let first_pos = selected[0].0;
        let rect = row_bounds_in_scroller(&self.list_view, &self.scroller, first_pos)
            .unwrap_or_else(|| gdk::Rectangle::new(12, 12, 1, 1));
        if selected.len() == 1 {
            let entry = &selected[0].1;
            if self.trash_store.is_inside_trash(&entry.path)
                && self.trash_store.entry_for_path(&entry.path).is_none()
            {
                return false;
            }
            self.popup_item_popover(entry, &rect, true);
            return true;
        }
        let entries: Vec<ExplorerEntry> = selected.into_iter().map(|(_, e)| e).collect();
        let pruned = explorer::prune_nested_entries(&entries);
        let any_in_trash = pruned
            .iter()
            .any(|e| self.trash_store.is_inside_trash(&e.path));
        if any_in_trash
            && pruned
                .iter()
                .any(|e| self.trash_store.entry_for_path(&e.path).is_none())
        {
            return false;
        }
        self.popup_multi_item_popover(&entries, &rect, true);
        true
    }

    pub(crate) fn focus_tree(&self) {
        self.list_view.grab_focus();
    }

    fn leave_tree_focus(&self, forward: bool) {
        if forward {
            self.diffs_button.grab_focus();
        } else if self.up_button.is_sensitive() {
            self.up_button.grab_focus();
        } else {
            self.folder_button.grab_focus();
        }
    }

    /// Select and focus the row for `path`, falling back to the first row when
    /// the file is not present in the current listing (for example because it
    /// is hidden or was deleted).
    pub(crate) fn focus_path_or_first_row(&self, path: &Path) {
        let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let (Some(tree_model), Some(selection)) = (
            self.tree_model.borrow().clone(),
            self.selection.borrow().clone(),
        ) else {
            self.focus_tree();
            return;
        };
        for pos in 0..tree_model.n_items() {
            let Some(row) = tree_model.row(pos) else {
                continue;
            };
            let Some(entry) = entry_from_tree_row(&row) else {
                continue;
            };
            let entry_canon = entry.path.canonicalize().unwrap_or(entry.path);
            if entry_canon == target {
                self.select_and_focus_row(&selection, pos);
                return;
            }
        }
        self.focus_first_row_or_tree();
    }

    /// Select and focus the first row of the current listing. An empty listing
    /// only receives tree focus.
    pub(crate) fn focus_first_row_or_tree(&self) {
        let (Some(tree_model), Some(selection)) = (
            self.tree_model.borrow().clone(),
            self.selection.borrow().clone(),
        ) else {
            self.focus_tree();
            return;
        };
        if tree_model.n_items() == 0 {
            self.focus_tree();
            return;
        }
        self.select_and_focus_row(&selection, 0);
    }

    fn select_and_focus_row(&self, selection: &gtk::MultiSelection, pos: u32) {
        self.check_mode.set(false);
        selection.select_item(pos, true);
        sync_selection_icons_for(&self.list_view, selection, false);
        self.list_view
            .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
        self.focus_tree();
    }

    fn navigate_left(&self) -> bool {
        let selected = self.selected_entries();
        if selected.len() > 1 {
            return false;
        }
        if let Some((pos, _)) = selected.first() {
            let pos = *pos;
            let Some(tree_model) = self.tree_model.borrow().clone() else {
                return false;
            };
            let Some(row) = tree_model.row(pos) else {
                return false;
            };
            if row.is_expandable() && row.is_expanded() {
                row.set_expanded(false);
                self.list_view
                    .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                self.focus_tree();
                return true;
            }
            if let Some(parent) = row.parent()
                && let Some(selection) = self.selection.borrow().as_ref()
            {
                self.select_and_focus_row(selection, parent.position());
                return true;
            }
        }
        if self.parent_folder().is_some() {
            (self.on_action)(ExplorerAction::OpenParentFolder);
            return true;
        }
        false
    }

    fn navigate_right(&self) -> bool {
        let Some((pos, _)) = self.single_selected_entry() else {
            return false;
        };
        let Some(tree_model) = self.tree_model.borrow().clone() else {
            return false;
        };
        let Some(row) = tree_model.row(pos) else {
            return false;
        };
        let Some(selection) = self.selection.borrow().clone() else {
            return false;
        };
        let next_pos = pos + 1;
        if row.is_expandable() {
            if !row.is_expanded() {
                row.set_expanded(true);
                self.list_view
                    .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                self.focus_tree();
                return true;
            }
            if tree_model
                .row(next_pos)
                .is_some_and(|child| child.parent().is_some_and(|parent| parent == row))
            {
                self.select_and_focus_row(&selection, next_pos);
            }
            return true;
        }
        if tree_model
            .row(next_pos)
            .is_some_and(|sibling| sibling.parent() == row.parent())
        {
            self.select_and_focus_row(&selection, next_pos);
        }
        true
    }

    /// Handle Enter or double-click in the sidebar: a folder becomes the
    /// sidebar root; a file opens in a tab (or all selected files when multiple
    /// files are selected).
    pub(crate) fn activate_selected(&self) -> bool {
        self.activate_selected_impl(false)
    }

    /// Handle Space in the sidebar: a folder toggles expansion; a file opens in
    /// a tab (or all selected files when multiple files are selected).
    pub(crate) fn activate_selected_with_space(&self) -> bool {
        self.activate_selected_impl(true)
    }

    fn activate_selected_impl(&self, space: bool) -> bool {
        let selected = self.selected_entries();
        if selected.len() == 1 {
            let (pos, entry) = &selected[0];
            if space && entry.is_dir {
                self.toggle_row_expansion(*pos);
            } else {
                self.activate_row(*pos);
            }
            return true;
        }
        if selected.len() > 1 {
            if selected.iter().all(|(_, e)| !e.is_dir) {
                let paths: Vec<PathBuf> = selected.into_iter().map(|(_, e)| e.path).collect();
                (self.on_action)(ExplorerAction::OpenFiles(paths));
            }
            return true;
        }
        false
    }

    pub(crate) fn rename_selected(&self) -> bool {
        let Some((_, entry)) = self.single_selected_entry() else {
            return false;
        };
        if self.trash_store.is_inside_trash(&entry.path) {
            return false;
        }
        (self.on_action)(ExplorerAction::Rename {
            path: entry.path,
            is_dir: entry.is_dir,
        });
        true
    }

    pub(crate) fn cut_selected(&self) -> bool {
        let entries: Vec<ExplorerEntry> = self
            .selected_entries()
            .into_iter()
            .map(|(_, e)| e)
            .collect();
        let pruned = explorer::prune_nested_entries(&entries);
        if pruned.is_empty()
            || pruned
                .iter()
                .any(|e| self.trash_store.is_inside_trash(&e.path))
        {
            return false;
        }
        self.set_clipboard(ClipboardOp::Cut, pruned);
        true
    }

    pub(crate) fn copy_selected(&self) -> bool {
        let entries: Vec<ExplorerEntry> = self
            .selected_entries()
            .into_iter()
            .map(|(_, e)| e)
            .collect();
        let pruned = explorer::prune_nested_entries(&entries);
        if pruned.is_empty() {
            return false;
        }
        self.set_clipboard(ClipboardOp::Copy, pruned);
        true
    }

    pub(crate) fn paste_into_selected(&self) -> bool {
        if self.clipboard.borrow().is_none() {
            return false;
        }
        let dest_dir = if let Some((_, entry)) = self.single_selected_entry() {
            if entry.is_dir {
                entry.path
            } else {
                entry
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .or_else(|| self.root_folder.borrow().clone())
                    .unwrap_or_default()
            }
        } else {
            self.root_folder.borrow().clone().unwrap_or_default()
        };
        if dest_dir.as_os_str().is_empty() || self.trash_store.is_inside_trash(&dest_dir) {
            return false;
        }
        self.paste_into_dir(&dest_dir);
        true
    }

    fn set_clipboard(&self, op: ClipboardOp, entries: Vec<ExplorerEntry>) {
        self.flash_clipboard_rows(&entries);
        *self.clipboard.borrow_mut() = Some(ExplorerClipboard { op, entries });
        self.sync_cut_row_styles();
    }

    fn flash_clipboard_rows(&self, entries: &[ExplorerEntry]) {
        const CLIPBOARD_FLASH_MS: u64 = 100;
        let generation = self.clipboard_flash_gen.get().wrapping_add(1);
        self.clipboard_flash_gen.set(generation);

        let paths: HashSet<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
        let mut stack = vec![self.list_view.clone().upcast::<gtk::Widget>()];
        while let Some(widget) = stack.pop() {
            if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>()
                && let Some(row) = expander.parent()
            {
                let matches = expander
                    .list_row()
                    .and_then(|list_row| entry_from_tree_row(&list_row))
                    .is_some_and(|entry| paths.contains(&entry.path));
                if matches {
                    row.add_css_class("explorer-clipboard-flash");
                } else {
                    row.remove_css_class("explorer-clipboard-flash");
                }
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                stack.push(next);
            }
        }

        let list_view_weak = self.list_view.downgrade();
        let gen_cell = self.clipboard_flash_gen.clone();
        glib::timeout_add_local_once(
            std::time::Duration::from_millis(CLIPBOARD_FLASH_MS),
            move || {
                if gen_cell.get() != generation {
                    return;
                }
                let Some(list_view) = list_view_weak.upgrade() else {
                    return;
                };
                let mut stack = vec![list_view.upcast::<gtk::Widget>()];
                while let Some(widget) = stack.pop() {
                    if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>()
                        && let Some(row) = expander.parent()
                    {
                        row.remove_css_class("explorer-clipboard-flash");
                    }
                    let mut child = widget.first_child();
                    while let Some(next) = child {
                        child = next.next_sibling();
                        stack.push(next);
                    }
                }
            },
        );
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.selection
            .borrow()
            .as_ref()
            .is_some_and(|selection| selection.selection().size() > 0)
    }

    pub(crate) fn clear_selection(&self) {
        let had_check_mode = self.check_mode.replace(false);
        let had_anchor = self.selection_anchor.replace(None).is_some();
        if let Some(selection) = self.selection.borrow().as_ref() {
            let had_selection = selection.selection().size() > 0;
            if !had_check_mode && !had_selection && !had_anchor {
                return;
            }
            if had_selection {
                selection.unselect_all();
            }
            sync_selection_icons_for(&self.list_view, selection, false);
        } else if had_check_mode {
            self.list_view.remove_css_class("explorer-check-mode");
        }
    }

    fn handle_tree_escape(&self) -> bool {
        if self.clear_cut_clipboard() {
            return true;
        }
        if self.exit_check_mode_or_multi_selection() {
            return true;
        }
        self.clear_selection();
        (self.on_action)(ExplorerAction::ReturnFocus);
        true
    }

    fn handle_panel_escape(&self) -> bool {
        if self.any_popover_visible() {
            return false;
        }
        let in_popover = self
            .root
            .root()
            .and_then(|root| root.downcast::<gtk::Window>().ok())
            .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window))
            .is_some_and(|focus| focus.ancestor(gtk::Popover::static_type()).is_some());
        if in_popover {
            return false;
        }
        self.clear_selection();
        (self.on_action)(ExplorerAction::ReturnFocus);
        true
    }

    fn any_popover_visible(&self) -> bool {
        self.folder_popover.is_visible()
            || self.diffs_popover.is_visible()
            || self.item_popover.is_visible()
            || self.search_popover.is_visible()
            || self.trash_popover.is_visible()
    }

    fn exit_check_mode_or_multi_selection(&self) -> bool {
        let Some(selection) = self.selection.borrow().clone() else {
            return false;
        };
        let sel_set = selection.selection();
        let count = sel_set.size();
        if !self.check_mode.get() && count < 2 {
            return false;
        }
        let n_items = selection.n_items();
        let target_pos = self
            .focused_row_position()
            .filter(|&pos| pos < n_items)
            .or_else(|| {
                self.selection_anchor
                    .get()
                    .filter(|&pos| pos < n_items && selection.is_selected(pos))
            })
            .or_else(|| gtk::BitsetIter::init_first(&sel_set).map(|(_, first)| first));
        self.check_mode.set(false);
        if let Some(pos) = target_pos {
            if count != 1 || !selection.is_selected(pos) {
                selection.select_item(pos, true);
            }
            self.selection_anchor.set(Some(pos));
        }
        sync_selection_icons_for(&self.list_view, &selection, false);
        true
    }

    fn focused_row_position(&self) -> Option<u32> {
        let focus = self
            .list_view
            .root()
            .and_then(|root| root.downcast::<gtk::Window>().ok())
            .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window))?;
        if !focus.is_ancestor(&self.list_view) {
            return None;
        }
        let mut current = Some(focus.clone());
        while let Some(widget) = current {
            if &widget == self.list_view.upcast_ref::<gtk::Widget>() {
                break;
            }
            if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>() {
                return expander.list_row().map(|row| row.position());
            }
            current = widget.parent();
        }
        let mut stack = vec![focus];
        while let Some(widget) = stack.pop() {
            if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>() {
                return expander.list_row().map(|row| row.position());
            }
            let mut child = widget.first_child();
            while let Some(next) = child {
                child = next.next_sibling();
                stack.push(next);
            }
        }
        None
    }

    fn clear_cut_clipboard(&self) -> bool {
        let is_cut = self
            .clipboard
            .borrow()
            .as_ref()
            .is_some_and(|c| c.op == ClipboardOp::Cut);
        if !is_cut {
            return false;
        }
        self.clipboard.borrow_mut().take();
        self.sync_cut_row_styles();
        true
    }

    fn paste_into_dir(&self, dest_dir: &Path) {
        perform_paste(&self.clipboard, &self.list_view, &self.on_action, dest_dir);
    }

    #[cfg(test)]
    pub(crate) fn collapse_all(&self) {
        if let Some(tree_model) = self.tree_model.borrow().as_ref() {
            collapse_all_rows(tree_model);
        }
    }

    fn sync_cut_row_styles(&self) {
        sync_cut_row_styles_for(&self.list_view, &self.clipboard);
    }

    fn popup_item_popover(&self, entry: &ExplorerEntry, rect: &gdk::Rectangle, delete_armed: bool) {
        let trash_entry = self.trash_store.entry_for_path(&entry.path);
        let in_trash = trash_entry.is_some() || self.trash_store.is_inside_trash(&entry.path);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        let popover = self.item_popover.clone();
        let on_action = self.on_action.clone();
        let action_chosen = self.item_popover_action_chosen.clone();
        let add_button = |label: &str, action: ExplorerAction| -> gtk::Button {
            let claims_focus = matches!(
                action,
                ExplorerAction::OpenFiles(_)
                    | ExplorerAction::FindInFolder(_)
                    | ExplorerAction::NewFile { .. }
                    | ExplorerAction::NewFolder { .. }
                    | ExplorerAction::Rename { .. }
                    | ExplorerAction::CreateBaselines(_)
            );
            let btn = popover_action_button(label);
            let popover = popover.clone();
            let on_action = on_action.clone();
            let action_chosen = action_chosen.clone();
            let action = RefCell::new(Some(action));
            btn.connect_clicked(move |_| {
                if claims_focus {
                    action_chosen.set(true);
                }
                popover.popdown();
                if let Some(action) = action.borrow_mut().take() {
                    on_action(action);
                }
            });
            content.append(&btn);
            btn
        };

        if entry.is_dir {
            add_button(
                "Open in Terminal",
                ExplorerAction::OpenTerminal(entry.path.clone()),
            );
            add_button(
                "Find in Folder…",
                ExplorerAction::FindInFolder(entry.path.clone()),
            );
            if !in_trash {
                content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                add_button(
                    "New File…",
                    ExplorerAction::NewFile {
                        parent_dir: entry.path.clone(),
                    },
                );
                add_button(
                    "New Folder…",
                    ExplorerAction::NewFolder {
                        parent_dir: entry.path.clone(),
                    },
                );
            }
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        } else {
            add_button("Open", ExplorerAction::OpenFiles(vec![entry.path.clone()]));
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }

        if !in_trash {
            let cut_btn = popover_action_button("Cut");
            let popover = self.item_popover.clone();
            let clipboard = self.clipboard.clone();
            let list_view = self.list_view.clone();
            let entry = entry.clone();
            cut_btn.connect_clicked(move |_| {
                popover.popdown();
                *clipboard.borrow_mut() = Some(ExplorerClipboard {
                    op: ClipboardOp::Cut,
                    entries: vec![entry.clone()],
                });
                sync_cut_row_styles_for(&list_view, &clipboard);
            });
            content.append(&cut_btn);
        }
        {
            let copy_btn = popover_action_button("Copy");
            let popover = self.item_popover.clone();
            let clipboard = self.clipboard.clone();
            let list_view = self.list_view.clone();
            let entry = entry.clone();
            copy_btn.connect_clicked(move |_| {
                popover.popdown();
                *clipboard.borrow_mut() = Some(ExplorerClipboard {
                    op: ClipboardOp::Copy,
                    entries: vec![entry.clone()],
                });
                sync_cut_row_styles_for(&list_view, &clipboard);
            });
            content.append(&copy_btn);
        }
        if !in_trash && self.clipboard.borrow().is_some() {
            let paste_dir = if entry.is_dir {
                Some(entry.path.clone())
            } else {
                entry.path.parent().map(Path::to_path_buf)
            };
            if let Some(dest_dir) = paste_dir {
                let paste_btn = popover_action_button("Paste");
                let popover = self.item_popover.clone();
                let clipboard = self.clipboard.clone();
                let list_view = self.list_view.clone();
                let on_action = self.on_action.clone();
                paste_btn.connect_clicked(move |_| {
                    popover.popdown();
                    perform_paste(&clipboard, &list_view, &on_action, &dest_dir);
                });
                content.append(&paste_btn);
            }
        }

        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        if let Some(trash_item) = &trash_entry {
            let restore_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let restore_label = gtk::Label::new(Some("Restore"));
            restore_label.set_xalign(0.0);
            restore_label.set_hexpand(true);
            let restore_icon = gtk::Image::from_icon_name("edit-undo-symbolic");
            restore_box.append(&restore_label);
            restore_box.append(&restore_icon);

            let btn = gtk::Button::new();
            btn.set_child(Some(&restore_box));
            btn.add_css_class("flat");
            btn.add_css_class("explorer-item-action");
            btn.set_focus_on_click(false);
            btn.set_halign(gtk::Align::Fill);
            btn.set_hexpand(true);
            btn.set_sensitive(trash_item.original_path.is_some());
            {
                let popover = self.item_popover.clone();
                let on_action = self.on_action.clone();
                let trash_item = trash_item.clone();
                btn.connect_clicked(move |_| {
                    popover.popdown();
                    on_action(ExplorerAction::TrashRestoreEntries(vec![
                        trash_item.clone(),
                    ]));
                });
            }
            content.append(&btn);
        } else if !in_trash {
            add_button(
                "Rename or Move…",
                ExplorerAction::Rename {
                    path: entry.path.clone(),
                    is_dir: entry.is_dir,
                },
            );
            if entry.is_dir {
                add_button(
                    "Create Baselines…",
                    ExplorerAction::CreateBaselines(vec![entry.path.clone()]),
                );
            }
        }
        if trash_entry.is_some() || !in_trash {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        add_button(
            if entry.is_dir {
                "Copy folder name"
            } else {
                "Copy file name"
            },
            ExplorerAction::CopyName(entry.path.clone()),
        );
        add_button(
            "Copy full path",
            ExplorerAction::CopyFullPath(entry.path.clone()),
        );

        let mut focus_delete_btn = None;
        if !in_trash || trash_entry.is_some() {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

            let delete_text = if trash_entry.is_some() {
                "Delete Permanently"
            } else {
                "Move to Trash"
            };
            let delete_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let delete_label = gtk::Label::new(Some(delete_text));
            delete_label.set_xalign(0.0);
            delete_label.set_hexpand(true);
            let delete_icon = gtk::Image::from_icon_name("user-trash-symbolic");
            delete_box.append(&delete_label);
            delete_box.append(&delete_icon);

            let delete_btn = gtk::Button::new();
            delete_btn.set_child(Some(&delete_box));
            delete_btn.add_css_class("flat");
            delete_btn.add_css_class("explorer-item-action");
            delete_btn.set_halign(gtk::Align::Fill);
            delete_btn.set_hexpand(true);

            let armed = Rc::new(Cell::new(delete_armed));
            if delete_armed {
                delete_btn.add_css_class("error");
            }
            {
                let popover = self.item_popover.clone();
                let on_action = self.on_action.clone();
                let entry = entry.clone();
                let trash_item = trash_entry.clone();
                let armed = armed.clone();
                delete_btn.connect_clicked(move |btn| {
                    if armed.get() {
                        armed.set(false);
                        popover.popdown();
                        if let Some(trash_item) = trash_item.clone() {
                            on_action(ExplorerAction::TrashDeleteEntries(vec![trash_item]));
                        } else {
                            on_action(ExplorerAction::DeleteEntries(vec![entry.clone()]));
                        }
                    } else {
                        armed.set(true);
                        btn.add_css_class("error");
                    }
                });
            }
            content.append(&delete_btn);

            #[cfg(test)]
            {
                *self.last_delete_button.borrow_mut() = Some(delete_btn.clone());
            }
            if delete_armed {
                focus_delete_btn = Some(delete_btn);
            }
        } else {
            #[cfg(test)]
            {
                *self.last_delete_button.borrow_mut() = None;
            }
        }

        self.show_context_popover(&content, rect, focus_delete_btn);
    }

    fn popup_multi_item_popover(
        &self,
        entries: &[ExplorerEntry],
        rect: &gdk::Rectangle,
        delete_armed: bool,
    ) {
        let pruned = explorer::prune_nested_entries(entries);
        if pruned.is_empty() {
            return;
        }
        let all_files = entries.iter().all(|e| !e.is_dir);
        let any_in_trash = pruned
            .iter()
            .any(|e| self.trash_store.is_inside_trash(&e.path));
        let trash_entries: Vec<TrashEntry> = pruned
            .iter()
            .filter_map(|e| self.trash_store.entry_for_path(&e.path))
            .collect();
        let all_top_level_trash = any_in_trash && trash_entries.len() == pruned.len();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        if all_files {
            let open_btn = popover_action_button("Open");
            let popover = self.item_popover.clone();
            let on_action = self.on_action.clone();
            let action_chosen = self.item_popover_action_chosen.clone();
            let paths: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
            open_btn.connect_clicked(move |_| {
                action_chosen.set(true);
                popover.popdown();
                on_action(ExplorerAction::OpenFiles(paths.clone()));
            });
            content.append(&open_btn);
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }

        if !any_in_trash {
            let cut_btn = popover_action_button("Cut");
            let popover = self.item_popover.clone();
            let clipboard = self.clipboard.clone();
            let list_view = self.list_view.clone();
            let cut_entries = pruned.clone();
            cut_btn.connect_clicked(move |_| {
                popover.popdown();
                *clipboard.borrow_mut() = Some(ExplorerClipboard {
                    op: ClipboardOp::Cut,
                    entries: cut_entries.clone(),
                });
                sync_cut_row_styles_for(&list_view, &clipboard);
            });
            content.append(&cut_btn);
        }
        {
            let copy_btn = popover_action_button("Copy");
            let popover = self.item_popover.clone();
            let clipboard = self.clipboard.clone();
            let list_view = self.list_view.clone();
            let copy_entries = pruned.clone();
            copy_btn.connect_clicked(move |_| {
                popover.popdown();
                *clipboard.borrow_mut() = Some(ExplorerClipboard {
                    op: ClipboardOp::Copy,
                    entries: copy_entries.clone(),
                });
                sync_cut_row_styles_for(&list_view, &clipboard);
            });
            content.append(&copy_btn);
        }

        if !any_in_trash {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let create_btn = popover_action_button("Create Baselines…");
            let popover = self.item_popover.clone();
            let on_action = self.on_action.clone();
            let action_chosen = self.item_popover_action_chosen.clone();
            let paths: Vec<PathBuf> = pruned.iter().map(|e| e.path.clone()).collect();
            create_btn.connect_clicked(move |_| {
                action_chosen.set(true);
                popover.popdown();
                on_action(ExplorerAction::CreateBaselines(paths.clone()));
            });
            content.append(&create_btn);
        }

        if all_top_level_trash {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let restore_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let restore_label = gtk::Label::new(Some("Restore"));
            restore_label.set_xalign(0.0);
            restore_label.set_hexpand(true);
            let restore_icon = gtk::Image::from_icon_name("edit-undo-symbolic");
            restore_box.append(&restore_label);
            restore_box.append(&restore_icon);

            let btn = gtk::Button::new();
            btn.set_child(Some(&restore_box));
            btn.add_css_class("flat");
            btn.add_css_class("explorer-item-action");
            btn.set_focus_on_click(false);
            btn.set_halign(gtk::Align::Fill);
            btn.set_hexpand(true);
            let restorable: Vec<TrashEntry> = trash_entries
                .iter()
                .filter(|t| t.original_path.is_some())
                .cloned()
                .collect();
            btn.set_sensitive(!restorable.is_empty());
            {
                let popover = self.item_popover.clone();
                let on_action = self.on_action.clone();
                btn.connect_clicked(move |_| {
                    popover.popdown();
                    on_action(ExplorerAction::TrashRestoreEntries(restorable.clone()));
                });
            }
            content.append(&btn);
        }

        let mut focus_delete_btn = None;
        if !any_in_trash || all_top_level_trash {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

            let delete_text = if all_top_level_trash {
                format!("Delete Permanently ({})", trash_entries.len())
            } else {
                format!("Move to Trash ({})", pruned.len())
            };
            let delete_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let delete_label = gtk::Label::new(Some(&delete_text));
            delete_label.set_xalign(0.0);
            delete_label.set_hexpand(true);
            let delete_icon = gtk::Image::from_icon_name("user-trash-symbolic");
            delete_box.append(&delete_label);
            delete_box.append(&delete_icon);

            let delete_btn = gtk::Button::new();
            delete_btn.set_child(Some(&delete_box));
            delete_btn.add_css_class("flat");
            delete_btn.add_css_class("explorer-item-action");
            delete_btn.set_halign(gtk::Align::Fill);
            delete_btn.set_hexpand(true);

            let armed = Rc::new(Cell::new(delete_armed));
            if delete_armed {
                delete_btn.add_css_class("error");
            }
            {
                let popover = self.item_popover.clone();
                let on_action = self.on_action.clone();
                let delete_entries = pruned.clone();
                let trash_items = if all_top_level_trash {
                    Some(trash_entries)
                } else {
                    None
                };
                let armed = armed.clone();
                delete_btn.connect_clicked(move |btn| {
                    if armed.get() {
                        armed.set(false);
                        popover.popdown();
                        if let Some(trash_items) = trash_items.clone() {
                            on_action(ExplorerAction::TrashDeleteEntries(trash_items));
                        } else {
                            on_action(ExplorerAction::DeleteEntries(delete_entries.clone()));
                        }
                    } else {
                        armed.set(true);
                        btn.add_css_class("error");
                    }
                });
            }
            content.append(&delete_btn);

            #[cfg(test)]
            {
                *self.last_delete_button.borrow_mut() = Some(delete_btn.clone());
            }
            if delete_armed {
                focus_delete_btn = Some(delete_btn);
            }
        } else {
            #[cfg(test)]
            {
                *self.last_delete_button.borrow_mut() = None;
            }
        }

        self.show_context_popover(&content, rect, focus_delete_btn);
    }

    fn popup_empty_popover(&self, root: &Path, rect: &gdk::Rectangle) -> bool {
        let in_trash = self.trash_store.is_inside_trash(root);
        let has_expanded = !self.expanded_directories().is_empty();
        if in_trash && !has_expanded {
            return false;
        }

        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        let popover = self.item_popover.clone();
        let on_action = self.on_action.clone();
        let action_chosen = self.item_popover_action_chosen.clone();
        let add_button = |label: &str, action: ExplorerAction| {
            let btn = popover_action_button(label);
            let popover = popover.clone();
            let on_action = on_action.clone();
            let action_chosen = action_chosen.clone();
            let action = RefCell::new(Some(action));
            btn.connect_clicked(move |_| {
                action_chosen.set(true);
                popover.popdown();
                if let Some(action) = action.borrow_mut().take() {
                    on_action(action);
                }
            });
            content.append(&btn);
        };

        if !in_trash {
            add_button(
                "New File…",
                ExplorerAction::NewFile {
                    parent_dir: root.to_path_buf(),
                },
            );
            add_button(
                "New Folder…",
                ExplorerAction::NewFolder {
                    parent_dir: root.to_path_buf(),
                },
            );

            if self.clipboard.borrow().is_some() {
                let paste_btn = popover_action_button("Paste");
                let popover = self.item_popover.clone();
                let clipboard = self.clipboard.clone();
                let list_view = self.list_view.clone();
                let on_action = self.on_action.clone();
                let dest_dir = root.to_path_buf();
                paste_btn.connect_clicked(move |_| {
                    popover.popdown();
                    perform_paste(&clipboard, &list_view, &on_action, &dest_dir);
                });
                content.append(&paste_btn);
            }
        }

        if has_expanded {
            if !in_trash {
                content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            let collapse_btn = popover_action_button("Collapse All");
            let popover = self.item_popover.clone();
            let tree_model = self.tree_model.borrow().clone();
            collapse_btn.connect_clicked(move |_| {
                popover.popdown();
                if let Some(tree_model) = &tree_model {
                    collapse_all_rows(tree_model);
                }
            });
            content.append(&collapse_btn);
        }

        #[cfg(test)]
        {
            *self.last_delete_button.borrow_mut() = None;
        }

        self.show_context_popover(&content, rect, None);
        true
    }

    fn show_context_popover(
        &self,
        content: &gtk::Box,
        rect: &gdk::Rectangle,
        initial_action: Option<gtk::Button>,
    ) {
        let max_height = crate::ui::popover_max_list_height(&self.root, 24);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(max_height)
            .child(content)
            .build();
        self.item_popover_action_chosen.set(false);
        self.item_popover.set_child(Some(&scroller));
        let (rx, ry) = self
            .scroller
            .compute_point(
                &self.root,
                &gtk::graphene::Point::new(rect.x() as f32, rect.y() as f32),
            )
            .map(|p| (p.x().round() as i32, p.y().round() as i32))
            .unwrap_or((rect.x(), rect.y()));
        self.item_popover.set_pointing_to(Some(&gdk::Rectangle::new(
            rx,
            ry,
            rect.width(),
            rect.height(),
        )));
        let initial_widget = initial_action.map(|button| button.upcast::<gtk::Widget>());
        crate::ui::popup_menu_popover(&self.item_popover, initial_widget.as_ref());
    }

    #[cfg(test)]
    pub(crate) fn tree_model(&self) -> Option<gtk::TreeListModel> {
        self.tree_model.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn selection_model(&self) -> Option<gtk::MultiSelection> {
        self.selection.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn open_context_popover_at_for_test(&self, x: f64, y: f64) -> bool {
        self.open_context_popover_at(x, y)
    }

    #[cfg(test)]
    pub(crate) fn last_delete_button_for_test(&self) -> Option<gtk::Button> {
        self.last_delete_button.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn row_bounds_for_test(&self, pos: u32) -> Option<gdk::Rectangle> {
        row_bounds_in_scroller(&self.list_view, &self.scroller, pos)
    }

    #[cfg(test)]
    pub(crate) fn scroller_size_for_test(&self) -> (i32, i32) {
        (self.scroller.width(), self.scroller.height())
    }

    #[cfg(test)]
    pub(crate) fn activate_for_test(&self, pos: u32) {
        self.activate_row(pos);
    }

    #[cfg(test)]
    pub(crate) fn poll_changes_for_test(&self) {
        self.poll_changes();
    }

    #[cfg(test)]
    pub(crate) fn diff_refresh_pending(&self) -> bool {
        self.diff_refresh.running.get()
    }

    #[cfg(test)]
    pub(crate) fn diffs_text(&self) -> String {
        if self.diffs_count_label.is_visible() {
            format!(
                "{} {}",
                self.diffs_symbol.text(),
                self.diffs_count_label.text()
            )
        } else {
            self.diffs_symbol.text().to_string()
        }
    }

    #[cfg(test)]
    pub(crate) fn diffs_is_dirty(&self) -> bool {
        self.diffs_symbol.has_css_class("diffs-dirty")
    }

    #[cfg(test)]
    pub(crate) fn folder_button_text(&self) -> String {
        self.folder_label.text().to_string()
    }
}

enum RowHit {
    Row(gtk::TreeListRow),
    Empty,
    Ignore,
}

fn row_at_point(scroller: &gtk::ScrolledWindow, x: f64, y: f64) -> RowHit {
    let mut current = scroller.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(widget) = current {
        if widget.is::<gtk::Scrollbar>() {
            return RowHit::Ignore;
        }
        if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>() {
            return match expander.list_row() {
                Some(row) => RowHit::Row(row),
                None => RowHit::Empty,
            };
        }
        if widget.css_name() == "row"
            && let Some(expander) = widget
                .first_child()
                .and_then(|child| child.downcast::<gtk::TreeExpander>().ok())
            && let Some(row) = expander.list_row()
        {
            return RowHit::Row(row);
        }
        if widget == *scroller {
            break;
        }
        current = widget.parent();
    }
    RowHit::Empty
}

fn entry_from_tree_row(tree_row: &gtk::TreeListRow) -> Option<ExplorerEntry> {
    let boxed = tree_row
        .item()
        .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())?;
    let entry = boxed.borrow::<ExplorerEntry>().clone();
    Some(entry)
}

fn row_bounds_in_scroller(
    list_view: &gtk::ListView,
    scroller: &gtk::ScrolledWindow,
    pos: u32,
) -> Option<gdk::Rectangle> {
    let mut stack = vec![list_view.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = stack.pop() {
        if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>()
            && expander.list_row().is_some_and(|row| row.position() == pos)
        {
            let bounds = widget.compute_bounds(scroller)?;
            return Some(gdk::Rectangle::new(
                bounds.x() as i32,
                bounds.y() as i32,
                bounds.width().max(1.0) as i32,
                bounds.height().max(1.0) as i32,
            ));
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            stack.push(next);
        }
    }
    None
}

fn popover_action_button(text: &str) -> gtk::Button {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    let button = gtk::Button::new();
    button.set_child(Some(&label));
    button.add_css_class("flat");
    button.add_css_class("explorer-item-action");
    button.set_focus_on_click(false);
    button.set_halign(gtk::Align::Fill);
    button.set_hexpand(true);
    button
}

fn store_from_entries(entries: Vec<ExplorerEntry>) -> gio::ListStore {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let items: Vec<glib::BoxedAnyObject> =
        entries.into_iter().map(glib::BoxedAnyObject::new).collect();
    store.extend_from_slice(&items);
    store
}

fn collapse_all_rows(tree_model: &gtk::TreeListModel) {
    let mut pos = 0;
    while pos < tree_model.n_items() {
        if let Some(row) = tree_model.row(pos)
            && row.is_expanded()
        {
            row.set_expanded(false);
        }
        pos += 1;
    }
}

fn selected_entries_from(
    tree_model: &gtk::TreeListModel,
    selection: &gtk::MultiSelection,
) -> Vec<(u32, ExplorerEntry)> {
    let bitset = selection.selection();
    let Some((iter, first)) = gtk::BitsetIter::init_first(&bitset) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut push_pos = |pos: u32| {
        if let Some(row) = tree_model.row(pos)
            && let Some(entry) = entry_from_tree_row(&row)
        {
            out.push((pos, entry));
        }
    };
    push_pos(first);
    for pos in iter {
        push_pos(pos);
    }
    out
}

fn row_icon_name(is_dir: bool, multi_selected: bool) -> &'static str {
    if multi_selected {
        "selection-mode-symbolic"
    } else if is_dir {
        "folder-symbolic"
    } else {
        "text-x-generic-symbolic"
    }
}

fn apply_ctrl_click(
    selection: &gtk::MultiSelection,
    check_mode: &Cell<bool>,
    list_view: &gtk::ListView,
    pos: u32,
) {
    let count = selection.selection().size();
    let is_selected = selection.is_selected(pos);
    if count == 1 && is_selected {
        // Sole selected item: clear checkmark mode if active, otherwise no-op
        // so the row stays selected without a checkmark.
        check_mode.set(false);
    } else if is_selected {
        selection.unselect_item(pos);
        if selection.selection().size() == 0 {
            check_mode.set(false);
        }
    } else {
        selection.select_item(pos, false);
        if selection.selection().size() >= 2 {
            check_mode.set(true);
        }
    }
    sync_selection_icons_for(list_view, selection, check_mode.get());
}

fn apply_shift_click(
    selection: &gtk::MultiSelection,
    check_mode: &Cell<bool>,
    selection_anchor: &Cell<Option<u32>>,
    list_view: &gtk::ListView,
    pos: u32,
    ctrl: bool,
) {
    let anchor = selection_anchor.get().unwrap_or_else(|| {
        selection_anchor.set(Some(pos));
        pos
    });
    let (start, end) = if anchor <= pos {
        (anchor, pos)
    } else {
        (pos, anchor)
    };
    let n_items = end - start + 1;
    selection.select_range(start, n_items, !ctrl);
    if selection.selection().size() >= 2 {
        check_mode.set(true);
    }
    sync_selection_icons_for(list_view, selection, check_mode.get());
}

fn focus_list_row(list_view: &gtk::ListView, pos: u32) {
    if list_view.model().is_some_and(|m| pos < m.n_items()) {
        list_view.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
    }
    list_view.grab_focus();
}

fn apply_icon_click(
    selection: &gtk::MultiSelection,
    check_mode: &Cell<bool>,
    list_view: &gtk::ListView,
    pos: u32,
    ctrl: bool,
) {
    if ctrl {
        apply_ctrl_click(selection, check_mode, list_view, pos);
        return;
    }
    if !check_mode.get() {
        // Scenarios A, B & C: clicking an icon outside checkmark mode selects
        // only that item and enters checkmark mode.
        check_mode.set(true);
        selection.select_item(pos, true);
    } else if selection.is_selected(pos) {
        selection.unselect_item(pos);
        if selection.selection().size() == 0 {
            check_mode.set(false);
        }
    } else {
        selection.select_item(pos, false);
    }
    sync_selection_icons_for(list_view, selection, check_mode.get());
}

fn sync_selection_icons_for(
    list_view: &gtk::ListView,
    selection: &gtk::MultiSelection,
    check_mode: bool,
) {
    let show_check = check_mode || selection.selection().size() >= 2;
    if show_check {
        list_view.add_css_class("explorer-check-mode");
    } else {
        list_view.remove_css_class("explorer-check-mode");
    }
    let mut stack = vec![list_view.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = stack.pop() {
        if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>()
            && let Some(row) = expander.list_row()
            && let Some(entry) = entry_from_tree_row(&row)
            && let Some(icon) = expander
                .child()
                .and_then(|w| w.first_child())
                .and_then(|w| w.downcast::<gtk::Image>().ok())
        {
            let checked = show_check && selection.is_selected(row.position());
            icon.set_icon_name(Some(row_icon_name(entry.is_dir, checked)));
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            stack.push(next);
        }
    }
}

fn sync_cut_row_styles_for(
    list_view: &gtk::ListView,
    clipboard: &RefCell<Option<ExplorerClipboard>>,
) {
    let cut_paths: HashSet<PathBuf> = clipboard
        .borrow()
        .as_ref()
        .filter(|c| c.op == ClipboardOp::Cut)
        .map(|c| c.entries.iter().map(|e| e.path.clone()).collect())
        .unwrap_or_default();
    let mut stack = vec![list_view.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = stack.pop() {
        if let Some(expander) = widget.downcast_ref::<gtk::TreeExpander>() {
            let matches = !cut_paths.is_empty()
                && expander
                    .list_row()
                    .and_then(|row| entry_from_tree_row(&row))
                    .is_some_and(|entry| cut_paths.contains(&entry.path));
            if matches {
                expander.add_css_class("explorer-cut-row");
            } else {
                expander.remove_css_class("explorer-cut-row");
            }
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            stack.push(next);
        }
    }
}

fn perform_paste(
    clipboard: &RefCell<Option<ExplorerClipboard>>,
    list_view: &gtk::ListView,
    on_action: &Rc<dyn Fn(ExplorerAction)>,
    dest_dir: &Path,
) {
    let item = {
        let mut slot = clipboard.borrow_mut();
        match slot.as_ref() {
            Some(clip) if clip.op == ClipboardOp::Cut => slot.take(),
            Some(clip) => Some(clip.clone()),
            None => None,
        }
    };
    sync_cut_row_styles_for(list_view, clipboard);
    let Some(clip) = item else {
        return;
    };
    if clip.entries.is_empty() {
        return;
    }
    match clip.op {
        ClipboardOp::Cut => on_action(ExplorerAction::MoveEntries {
            entries: clip.entries,
            dest_dir: dest_dir.to_path_buf(),
        }),
        ClipboardOp::Copy => on_action(ExplorerAction::CopyEntries {
            sources: clip.entries.into_iter().map(|e| e.path).collect(),
            dest_dir: dest_dir.to_path_buf(),
        }),
    }
}

fn build_row_factory(
    selection: Rc<RefCell<Option<gtk::MultiSelection>>>,
    check_mode: Rc<Cell<bool>>,
    selection_anchor: Rc<Cell<Option<u32>>>,
    clipboard: Rc<RefCell<Option<ExplorerClipboard>>>,
    active_file_path: Rc<RefCell<Option<PathBuf>>>,
    trash_store: TrashStore,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let selection_for_bind = selection.clone();
    let check_mode_for_bind = check_mode.clone();
    factory.connect_setup(move |_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let expander = gtk::TreeExpander::new();
        expander.set_indent_for_icon(false);
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let icon = gtk::Image::new();
        icon.set_cursor_from_name(Some("pointer"));
        {
            let icon_click = gtk::GestureClick::new();
            icon_click.set_button(gdk::BUTTON_PRIMARY);
            icon_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let expander_ref = expander.downgrade();
            let selection = selection.clone();
            let check_mode = check_mode.clone();
            let selection_anchor = selection_anchor.clone();
            icon_click.connect_pressed(move |gesture, n_press, _, _| {
                if n_press != 1 {
                    return;
                }
                let state = gesture.current_event_state();
                let Some(expander) = expander_ref.upgrade() else {
                    return;
                };
                let Some(tree_row) = expander.list_row() else {
                    return;
                };
                let Some(list_view) = expander
                    .ancestor(gtk::ListView::static_type())
                    .and_then(|w| w.downcast::<gtk::ListView>().ok())
                else {
                    return;
                };
                let pos = tree_row.position();
                if let Some(sel) = selection.borrow().as_ref() {
                    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                    if state.contains(gdk::ModifierType::SHIFT_MASK) {
                        apply_shift_click(
                            sel,
                            &check_mode,
                            &selection_anchor,
                            &list_view,
                            pos,
                            ctrl,
                        );
                    } else {
                        apply_icon_click(sel, &check_mode, &list_view, pos, ctrl);
                        selection_anchor.set(Some(pos));
                    }
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    focus_list_row(&list_view, pos);
                }
            });
            icon.add_controller(icon_click);
        }
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        {
            let label_click = gtk::GestureClick::new();
            label_click.set_button(gdk::BUTTON_PRIMARY);
            label_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let expander_ref = expander.downgrade();
            let selection = selection.clone();
            let check_mode = check_mode.clone();
            let selection_anchor = selection_anchor.clone();
            label_click.connect_pressed(move |gesture, n_press, _, _| {
                if n_press != 1 {
                    return;
                }
                let state = gesture.current_event_state();
                let Some(expander) = expander_ref.upgrade() else {
                    return;
                };
                let Some(tree_row) = expander.list_row() else {
                    return;
                };
                let Some(list_view) = expander
                    .ancestor(gtk::ListView::static_type())
                    .and_then(|w| w.downcast::<gtk::ListView>().ok())
                else {
                    return;
                };
                let pos = tree_row.position();
                let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                if state.contains(gdk::ModifierType::SHIFT_MASK) {
                    if let Some(sel) = selection.borrow().as_ref() {
                        apply_shift_click(
                            sel,
                            &check_mode,
                            &selection_anchor,
                            &list_view,
                            pos,
                            ctrl,
                        );
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        focus_list_row(&list_view, pos);
                    }
                } else if ctrl {
                    if let Some(sel) = selection.borrow().as_ref() {
                        apply_ctrl_click(sel, &check_mode, &list_view, pos);
                        selection_anchor.set(Some(pos));
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        focus_list_row(&list_view, pos);
                    }
                } else {
                    selection_anchor.set(Some(pos));
                    if check_mode.replace(false)
                        && let Some(sel) = selection.borrow().as_ref()
                    {
                        sync_selection_icons_for(&list_view, sel, false);
                    }
                }
            });
            label.add_controller(label_click);
        }
        row_box.append(&icon);
        row_box.append(&label);
        expander.set_child(Some(&row_box));
        {
            let chevron_click = gtk::GestureClick::new();
            chevron_click.set_button(gdk::BUTTON_PRIMARY);
            chevron_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let expander_ref = expander.downgrade();
            let row_box_ref = row_box.downgrade();
            let selection = selection.clone();
            let check_mode = check_mode.clone();
            let selection_anchor = selection_anchor.clone();
            chevron_click.connect_pressed(move |gesture, n_press, x, y| {
                if n_press != 1 {
                    return;
                }
                let (Some(expander), Some(row_box)) =
                    (expander_ref.upgrade(), row_box_ref.upgrade())
                else {
                    return;
                };
                if let Some(picked) = expander.pick(x, y, gtk::PickFlags::DEFAULT)
                    && (&picked == row_box.upcast_ref::<gtk::Widget>()
                        || picked.is_ancestor(&row_box))
                {
                    return;
                }
                let Some(tree_row) = expander.list_row() else {
                    return;
                };
                if !tree_row.is_expandable() {
                    return;
                }
                let Some(list_view) = expander
                    .ancestor(gtk::ListView::static_type())
                    .and_then(|w| w.downcast::<gtk::ListView>().ok())
                else {
                    return;
                };
                let pos = tree_row.position();
                tree_row.set_expanded(!tree_row.is_expanded());
                if let Some(sel) = selection.borrow().as_ref()
                    && !sel.is_selected(pos)
                {
                    check_mode.set(false);
                    sel.select_item(pos, true);
                    sync_selection_icons_for(&list_view, sel, false);
                }
                selection_anchor.set(Some(pos));
                gesture.set_state(gtk::EventSequenceState::Claimed);
                focus_list_row(&list_view, pos);
            });
            expander.add_controller(chevron_click);
        }

        list_item.set_child(Some(&expander));
    });
    factory.connect_bind(move |_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(expander) = list_item
            .child()
            .and_then(|w| w.downcast::<gtk::TreeExpander>().ok())
        else {
            return;
        };
        let Some(tree_row) = list_item
            .item()
            .and_then(|o| o.downcast::<gtk::TreeListRow>().ok())
        else {
            return;
        };
        expander.set_list_row(Some(&tree_row));

        let Some(row_box) = expander.child().and_then(|w| w.downcast::<gtk::Box>().ok()) else {
            return;
        };
        let Some(icon) = row_box
            .first_child()
            .and_then(|w| w.downcast::<gtk::Image>().ok())
        else {
            return;
        };
        let Some(label) = icon
            .next_sibling()
            .and_then(|w| w.downcast::<gtk::Label>().ok())
        else {
            return;
        };
        if let Some(boxed) = tree_row
            .item()
            .and_then(|o| o.downcast::<glib::BoxedAnyObject>().ok())
        {
            let entry = boxed.borrow::<ExplorerEntry>();
            let checked = selection_for_bind.borrow().as_ref().is_some_and(|sel| {
                (check_mode_for_bind.get() || sel.selection().size() >= 2)
                    && sel.is_selected(tree_row.position())
            });
            icon.set_icon_name(Some(row_icon_name(entry.is_dir, checked)));
            label.set_text(&entry.name);
            let is_cut = clipboard.borrow().as_ref().is_some_and(|c| {
                c.op == ClipboardOp::Cut && c.entries.iter().any(|e| e.path == entry.path)
            });
            if is_cut {
                expander.add_css_class("explorer-cut-row");
            } else {
                expander.remove_css_class("explorer-cut-row");
            }
            let is_active = active_file_path.borrow().as_deref().is_some_and(|target| {
                let entry_canon = entry
                    .path
                    .canonicalize()
                    .unwrap_or_else(|_| entry.path.clone());
                entry_canon == target
            });
            if is_active {
                expander.add_css_class("explorer-active-file");
            } else {
                expander.remove_css_class("explorer-active-file");
            }
            if trash_store.is_inside_trash(&entry.path) {
                row_box.add_css_class("explorer-trashed-row");
            } else {
                row_box.remove_css_class("explorer-trashed-row");
            }
        }
    });
    factory.connect_unbind(|_, list_item| {
        if let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>()
            && let Some(expander) = list_item
                .child()
                .and_then(|w| w.downcast::<gtk::TreeExpander>().ok())
        {
            expander.remove_css_class("explorer-cut-row");
            expander.remove_css_class("explorer-active-file");
            if let Some(row_box) = expander.child() {
                row_box.remove_css_class("explorer-trashed-row");
            }
            expander.set_list_row(None);
        }
    });
    factory
}

fn build_folder_location_row(
    base_dir: PathBuf,
    browse_tooltip: Option<&str>,
    on_select: impl Fn(&Path) + 'static,
    on_browse: impl Fn(&gtk::Button) + 'static,
) -> gtk::Box {
    let location_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let path_entry = gtk::Entry::new();
    path_entry.set_placeholder_text(Some("Enter a path"));
    path_entry.set_width_chars(24);
    path_entry.set_hexpand(true);
    {
        let flash_gen = Rc::new(Cell::new(0u64));
        path_entry.connect_activate(move |entry| {
            let text = entry.text();
            let home = glib::home_dir();
            if let Some(target) = explorer::resolve_folder_input(text.as_str(), &base_dir, &home) {
                on_select(&target);
            } else {
                entry.add_css_class("based-open-location-error");
                let generation = flash_gen.get().wrapping_add(1);
                flash_gen.set(generation);
                let entry_weak = entry.downgrade();
                let flash_ref = flash_gen.clone();
                glib::timeout_add_local_once(Duration::from_secs(1), move || {
                    if flash_ref.get() == generation
                        && let Some(entry) = entry_weak.upgrade()
                    {
                        entry.remove_css_class("based-open-location-error");
                    }
                });
            }
        });
    }
    let browse_button = gtk::Button::with_label("Browse…");
    browse_button.add_css_class("flat");
    browse_button.add_css_class("explorer-other-folder-button");
    browse_button.add_css_class("based-browse-button");
    if let Some(tooltip) = browse_tooltip {
        browse_button.set_tooltip_text(Some(tooltip));
    }
    browse_button.connect_clicked(on_browse);
    location_row.append(&path_entry);
    location_row.append(&browse_button);
    location_row
}

struct SearchRowData {
    entry: FileIndexEntry,
    modified_text: Option<String>,
}

struct SearchSizeGroups {
    name: gtk::SizeGroup,
    location: gtk::SizeGroup,
    size: gtk::SizeGroup,
    modified: gtk::SizeGroup,
}

struct TrashSizeGroups {
    item: gtk::SizeGroup,
    location: gtk::SizeGroup,
    deleted: gtk::SizeGroup,
    actions: gtk::SizeGroup,
}

fn update_sort_header_labels<T: PartialEq>(
    headers: &[(T, &str, gtk::Label)],
    sort_col: T,
    sort_dir: SortDirection,
) {
    let arrow = match sort_dir {
        SortDirection::Ascending => "▲",
        SortDirection::Descending => "▼",
    };
    for (column, title, label) in headers {
        if *column == sort_col {
            label.set_text(&format!("{title} {arrow}"));
            label.remove_css_class("dim-label");
        } else {
            label.set_text(title);
            label.add_css_class("dim-label");
        }
    }
}

struct SearchPopoverState {
    content: gtk::Box,
    breadcrumbs_box: adw::WrapBox,
    sync_button: gtk::Button,
    scroller: gtk::ScrolledWindow,
    list: gtk::Box,
    filter_entry: gtk::Entry,
    count_label: gtk::Label,
    size_groups: SearchSizeGroups,
    browse_dir: RefCell<PathBuf>,
    indexed_rows: RefCell<Vec<SearchRowData>>,
    truncated: Cell<bool>,
    filter_query: RefCell<String>,
    first_match: RefCell<Option<(PathBuf, bool)>>,
    min_width_floor: Cell<i32>,
    min_height_floor: Cell<i32>,
}

fn ratchet_search_popover(state: &SearchPopoverState) {
    crate::ui::ratchet_min_width(&state.content, &state.min_width_floor);
    crate::ui::ratchet_min_height(&state.content, &state.min_height_floor);
}

fn populate_breadcrumbs_box(
    breadcrumbs_box: &adw::WrapBox,
    dir: &Path,
    on_action: &Rc<dyn Fn(ExplorerAction)>,
    on_select: impl Fn(&Path) + 'static,
) {
    while let Some(child) = breadcrumbs_box.first_child() {
        breadcrumbs_box.remove(&child);
    }
    let on_select: Rc<dyn Fn(&Path)> = Rc::new(on_select);
    let segments = explorer::path_breadcrumbs(dir);
    let last_index = segments.len().saturating_sub(1);
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 && segments[index - 1].label != "/" {
            let sep = gtk::Label::new(Some("/"));
            sep.add_css_class("dim-label");
            sep.add_css_class("explorer-breadcrumb-sep");
            breadcrumbs_box.append(&sep);
        }
        if index < last_index {
            let button = gtk::Button::with_label(&segment.label);
            button.add_css_class("flat");
            button.add_css_class("explorer-breadcrumb-button");
            button.set_focus_on_click(false);
            let on_select = on_select.clone();
            let target = segment.path.clone();
            button.connect_clicked(move |_| {
                on_select(&target);
            });
            {
                let on_action = on_action.clone();
                let copy_path = segment.path.clone();
                crate::ui::attach_right_click_copy_full_path(
                    &button,
                    segment.path.clone(),
                    move || {
                        on_action(ExplorerAction::CopyFullPathWithToast(copy_path.clone()));
                    },
                );
            }
            breadcrumbs_box.append(&button);
        } else {
            let current = gtk::Label::new(Some(&segment.label));
            current.add_css_class("explorer-breadcrumb-current");
            {
                let on_action = on_action.clone();
                let copy_path = segment.path.clone();
                crate::ui::attach_right_click_copy_full_path(
                    &current,
                    segment.path.clone(),
                    move || {
                        on_action(ExplorerAction::CopyFullPathWithToast(copy_path.clone()));
                    },
                );
            }
            breadcrumbs_box.append(&current);
        }
    }
}

fn update_search_sync_button(panel: &ExplorerPanel, state: &SearchPopoverState) {
    let dir = state.browse_dir.borrow();
    let in_sync = panel
        .root_folder
        .borrow()
        .as_deref()
        .is_some_and(|root| root == dir.as_path());
    state.sync_button.set_sensitive(!in_sync);
}

fn reload_search_popover(panel: &Rc<ExplorerPanel>, state: &Rc<SearchPopoverState>) {
    let dir = state.browse_dir.borrow().clone();
    {
        let weak = Rc::downgrade(panel);
        let state_ref = state.clone();
        populate_breadcrumbs_box(
            &state.breadcrumbs_box,
            &dir,
            &panel.on_action,
            move |target| {
                if let Some(this) = weak.upgrade() {
                    navigate_search_popover(&this, &state_ref, target);
                }
            },
        );
    }
    update_search_sync_button(panel, state);

    let listing =
        explorer::list_folder_index(&dir, panel.show_hidden.get(), panel.search_recursive.get())
            .unwrap_or(RecursiveListing {
                entries: Vec::new(),
                truncated: false,
            });
    state.truncated.set(listing.truncated);
    *state.indexed_rows.borrow_mut() = listing
        .entries
        .into_iter()
        .map(|entry| {
            let modified_text = entry.modified.and_then(crate::ui::format_local_time);
            SearchRowData {
                entry,
                modified_text,
            }
        })
        .collect();

    populate_search_rows(panel, state);
}

fn navigate_search_popover(panel: &Rc<ExplorerPanel>, state: &Rc<SearchPopoverState>, dir: &Path) {
    ratchet_search_popover(state);
    *state.browse_dir.borrow_mut() = dir.to_path_buf();
    *state.filter_query.borrow_mut() = String::new();
    if !state.filter_entry.text().is_empty() {
        // Clearing triggers `connect_changed`; set_text first, then reload so
        // the new directory is rendered with an empty filter.
        state.filter_entry.set_text("");
    }
    reload_search_popover(panel, state);
    state.scroller.vadjustment().set_value(0.0);
    state.filter_entry.grab_focus();
}

fn populate_search_rows(panel: &Rc<ExplorerPanel>, state: &Rc<SearchPopoverState>) {
    let list = &state.list;
    let size_groups = &state.size_groups;
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    *state.first_match.borrow_mut() = None;

    let filter = state.filter_query.borrow().clone();
    let browse_dir = state.browse_dir.borrow().clone();
    let truncated = state.truncated.get();

    // Pinned parent-folder row (`..`) whenever not at filesystem root.
    if let Some(parent) = browse_dir.parent().map(Path::to_path_buf)
        && (filter.is_empty() || "..".contains(&filter.to_lowercase()))
    {
        if !filter.is_empty() {
            *state.first_match.borrow_mut() = Some((parent.clone(), true));
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);

        let item_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        item_box.append(&gtk::Image::from_icon_name("folder-symbolic"));
        let name_label = gtk::Label::new(Some(".."));
        name_label.set_xalign(0.0);
        item_box.append(&name_label);

        let open_btn = gtk::Button::new();
        open_btn.set_child(Some(&item_box));
        open_btn.add_css_class("flat");
        open_btn.add_css_class("explorer-diff-item");
        open_btn.set_focus_on_click(false);
        open_btn.set_halign(gtk::Align::Fill);
        open_btn.set_tooltip_text(Some(&parent.display().to_string()));
        {
            let weak = Rc::downgrade(panel);
            let state = state.clone();
            let target = parent.clone();
            open_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    navigate_search_popover(&this, &state, &target);
                }
            });
        }
        {
            let on_action = panel.on_action.clone();
            let copy_path = parent.clone();
            crate::ui::attach_right_click_copy_full_path(&open_btn, parent, move || {
                on_action(ExplorerAction::CopyFullPathWithToast(copy_path.clone()));
            });
        }
        size_groups.name.add_widget(&open_btn);
        row.append(&open_btn);

        let loc_label = gtk::Label::new(Some("."));
        loc_label.set_xalign(0.0);
        loc_label.set_hexpand(true);
        loc_label.set_margin_start(6);
        loc_label.add_css_class("dim-label");
        loc_label.set_valign(gtk::Align::Center);
        size_groups.location.add_widget(&loc_label);
        row.append(&loc_label);

        let size_label = gtk::Label::new(Some("—"));
        size_label.set_xalign(1.0);
        size_label.add_css_class("dim-label");
        size_label.add_css_class("caption");
        size_label.add_css_class("explorer-trash-date");
        size_label.set_valign(gtk::Align::Center);
        size_groups.size.add_widget(&size_label);
        row.append(&size_label);

        let date_label = gtk::Label::new(Some("—"));
        date_label.set_xalign(0.0);
        date_label.add_css_class("dim-label");
        date_label.add_css_class("caption");
        date_label.add_css_class("explorer-trash-date");
        date_label.set_valign(gtk::Align::Center);
        size_groups.modified.add_widget(&date_label);
        row.append(&date_label);

        list.append(&row);
    }

    let (sort_col, sort_dir) = panel.search_sort.get();
    {
        let mut rows = state.indexed_rows.borrow_mut();
        let mut entries: Vec<FileIndexEntry> = rows.iter().map(|r| r.entry.clone()).collect();
        explorer::sort_file_index(&mut entries, sort_col, sort_dir);
        let mut by_path: std::collections::HashMap<PathBuf, Option<String>> = rows
            .drain(..)
            .map(|r| (r.entry.path, r.modified_text))
            .collect();
        for entry in entries {
            let modified_text = by_path.remove(&entry.path).flatten();
            rows.push(SearchRowData {
                entry,
                modified_text,
            });
        }
    }

    let rows = state.indexed_rows.borrow();
    let total = rows.len();
    let mut matched = 0usize;
    let mut shown = 0usize;

    for row_data in rows.iter() {
        let entry = &row_data.entry;
        if !explorer::matches_file_filter(entry, &filter, row_data.modified_text.as_deref()) {
            continue;
        }
        matched += 1;
        if state.first_match.borrow().is_none() {
            *state.first_match.borrow_mut() = Some((entry.path.clone(), entry.is_dir));
        }
        if shown >= SEARCH_POPOVER_MAX_ROWS {
            continue;
        }
        shown += 1;

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);

        let icon = gtk::Image::from_icon_name(if entry.is_dir {
            "folder-symbolic"
        } else {
            "text-x-generic-symbolic"
        });
        let name_label = gtk::Label::new(Some(&entry.name));
        name_label.set_xalign(0.0);
        name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name_label.set_max_width_chars(28);

        let item_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        item_box.append(&icon);
        item_box.append(&name_label);

        let open_btn = gtk::Button::new();
        open_btn.set_child(Some(&item_box));
        open_btn.add_css_class("flat");
        open_btn.add_css_class("explorer-diff-item");
        open_btn.set_focus_on_click(false);
        open_btn.set_halign(gtk::Align::Fill);
        open_btn.set_tooltip_text(Some(&entry.path.display().to_string()));
        if entry.is_dir {
            let weak = Rc::downgrade(panel);
            let state = state.clone();
            let path = entry.path.clone();
            open_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    navigate_search_popover(&this, &state, &path);
                }
            });
        } else {
            let popover = panel.search_popover.clone();
            let on_open_file = panel.on_open_file.clone();
            let path = entry.path.clone();
            open_btn.connect_clicked(move |_| {
                popover.popdown();
                on_open_file(&path);
            });
        }
        {
            let on_action = panel.on_action.clone();
            let copy_path = entry.path.clone();
            crate::ui::attach_right_click_copy_full_path(
                &open_btn,
                entry.path.clone(),
                move || {
                    on_action(ExplorerAction::CopyFullPathWithToast(copy_path.clone()));
                },
            );
        }
        size_groups.name.add_widget(&open_btn);
        row.append(&open_btn);

        let loc_cell: gtk::Widget = if entry.relative_dir.is_empty() {
            let loc_label = gtk::Label::new(Some("."));
            loc_label.set_xalign(0.0);
            loc_label.set_hexpand(true);
            loc_label.set_margin_start(6);
            loc_label.add_css_class("dim-label");
            loc_label.set_valign(gtk::Align::Center);
            loc_label.upcast()
        } else {
            let loc_dir = browse_dir.join(&entry.relative_dir);
            let loc_label = gtk::Label::new(Some(&entry.relative_dir));
            loc_label.set_xalign(0.0);
            loc_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            loc_label.add_css_class("dim-label");
            let loc_btn = gtk::Button::new();
            loc_btn.set_child(Some(&loc_label));
            loc_btn.add_css_class("flat");
            loc_btn.add_css_class("explorer-diff-item");
            loc_btn.set_focus_on_click(false);
            loc_btn.set_hexpand(true);
            loc_btn.set_halign(gtk::Align::Fill);
            loc_btn.set_valign(gtk::Align::Center);
            loc_btn.set_tooltip_text(Some(&loc_dir.display().to_string()));
            {
                let weak = Rc::downgrade(panel);
                let state = state.clone();
                let target = loc_dir.clone();
                loc_btn.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        navigate_search_popover(&this, &state, &target);
                    }
                });
            }
            {
                let on_action = panel.on_action.clone();
                let copy_path = loc_dir.clone();
                crate::ui::attach_right_click_copy_full_path(&loc_btn, loc_dir, move || {
                    on_action(ExplorerAction::CopyFullPathWithToast(copy_path.clone()));
                });
            }
            loc_btn.upcast()
        };
        size_groups.location.add_widget(&loc_cell);
        row.append(&loc_cell);

        let size_text = entry
            .size
            .map(explorer::format_file_size)
            .unwrap_or_else(|| "—".to_string());
        let size_label = gtk::Label::new(Some(&size_text));
        size_label.set_xalign(1.0);
        size_label.add_css_class("dim-label");
        size_label.add_css_class("caption");
        size_label.add_css_class("explorer-trash-date");
        size_label.set_valign(gtk::Align::Center);
        size_groups.size.add_widget(&size_label);
        row.append(&size_label);

        let date_label = gtk::Label::new(Some(row_data.modified_text.as_deref().unwrap_or("—")));
        date_label.set_xalign(0.0);
        date_label.add_css_class("dim-label");
        date_label.add_css_class("caption");
        date_label.add_css_class("explorer-trash-date");
        date_label.set_valign(gtk::Align::Center);
        size_groups.modified.add_widget(&date_label);
        row.append(&date_label);

        list.append(&row);
    }

    if matched == 0 {
        let msg = if filter.is_empty() {
            "Folder is empty"
        } else {
            "No matching items"
        };
        let empty = gtk::Label::new(Some(msg));
        empty.add_css_class("dim-label");
        empty.add_css_class("caption");
        empty.set_margin_top(6);
        empty.set_margin_bottom(6);
        list.append(&empty);
    }

    let suffix = if truncated { "+" } else { "" };
    let summary = if matched == 0 {
        "0 items".to_string()
    } else if shown < matched {
        format!(
            "Showing {} of {}{suffix}",
            crate::core::textstats::format_thousands(shown),
            crate::core::textstats::format_thousands(matched)
        )
    } else if !filter.is_empty() {
        format!(
            "{} of {}{suffix}",
            crate::core::textstats::format_thousands(matched),
            crate::core::textstats::format_thousands(total)
        )
    } else {
        let noun = if total == 1 { "item" } else { "items" };
        format!(
            "{}{suffix} {noun}",
            crate::core::textstats::format_thousands(total)
        )
    };
    state.count_label.set_text(&summary);
}

// A missing path represents the Empty Trash button.
type ArmedTrashButton = Rc<RefCell<Option<(Option<PathBuf>, gtk::Button)>>>;

fn populate_trash_rows(
    panel: &Rc<ExplorerPanel>,
    list: &gtk::Box,
    size_groups: &TrashSizeGroups,
    armed_btn: &ArmedTrashButton,
    filter: &str,
) {
    if let Some((_, prev)) = armed_btn.borrow_mut().take() {
        prev.remove_css_class("error");
    }
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    let mut entries = panel.trash_store.list();
    let (sort_col, sort_dir) = panel.trash_sort.get();
    trash::sort_entries(&mut entries, sort_col, sort_dir);

    let mut matched = 0usize;
    for entry in &entries {
        let display_name = entry.display_name();
        let loc_text = entry
            .original_path
            .as_deref()
            .map(trash::original_parent_display)
            .filter(|s| !s.is_empty());
        let date_text = trash::format_deletion_date(entry.deletion_date.as_deref());

        if !filter.is_empty() {
            let matches_name = display_name.to_lowercase().contains(filter);
            let matches_loc = loc_text
                .as_deref()
                .is_some_and(|s| s.to_lowercase().contains(filter));
            let matches_date = date_text
                .as_deref()
                .is_some_and(|s| s.to_lowercase().contains(filter));
            if !matches_name && !matches_loc && !matches_date {
                continue;
            }
        }
        matched += 1;

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);

        let icon = gtk::Image::from_icon_name(if entry.is_dir {
            "folder-symbolic"
        } else {
            "text-x-generic-symbolic"
        });
        let name_label = gtk::Label::new(Some(&display_name));
        name_label.set_xalign(0.0);
        name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name_label.set_max_width_chars(24);

        let item_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        item_box.append(&icon);
        item_box.append(&name_label);

        let item_cell: gtk::Widget = if entry.is_dir {
            item_box.set_margin_start(6);
            item_box.set_margin_end(6);
            item_box.set_valign(gtk::Align::Center);
            item_box.upcast()
        } else {
            let open_btn = gtk::Button::new();
            open_btn.set_child(Some(&item_box));
            open_btn.add_css_class("flat");
            open_btn.add_css_class("explorer-diff-item");
            open_btn.set_focus_on_click(false);
            open_btn.set_halign(gtk::Align::Fill);
            let popover = panel.trash_popover.clone();
            let on_action = panel.on_action.clone();
            let path = entry.trashed_path.clone();
            open_btn.connect_clicked(move |_| {
                popover.popdown();
                on_action(ExplorerAction::TrashOpenFile(path.clone()));
            });
            open_btn.upcast()
        };
        size_groups.item.add_widget(&item_cell);
        row.append(&item_cell);

        let loc_label = gtk::Label::new(Some(loc_text.as_deref().unwrap_or("—")));
        loc_label.set_xalign(0.0);
        loc_label.set_hexpand(true);
        loc_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        loc_label.add_css_class("dim-label");
        loc_label.set_valign(gtk::Align::Center);
        if let Some(full_dir) = loc_text.as_deref() {
            loc_label.set_tooltip_text(Some(full_dir));
        }
        size_groups.location.add_widget(&loc_label);
        row.append(&loc_label);

        let date_label = gtk::Label::new(Some(date_text.as_deref().unwrap_or("—")));
        date_label.set_xalign(0.0);
        date_label.add_css_class("dim-label");
        date_label.add_css_class("caption");
        date_label.add_css_class("explorer-trash-date");
        date_label.set_valign(gtk::Align::Center);
        size_groups.deleted.add_widget(&date_label);
        row.append(&date_label);

        let actions_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        actions_box.set_halign(gtk::Align::End);
        actions_box.set_valign(gtk::Align::Center);

        let restore_btn = gtk::Button::from_icon_name("edit-undo-symbolic");
        restore_btn.add_css_class("flat");
        restore_btn.set_valign(gtk::Align::Center);
        restore_btn.set_focus_on_click(false);
        restore_btn.set_sensitive(entry.original_path.is_some());
        {
            let on_action = panel.on_action.clone();
            let entry = entry.clone();
            let weak = Rc::downgrade(panel);
            restore_btn.connect_clicked(move |_| {
                on_action(ExplorerAction::TrashRestoreEntries(vec![entry.clone()]));
                if let Some(this) = weak.upgrade() {
                    this.refresh_trash_popover_if_open();
                }
            });
        }
        actions_box.append(&restore_btn);

        let delete_btn = gtk::Button::from_icon_name("user-trash-symbolic");
        delete_btn.add_css_class("flat");
        delete_btn.set_valign(gtk::Align::Center);
        delete_btn.set_focus_on_click(false);
        {
            let armed = armed_btn.clone();
            let key = Some(entry.trashed_path.clone());
            let on_action = panel.on_action.clone();
            let entry = entry.clone();
            let weak = Rc::downgrade(panel);
            delete_btn.connect_clicked(move |btn| {
                let is_armed = armed
                    .borrow()
                    .as_ref()
                    .is_some_and(|(armed_key, _)| armed_key == &key);
                if is_armed {
                    armed.borrow_mut().take();
                    on_action(ExplorerAction::TrashDeleteEntries(vec![entry.clone()]));
                    if let Some(this) = weak.upgrade() {
                        this.refresh_trash_popover_if_open();
                    }
                } else {
                    if let Some((_, prev)) = armed.borrow_mut().take() {
                        prev.remove_css_class("error");
                    }
                    btn.add_css_class("error");
                    *armed.borrow_mut() = Some((key.clone(), btn.clone()));
                }
            });
        }
        actions_box.append(&delete_btn);
        size_groups.actions.add_widget(&actions_box);
        row.append(&actions_box);

        list.append(&row);
    }

    if matched == 0 && !filter.is_empty() {
        let empty = gtk::Label::new(Some("No matching items"));
        empty.add_css_class("dim-label");
        empty.add_css_class("caption");
        empty.set_margin_top(6);
        empty.set_margin_bottom(6);
        list.append(&empty);
    }
}

fn build_recent_folder_row(
    dir: &Path,
    home: &Path,
    on_open: impl Fn() + 'static,
    on_remove: impl Fn() + 'static,
) -> (gtk::Overlay, gtk::Button, gtk::Button) {
    let row = gtk::Overlay::new();
    row.add_css_class("based-overlay-row");
    row.set_hexpand(true);

    let open_btn = gtk::Button::new();
    open_btn.add_css_class("flat");
    open_btn.add_css_class("explorer-recent-folder-button");
    open_btn.set_halign(gtk::Align::Fill);
    open_btn.set_hexpand(true);
    open_btn.set_focus_on_click(false);

    let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
    labels.set_hexpand(true);
    // Reserve room for the overlaid circular hide button so text never runs
    // underneath it.
    labels.set_margin_end(30);

    let name = explorer::folder_display_name(dir);
    let name_label = gtk::Label::new(Some(&name));
    name_label.set_xalign(0.0);
    name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    name_label.set_max_width_chars(44);
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
    name_label.set_attributes(Some(&attrs));
    labels.append(&name_label);

    if let Some(parent) = dir.parent() {
        let mut parent_text = display_path(parent, home);
        if !parent_text.ends_with('/') {
            parent_text.push('/');
        }
        let parent_label = gtk::Label::new(Some(&parent_text));
        parent_label.set_xalign(0.0);
        parent_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        parent_label.set_max_width_chars(52);
        parent_label.add_css_class("caption");
        parent_label.add_css_class("dim-label");
        labels.append(&parent_label);
    }

    open_btn.set_child(Some(&labels));
    open_btn.connect_clicked(move |_| on_open());

    let remove_btn = gtk::Button::from_icon_name("window-close-symbolic");
    remove_btn.add_css_class("flat");
    remove_btn.add_css_class("circular");
    remove_btn.set_halign(gtk::Align::End);
    remove_btn.set_valign(gtk::Align::Center);
    remove_btn.set_margin_end(4);
    remove_btn.set_focus_on_click(false);
    remove_btn.connect_clicked(move |_| on_remove());

    row.set_child(Some(&open_btn));
    row.add_overlay(&remove_btn);
    (row, open_btn, remove_btn)
}

fn populate_recent_folders_dialog_list(
    panel: &Rc<ExplorerPanel>,
    dialog: &adw::Dialog,
    toasts: &adw::ToastOverlay,
    container: &gtk::Box,
    path_entry: &gtk::Entry,
    recent_rows: &Rc<RefCell<Vec<(gtk::Button, gtk::Button)>>>,
    focus_recent: Option<usize>,
) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    recent_rows.borrow_mut().clear();
    let current_root = panel.root_folder();
    let recent_dirs: Vec<PathBuf> = panel
        .recent_directories()
        .into_iter()
        .filter(|dir| current_root.as_ref() != Some(dir))
        .collect();
    if recent_dirs.is_empty() {
        if focus_recent.is_some() {
            let entry = path_entry.clone();
            glib::idle_add_local_once(move || {
                crate::ui::focus_popover_menu_item(&entry);
            });
        }
        return;
    }
    container.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let home = glib::home_dir();
    let recent_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    for (index, dir) in recent_dirs.into_iter().enumerate() {
        let dialog_weak = dialog.downgrade();
        let on_select = panel.on_select_folder.clone();
        let target_open = dir.clone();
        let panel_weak = Rc::downgrade(panel);
        let dialog_weak_rm = dialog.downgrade();
        let toasts_weak_rm = toasts.downgrade();
        let container_weak = container.downgrade();
        let entry_weak_rm = path_entry.downgrade();
        let rows_rm = Rc::clone(recent_rows);
        let target_rm = dir.clone();
        let toasts_weak_copy = toasts.downgrade();
        let (row, open_btn, remove_btn) = build_recent_folder_row(
            &dir,
            &home,
            move || {
                if let Some(dialog) = dialog_weak.upgrade() {
                    dialog.close();
                }
                on_select(&target_open, false);
            },
            move || {
                if let (Some(panel), Some(dialog), Some(toasts), Some(container), Some(entry)) = (
                    panel_weak.upgrade(),
                    dialog_weak_rm.upgrade(),
                    toasts_weak_rm.upgrade(),
                    container_weak.upgrade(),
                    entry_weak_rm.upgrade(),
                ) {
                    panel.recent_folders.borrow().remove(&target_rm);
                    populate_recent_folders_dialog_list(
                        &panel,
                        &dialog,
                        &toasts,
                        &container,
                        &entry,
                        &rows_rm,
                        Some(index),
                    );
                }
            },
        );
        crate::ui::attach_copy_path_menu(&open_btn, dir, true, move |kind| {
            if let Some(toasts) = toasts_weak_copy.upgrade() {
                let t = crate::ui::toast::new(
                    crate::ui::toast::ToastKind::Success,
                    kind.toast_message(),
                );
                t.set_timeout(2);
                toasts.add_toast(t);
            }
        });
        recent_rows.borrow_mut().push((open_btn, remove_btn));
        recent_list.append(&row);
    }
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(360);
    scroller.set_child(Some(&recent_list));
    container.append(&scroller);

    if let Some(index) = focus_recent {
        let rows = recent_rows.borrow();
        let target: gtk::Widget = rows
            .get(index.min(rows.len().saturating_sub(1)))
            .map(|(open, _)| open.clone().upcast())
            .unwrap_or_else(|| path_entry.clone().upcast());
        glib::idle_add_local_once(move || {
            crate::ui::focus_popover_menu_item(&target);
        });
    }
}
