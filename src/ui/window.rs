//! The main application window (single-window, tabbed document model).
//!
//! `AppWindow` is a singleton owned by the `WINDOW` thread-local registry. It
//! hosts an `adw::TabBar` + `adw::TabView` of `DocumentTab` instances, each of
//! which owns its own editor buffer, search bar, status bar, document state and
//! lazily instantiated `DiffPage`.

/// Wrap a unit-returning signal handler without keeping its window alive.
macro_rules! weak_handler {
    ($this:ident, |$($arg:pat_param),+| $body:block) => {{
        let weak = Rc::downgrade($this);
        move |$($arg),+| {
            let Some($this) = weak.upgrade() else {
                return;
            };
            $body
        }
    }};
}

mod behavior;
mod clipboard;
mod diff_actions;
mod editing;
mod explorer_actions;
mod file_actions;
mod flags;
mod flash;
mod focus;
mod folder_compare_actions;
mod history;
mod markdown_actions;
mod menus;
mod scratchpad_actions;
pub(crate) use self::scratchpad_actions::swatch_icon;
mod script_actions;
mod search;
#[cfg(test)]
mod session_restore_tests;
mod status;
mod tab;
mod tab_history;
mod tab_switcher;
#[cfg(test)]
mod tests;
mod theme_keys;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib::variant::ToVariant;
use gtk::{gio, glib};

use crate::core::baseline_store::BaselineStore;
use crate::core::behavior::Behavior;
use crate::core::find_in_files::MatchQuery;
use crate::core::pending::{CloseState, CloseStep, CloseTarget, ExternalCheck};
use crate::core::recent::RecentDocuments;
use crate::core::recent_comparisons::{CompareKind, RecentComparisons};
use crate::core::textstats::detect_line_ending;
use crate::core::trash::TrashStore;
use crate::core::workspace::TabWorkspace;
use crate::ui::app_dialog::baselines_tab::{CurrentDocument, LinkTarget};
use crate::ui::dialogs::{self, Response};
use crate::ui::explorer::ExplorerPanel;
use crate::ui::find_in_files_dialog::{self, SearchJump};
use crate::ui::folder_compare_page::FolderComparePage;
use crate::ui::folder_compare_summary::FolderCompareSummaryPage;
use crate::ui::theme;
use crate::ui::toast::{self, ToastKind};

use self::tab::{DocumentTab, ShellKind, TabEntryRef, TabShell, TabSortKey};

const REVIEW_LABEL: &str = "Review Changes (F5)";
const CREATE_LABEL: &str = "Create Baseline";
const SAVE_AS_LABEL: &str = "Save As";
const NO_CHANGES_LABEL: &str = "No Changes";

fn title_marker(dirty: bool, is_scratchpad: bool) -> Option<char> {
    match (dirty, is_scratchpad) {
        (true, _) => Some('●'),
        (false, true) => Some('○'),
        (false, false) => None,
    }
}

/// Compose the OS window title with an optional save marker and read-only
/// suffix. The window title is plain text (shown by the compositor outside
/// the app), so it keeps the textual suffix even though the in-app header
/// shows an icon instead; see `title_markup`.
fn title_text(name: &str, diff: Option<char>, marker: Option<char>, read_only: bool) -> String {
    let diff = diff.map_or_else(String::new, |sym| match marker {
        Some(_) => format!("{sym} "),
        None => format!("{sym}  "),
    });
    let dot = marker.map_or_else(String::new, |dot| format!("{dot}  "));
    let read_only = if read_only { " (Read-Only)" } else { "" };
    format!("{diff}{dot}{name}{read_only}")
}

/// Markup for the header title. The save marker is scaled down, and the name
/// is escaped because the label is populated with markup. Read-only and
/// process state are shown by the sibling header icon instead of a text
/// suffix here (see `update_title_for`). The icon is a symbol like the
/// marker, so it follows the text symbols' spacing rules with literal
/// spaces: one space before a following marker symbol, two spaces before
/// the name when no marker follows. The icon widget itself carries no
/// margin; these spaces are its spacing.
fn title_markup(name: &str, diff: Option<char>, marker: Option<char>, icon_shown: bool) -> String {
    let lead = match (icon_shown, diff.or(marker)) {
        (true, Some(_)) => " ",
        (true, None) => "  ",
        (false, _) => "",
    };
    let diff = diff.map_or_else(String::new, |sym| match marker {
        Some(_) => format!("{sym} "),
        None => format!("{sym}  "),
    });
    let dot = marker.map_or_else(String::new, |dot| {
        format!("<span size=\"80%\" rise=\"1.5pt\">{dot}</span>  ")
    });
    let escaped = glib::markup_escape_text(name);
    format!("{lead}{diff}{dot}{}", escaped.as_str())
}

/// The header button is suggested (blue) only for Save As on an untitled
/// document.
fn save_as_suggested(has_path: bool) -> bool {
    !has_path
}

/// Review Changes is actionable while a baseline exists and the live text
/// differs from it. It is disabled when the two match and while its own view
/// is showing.
fn review_enabled(has_path: bool, has_baseline: bool, differs: bool, diff_active: bool) -> bool {
    !has_path || !has_baseline || (differs && !diff_active)
}

thread_local! {
    /// The strong owner of the singleton application window.
    static WINDOW: RefCell<Option<Rc<AppWindow>>> = const { RefCell::new(None) };
}

/// Wire window ownership and accelerators once at application startup.
pub(super) fn initialize(app: &adw::Application) {
    app.connect_window_removed(|_, removed_window| {
        let removed = WINDOW.with_borrow_mut(|slot| {
            let matches = slot
                .as_ref()
                .is_some_and(|w| w.window.upcast_ref::<gtk::Window>() == removed_window);
            if matches { slot.take() } else { None }
        });
        // Drop outside the borrow in case widget teardown re-enters GTK.
        drop(removed);
    });
    menus::install_accels(app);
}

pub struct AppWindow {
    window: adw::ApplicationWindow,
    toolbar_view: adw::ToolbarView,
    read_only_warning_shield: gtk::Box,
    toast_overlay: adw::ToastOverlay,
    explorer: Rc<ExplorerPanel>,
    paned: gtk::Paned,
    tab_bar: adw::TabBar,
    tab_scroll_animation: RefCell<Option<adw::TimedAnimation>>,
    tab_scroll_gen: Cell<u64>,
    tab_view: adw::TabView,
    tab_history_overlay: tab_history::TabHistoryOverlay,
    tab_popover: gtk::PopoverMenu,
    tab_popover_tab_id: Cell<Option<u64>>,
    tab_switcher: RefCell<Option<gtk::Box>>,
    tabs: RefCell<Vec<Rc<DocumentTab>>>,
    shells: RefCell<HashMap<adw::TabPage, Rc<TabShell>>>,
    workspace: RefCell<TabWorkspace>,
    sorting_tabs: Cell<bool>,
    restoring_session: Cell<bool>,
    suppress_auto_materialize: Cell<bool>,
    tab_history: RefCell<crate::core::tab_history::TabHistory>,
    navigating_tab_history: Cell<bool>,
    edit_history: Rc<RefCell<crate::core::edit_history::HistoryPool>>,
    new_button: gtk::Button,
    open_button: gtk::Button,
    open_popover: gtk::PopoverMenu,
    open_recent_rows: RefCell<Vec<menus::RecentRow>>,
    open_location_row: RefCell<Option<menus::OpenLocationRow>>,
    open_scratchpad_row: OnceCell<gtk::Box>,
    file_menu: gio::Menu,
    diff_button: gtk::Button,
    copy_button: gtk::Button,
    title_box: gtk::Box,
    title_label: gtk::Label,
    title_icon: gtk::Image,
    subtitle_label: gtk::Label,
    flash: flash::FlashState,
    copy_flash: flash::FlashState,
    focus_action_chosen: Rc<Cell<bool>>,
    last_focus: glib::WeakRef<gtk::Widget>,
    alt_keys: Cell<(bool, bool)>,
    close_state: Cell<CloseState>,
    persist_settings: bool,
    manage_app_page: Cell<crate::ui::app_dialog::Page>,
    wrap_max_width: Cell<u32>,
    behavior: RefCell<Behavior>,
    behavior_dir: Option<PathBuf>,
    spelling: Rc<RefCell<crate::ui::spelling::Speller>>,
    quitting_session: RefCell<Option<behavior::QuittingSession>>,
    store: BaselineStore,
    scratchpad_root: PathBuf,
    trash_store: TrashStore,
    recent: RecentDocuments,
    recent_comparisons: RecentComparisons,
    compare_dialog_kind: Cell<CompareKind>,
    pinned_popover_rows: RefCell<std::collections::HashMap<(PathBuf, String), PinnedRowWidgets>>,
    open_pinned_popover: RefCell<Option<OpenPinnedPopover>>,
    running_bg_scripts: RefCell<Vec<script_actions::BackgroundScriptRun>>,
    pending_stderr_runs: RefCell<Vec<Rc<RefCell<script_actions::BackgroundRunShared>>>>,
    next_bg_script_id: Cell<u64>,
    #[cfg(test)]
    last_toast: RefCell<Option<adw::Toast>>,
}

struct PinnedRowWidgets {
    #[cfg(test)]
    row_btn: gtk::Button,
    status: gtk::Stack,
}

struct OpenPinnedPopover {
    refresh_btn: gtk::Button,
    shown_stderr_ids: Vec<u64>,
    shown_scripts: Vec<(PathBuf, String)>,
}

fn set_popover_refresh_active(btn: &gtk::Button, active: bool) {
    btn.set_opacity(if active { 1.0 } else { 0.0 });
    btn.set_sensitive(active);
    btn.set_can_target(active);
    btn.set_focusable(active);
}

fn pinned_script_status(script_name: &str) -> gtk::Stack {
    let status = gtk::Stack::new();
    status.set_hhomogeneous(false);

    let idle = gtk::Label::new(Some(script_name));
    idle.set_xalign(0.0);
    idle.set_ellipsize(gtk::pango::EllipsizeMode::End);
    idle.set_max_width_chars(36);
    idle.add_css_class("caption");
    idle.add_css_class("dim-label");
    status.add_named(&idle, Some("idle"));

    let running = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let running_label = gtk::Label::new(Some("Running…"));
    running_label.add_css_class("caption");
    running_label.add_css_class("dim-label");
    let cancel_icon = gtk::Image::from_icon_name("action-unavailable-symbolic");
    cancel_icon.add_css_class("caption");
    cancel_icon.add_css_class("error");
    cancel_icon.add_css_class("based-running-cancel-icon");
    running.append(&running_label);
    running.append(&cancel_icon);
    status.add_named(&running, Some("running"));
    status
}

/// Enable the pinned-scripts list scroller's vertical scrollbar only when
/// its content exceeds `max_height`. An `Automatic` policy otherwise imposes
/// the scrollbar's minimum height on the scroller, leaving blank space
/// beneath a short (e.g. filtered-to-one) list.
fn sync_pinned_list_scroller_policy(
    list_box: &gtk::Box,
    scroller: &gtk::ScrolledWindow,
    max_height: i32,
) {
    let natural = list_box.measure(gtk::Orientation::Vertical, -1).1;
    scroller.set_policy(
        gtk::PolicyType::Never,
        if natural > max_height {
            gtk::PolicyType::Automatic
        } else {
            gtk::PolicyType::Never
        },
    );
}

enum ExplorerFocus {
    Keep,
    FirstRow,
    Path(PathBuf),
}

impl AppWindow {
    #[cfg(test)]
    fn with_store(app: &adw::Application, store: BaselineStore) -> Rc<Self> {
        let data_root = store.root().parent().unwrap_or_else(|| store.root());
        let trash_root = data_root.join("trash");
        let scratchpad_root = data_root.join("scratchpads");
        Self::with_parts(
            app,
            store,
            TrashStore::at(trash_root),
            false,
            RecentDocuments::disabled(),
            scratchpad_root,
            None,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn with_parts(
        app: &adw::Application,
        store: BaselineStore,
        trash_store: TrashStore,
        persist_settings: bool,
        recent: RecentDocuments,
        scratchpad_root: PathBuf,
        behavior_dir: Option<PathBuf>,
    ) -> Rc<Self> {
        Self::with_parts_with_initial(
            app,
            store,
            trash_store,
            persist_settings,
            recent,
            if persist_settings {
                RecentComparisons::default()
            } else {
                RecentComparisons::disabled()
            },
            scratchpad_root,
            behavior_dir,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_parts_with_initial(
        app: &adw::Application,
        store: BaselineStore,
        trash_store: TrashStore,
        persist_settings: bool,
        recent: RecentDocuments,
        recent_comparisons: RecentComparisons,
        scratchpad_root: PathBuf,
        behavior_dir: Option<PathBuf>,
        create_initial_tab: bool,
    ) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(1120)
            .default_height(780)
            .title("Untitled")
            .build();

        let header = adw::HeaderBar::new();
        header.set_show_end_title_buttons(true);
        let title_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        title_box.set_valign(gtk::Align::Center);
        let title_label = gtk::Label::new(None);
        title_label.add_css_class("title");
        // based.css drops .title's padding for this label (see based.css).
        title_label.add_css_class("based-header-title");
        title_label.set_single_line_mode(true);
        title_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        // Padlock/process-state icon leading the header title, mirroring
        // the active tab's leading icon (see `DocumentTab::tab_icon_name`
        // and `title_markup` for its spacing). It has no tooltip of its
        // own; the label's full-path tooltip is mirrored onto it in
        // `update_title_tooltip` so hovering it still shows the path.
        // Hidden unless the active tab has an icon.
        let title_icon = gtk::Image::new();
        title_icon.set_pixel_size(14);
        title_icon.set_valign(gtk::Align::Center);
        title_icon.set_visible(false);
        let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        title_row.set_halign(gtk::Align::Center);
        title_row.append(&title_icon);
        title_row.append(&title_label);
        let subtitle_label = gtk::Label::new(None);
        subtitle_label.add_css_class("subtitle");
        subtitle_label.set_single_line_mode(true);
        subtitle_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        subtitle_label.set_visible(false);
        title_box.append(&title_row);
        title_box.append(&subtitle_label);
        header.set_title_widget(Some(&title_box));

        let new_button = gtk::Button::from_icon_name("document-new-symbolic");
        new_button.set_tooltip_text(Some("New File (Ctrl+N)"));
        new_button.add_css_class("flat");
        header.pack_start(&new_button);

        let open_button = gtk::Button::from_icon_name("document-open-symbolic");
        open_button.set_tooltip_text(Some("Open File (Alt+O)"));
        open_button.add_css_class("flat");
        let open_popover = gtk::PopoverMenu::from_model(None::<&gio::Menu>);
        open_popover.set_parent(&open_button);
        {
            let popover = open_popover.clone();
            open_button.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }
        header.pack_start(&open_button);

        let copy_button = gtk::Button::from_icon_name(clipboard::COPY_ICON);
        copy_button.set_tooltip_text(Some("Copy Selected Text (Ctrl+C)"));
        copy_button.add_css_class("flat");
        copy_button.set_focus_on_click(false);
        header.pack_start(&copy_button);

        let diff_button = gtk::Button::with_label(REVIEW_LABEL);
        header.pack_end(&diff_button);

        let (main_menu, file_menu) = menus::build_main_menu_button();
        header.pack_end(&main_menu);

        let tab_view = adw::TabView::new();
        tab_view.remove_shortcuts(
            adw::TabViewShortcuts::CONTROL_HOME
                | adw::TabViewShortcuts::CONTROL_END
                | adw::TabViewShortcuts::CONTROL_SHIFT_HOME
                | adw::TabViewShortcuts::CONTROL_SHIFT_END,
        );
        tab_view.set_hexpand(true);
        tab_view.set_vexpand(true);

        let tab_bar = adw::TabBar::new();
        tab_bar.set_view(Some(&tab_view));
        tab_bar.set_autohide(false);
        let tab_history_overlay = tab_history::TabHistoryOverlay::new(&tab_view);
        let tab_area = gtk::Box::new(gtk::Orientation::Vertical, 0);
        tab_area.append(&tab_bar);
        tab_area.append(&tab_history_overlay.overlay);
        tab_area.set_hexpand(true);
        tab_area.set_vexpand(true);
        let tab_popover =
            gtk::PopoverMenu::from_model(Some(&menus::build_tab_menu(false, None, false, false)));
        crate::ui::install_popover_menu_navigation(&tab_popover, Some("based-tab-menu-keys"));

        let explorer_owner: Rc<RefCell<Option<Weak<AppWindow>>>> = Rc::new(RefCell::new(None));
        let recent_folders = if persist_settings {
            RecentDocuments::default_folders()
        } else {
            RecentDocuments::disabled()
        };
        let explorer = {
            let open_owner = explorer_owner.clone();
            let folder_owner = explorer_owner.clone();
            let diffs_owner = explorer_owner.clone();
            let baselines = store.clone();
            let action_owner = explorer_owner.clone();
            let popover_owner = explorer_owner.clone();
            ExplorerPanel::new(
                trash_store.clone(),
                recent_folders,
                move |path| {
                    if let Some(this) = open_owner.borrow().as_ref().and_then(Weak::upgrade) {
                        this.open_from_explorer(path);
                    }
                },
                move |path, focus_first| {
                    if let Some(this) = folder_owner.borrow().as_ref().and_then(Weak::upgrade) {
                        this.navigate_explorer_folder_from_popover(path, focus_first);
                    }
                },
                move |dir| {
                    let texts = diffs_owner
                        .borrow()
                        .as_ref()
                        .and_then(Weak::upgrade)
                        .map(|this| this.open_tab_texts_under(dir))
                        .unwrap_or_default();
                    (baselines.clone(), texts)
                },
                move |action| {
                    if let Some(this) = action_owner.borrow().as_ref().and_then(Weak::upgrade) {
                        this.handle_explorer_action(action);
                    }
                },
                move |popover| {
                    if let Some(this) = popover_owner.borrow().as_ref().and_then(Weak::upgrade) {
                        Self::connect_popover_focus(
                            &this,
                            popover,
                            this.focus_action_chosen.clone(),
                        );
                    }
                },
            )
        };

        let bar_height_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
        bar_height_group.add_widget(&tab_bar);
        bar_height_group.add_widget(&explorer.top_bar);

        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.set_start_child(Some(&explorer.root));
        paned.set_end_child(Some(&tab_area));
        paned.set_resize_start_child(false);
        paned.set_shrink_start_child(false);
        paned.set_resize_end_child(true);
        paned.set_shrink_end_child(false);
        paned.set_position(240);
        paned.set_hexpand(true);
        paned.set_vexpand(true);

        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&paned));
        toast_overlay.set_hexpand(true);
        toast_overlay.set_vexpand(true);

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&header);
        toolbar_view.set_content(Some(&toast_overlay));

        // Transparent, non-focusable shield covering the entire window while
        // the non-modal Read Only warning popover is visible: absorbs pointer
        // motion, hover highlights, cursor changes, tooltips, and clicks
        // outside the warning popover (dismissing it on press) while leaving
        // keyboard focus and input untouched in the editor.
        let window_overlay = gtk::Overlay::new();
        window_overlay.set_child(Some(&toolbar_view));
        let read_only_warning_shield = gtk::Box::new(gtk::Orientation::Vertical, 0);
        read_only_warning_shield.set_hexpand(true);
        read_only_warning_shield.set_vexpand(true);
        read_only_warning_shield.set_can_focus(false);
        read_only_warning_shield.set_focusable(false);
        read_only_warning_shield.set_cursor_from_name(Some("default"));
        read_only_warning_shield.set_visible(false);
        window_overlay.add_overlay(&read_only_warning_shield);
        window.set_content(Some(&window_overlay));
        // Parent to `window_overlay` (a layout-manager-backed widget) so GTK
        // re-presents the popover at full natural height after its menu
        // sections finish populating asynchronously.
        tab_popover.set_parent(&window_overlay);
        {
            let popover = tab_popover.clone();
            window_overlay.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }

        let behavior = behavior_dir
            .as_ref()
            .map(|dir| Behavior::load(&dir.join("behavior")))
            .unwrap_or_default();
        let mut clear_error = None;
        if !behavior.remember_recent {
            if let Err(err) = recent.clear() {
                clear_error = Some(err);
            }
            if let Err(err) = explorer.clear_recent_folders() {
                clear_error.get_or_insert(err);
            }
            if let Err(err) = recent_comparisons.clear() {
                clear_error.get_or_insert(err);
            }
        }
        explorer.set_recent_folders_enabled(behavior.remember_recent);
        let spelling = Rc::new(RefCell::new(crate::ui::spelling::Speller::new(
            behavior.spell_check_language.clone(),
        )));
        let this = Rc::new(Self {
            window: window.clone(),
            toolbar_view,
            read_only_warning_shield: read_only_warning_shield.clone(),
            toast_overlay,
            explorer,
            paned,
            tab_bar,
            tab_scroll_animation: RefCell::new(None),
            tab_scroll_gen: Cell::new(0),
            tab_view,
            tab_history_overlay,
            tab_popover: tab_popover.clone(),
            tab_popover_tab_id: Cell::new(None),
            tab_switcher: RefCell::new(None),
            tabs: RefCell::new(Vec::new()),
            shells: RefCell::new(HashMap::new()),
            workspace: RefCell::new(TabWorkspace::new()),
            sorting_tabs: Cell::new(false),
            restoring_session: Cell::new(false),
            suppress_auto_materialize: Cell::new(false),
            tab_history: RefCell::new(crate::core::tab_history::TabHistory::new()),
            navigating_tab_history: Cell::new(false),
            edit_history: Rc::default(),
            new_button: new_button.clone(),
            open_button: open_button.clone(),
            open_popover: open_popover.clone(),
            open_recent_rows: RefCell::new(Vec::new()),
            open_location_row: RefCell::new(None),
            open_scratchpad_row: OnceCell::new(),
            file_menu,
            diff_button: diff_button.clone(),
            copy_button: copy_button.clone(),
            title_box: title_box.clone(),
            title_label: title_label.clone(),
            title_icon: title_icon.clone(),
            subtitle_label: subtitle_label.clone(),
            flash: flash::FlashState::default(),
            copy_flash: flash::FlashState::default(),
            focus_action_chosen: Rc::new(Cell::new(false)),
            last_focus: glib::WeakRef::new(),
            alt_keys: Cell::new((false, false)),
            close_state: Cell::new(CloseState::default()),
            persist_settings,
            manage_app_page: Cell::new(crate::ui::app_dialog::Page::default()),
            wrap_max_width: Cell::new(crate::core::wrap::DEFAULT_MAX_WIDTH),
            behavior: RefCell::new(behavior),
            behavior_dir,
            spelling,
            quitting_session: RefCell::new(None),
            scratchpad_root,
            store,
            trash_store,
            recent,
            recent_comparisons,
            compare_dialog_kind: Cell::new(CompareKind::Folder),
            pinned_popover_rows: RefCell::new(std::collections::HashMap::new()),
            open_pinned_popover: RefCell::new(None),
            running_bg_scripts: RefCell::new(Vec::new()),
            pending_stderr_runs: RefCell::new(Vec::new()),
            next_bg_script_id: Cell::new(1),
            #[cfg(test)]
            last_toast: RefCell::new(None),
        });

        *explorer_owner.borrow_mut() = Some(Rc::downgrade(&this));
        if let Some(err) = clear_error {
            this.toast(
                ToastKind::Warning,
                &format!("Could not clear recent history: {err}"),
            );
        }

        Self::connect_signals(&this, &diff_button);
        Self::connect_markdown_actions(&this);
        Self::connect_explorer_actions(&this);
        Self::connect_main_menu_toggles(&this, &main_menu);
        Self::connect_copy_button(&this, &copy_button);
        Self::connect_open_menu(&this);
        Self::connect_title_menu(&this);
        this.sync_tab_reorder_shortcuts();
        Self::connect_tab_menu(&this);
        Self::connect_tab_drag_block(&this);
        Self::connect_clipped_tab_click(&this);
        Self::connect_tab_area_file_drop(&this, &tab_area);
        let mut popovers = Vec::new();
        if let Some(popover) = main_menu.popover() {
            popovers.push(popover);
        }
        popovers.push(this.explorer.folder_popover.clone());
        popovers.push(this.explorer.diffs_popover.clone());
        popovers.push(this.explorer.search_popover.clone());
        popovers.push(this.explorer.trash_popover.clone());
        popovers.push(this.open_popover.clone().upcast::<gtk::Popover>());
        popovers.push(this.tab_popover.clone().upcast::<gtk::Popover>());
        Self::connect_transient_focus(&this, popovers);

        if create_initial_tab {
            let initial = this.create_tab();
            this.tab_view.set_selected_page(initial.page());
            this.record_tab_visit(initial.id);
            this.sync_active_tab_chrome();
        }

        WINDOW.with_borrow_mut(|slot| *slot = Some(this.clone()));
        this
    }

    /// Create a new empty untitled tab, wire its per-tab signals, and append it
    /// to `tab_view`.
    fn create_tab(self: &Rc<Self>) -> Rc<DocumentTab> {
        self.create_tab_with_key(TabSortKey::Untitled)
    }

    /// Create a new tab inserted directly at its sorted slot (when alphabetical
    /// tab sorting is enabled) so it appears in place without sliding across
    /// the tab bar.
    fn create_tab_with_key(
        self: &Rc<Self>,
        make_key: impl FnOnce(u64) -> TabSortKey,
    ) -> Rc<DocumentTab> {
        let tab = DocumentTab::new(
            self.edit_history.clone(),
            self.behavior.borrow().clone(),
            self.spelling.clone(),
        );
        let position = if self.behavior.borrow().clone().sort_tabs_alphabetically {
            let key = make_key(tab.id);
            let ordered = self.ordered_tab_entries();
            ordered
                .iter()
                .position(|existing| key < existing.sort_key())
                .map_or(ordered.len() as i32, |idx| idx as i32)
        } else {
            self.tab_view.n_pages()
        };
        let page = self.tab_view.insert(&tab.stack, position);
        tab.set_page(page);
        self.tabs.borrow_mut().push(tab.clone());
        {
            let mut workspace = self.workspace.borrow_mut();
            workspace.insert(tab.id, None);
            if workspace.active_id().is_none() {
                workspace.set_active(Some(tab.id));
            }
        }

        self.connect_tab_signals(&tab);
        tab.update_tab_page();
        self.update_status_for(&tab);
        if !self.restoring_session.get() {
            self.refresh_pinned_scripts_for(&tab);
        }
        tab
    }

    /// Insert a dormant restored tab shell at the end of `tab_view` (the
    /// caller has already reserved `id` in `self.workspace`).
    fn insert_shell(&self, id: u64, kind: ShellKind) -> Rc<TabShell> {
        let host = gtk::Box::new(gtk::Orientation::Vertical, 0);
        host.set_hexpand(true);
        host.set_vexpand(true);
        let page = self.tab_view.insert(&host, self.tab_view.n_pages());
        let shell = Rc::new(TabShell {
            id,
            page: page.clone(),
            host,
            kind: RefCell::new(kind),
        });
        shell.apply_tab_page();
        self.set_page_tooltip_enabled(&page, shell.scratchpad().is_some(), true);
        self.sync_shell_tab_widget_classes(&shell);
        self.shells.borrow_mut().insert(page, shell.clone());
        shell
    }

    /// Construct and wire a live [`DocumentTab`] using a dormant shell's
    /// existing ID, `adw::TabPage`, and workspace entry without yet populating
    /// page metadata or appending `tab.stack` to `shell.host`, so each
    /// materializer can install its real content and initial stack child
    /// before GTK maps the stack.
    fn create_live_tab_for_shell(self: &Rc<Self>, shell: &TabShell) -> Rc<DocumentTab> {
        let tab = DocumentTab::new_with_id(
            shell.id,
            self.edit_history.clone(),
            self.behavior.borrow().clone(),
            self.spelling.clone(),
        );
        tab.set_page(shell.page.clone());
        self.tabs.borrow_mut().push(tab.clone());
        self.connect_tab_signals(&tab);
        tab
    }

    /// Create a new untitled tab, select it, and focus its editor.
    fn new_tab_and_select(self: &Rc<Self>) -> Rc<DocumentTab> {
        let tab = self.create_tab();
        self.tab_view.set_selected_page(tab.page());
        tab.editor_view.grab_focus();
        tab
    }

    fn connect_tab_signals(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            tab.editor_buffer.connect_changed(move |_| {
                let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                    return;
                };
                tab.status_state.invalidate_text();
                this.schedule_status_update_for(&tab);
                if tab.flags.is_loading() {
                    return;
                }
                this.record_user_edit_for(&tab);
            });
        }
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            tab.editor_buffer.connect_cursor_position_notify(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    this.schedule_status_update_for(&tab);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            tab.editor_buffer.connect_has_selection_notify(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    this.schedule_status_update_for(&tab);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            tab.editor_view.connect_overwrite_notify(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    this.schedule_status_update_for(&tab);
                }
            });
        }

        if let Some(scripts_btn) = tab.status.scripts_button() {
            let weak = Rc::downgrade(self);
            scripts_btn.connect_clicked(move |btn| {
                if let Some(this) = weak.upgrade() {
                    this.open_pinned_scripts_popover(btn);
                }
            });
            let right_click = gtk::GestureClick::new();
            right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
            right_click.connect_pressed(|gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(button) = gesture.widget() {
                    let _ = button.activate_action("win.run-script", None);
                }
            });
            scripts_btn.add_controller(right_click);
        }

        tab.set_window(Rc::downgrade(self));
        Self::connect_tab_editing(self, tab);
        Self::connect_process_bar_signals(self, tab);
        history::connect(tab);
        Self::connect_tab_search(self, tab);
        Self::connect_tab_copy_signals(self, tab);
        Self::watch_editor_context_menu(self, tab);
        tab.status.set_popover_hooks(
            {
                let weak = Rc::downgrade(self);
                let action_chosen = self.focus_action_chosen.clone();
                move |popover| {
                    if let Some(this) = weak.upgrade() {
                        Self::connect_popover_focus(&this, popover, action_chosen.clone());
                    }
                }
            },
            {
                let weak = Rc::downgrade(self);
                move |warning| {
                    let weak = weak.clone();
                    warning.connect_visible_notify(move |_| {
                        if let Some(this) = weak.upgrade() {
                            let visible = this
                                .try_active_tab()
                                .is_some_and(|tab| tab.status.is_read_only_warning_visible());
                            this.read_only_warning_shield.set_visible(visible);
                        }
                    });
                }
            },
        );
    }

    fn connect_signals(this: &Rc<Self>, diff_button: &gtk::Button) {
        {
            let shield_click = gtk::GestureClick::new();
            shield_click.set_button(0);
            let weak = Rc::downgrade(this);
            shield_click.connect_pressed(move |gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(this) = weak.upgrade() {
                    if let Some(tab) = this.try_active_tab() {
                        tab.status.dismiss_read_only_warning();
                    }
                    this.read_only_warning_shield.set_visible(false);
                }
            });
            this.read_only_warning_shield.add_controller(shield_click);
        }
        {
            let weak = Rc::downgrade(this);
            this.tab_view.connect_selected_page_notify(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.on_selected_page_changed();
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            this.tab_view.connect_page_reordered(move |_, _, _| {
                if let Some(this) = weak.upgrade() {
                    this.sort_tabs_if_enabled();
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            this.tab_view.connect_close_page(move |tab_view, page| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if this.close_state.get().is_force_closing_tab() {
                    if let Some(tab) = this.tab_for_page(page)
                        && this.is_sole_tab()
                    {
                        this.reset_tab_to_untitled_in_place(&tab);
                        tab_view.close_page_finish(page, false);
                    } else {
                        tab_view.close_page_finish(page, true);
                    }
                    return glib::Propagation::Stop;
                }
                if this.shell_for_page(page).is_some() {
                    tab_view.close_page_finish(page, true);
                    return glib::Propagation::Stop;
                }
                let Some(tab) = this.tab_for_page(page) else {
                    tab_view.close_page_finish(page, true);
                    return glib::Propagation::Stop;
                };
                let step = this.close_step_for(&tab);
                if step != CloseStep::Finish {
                    this.select_tab_for_close(&tab);
                }
                this.advance_close_for(&tab, CloseTarget::Tab(tab.id), step);
                glib::Propagation::Stop
            });
        }
        {
            let weak = Rc::downgrade(this);
            this.tab_view
                .connect_page_detached(move |tab_view, page, _| {
                    let Some(this) = weak.upgrade() else {
                        return;
                    };
                    let removed = {
                        let mut tabs = this.tabs.borrow_mut();
                        tabs.iter()
                            .position(|tab| tab.page() == page)
                            .map(|index| tabs.remove(index))
                    };
                    let mut removed_id = None;
                    if let Some(tab) = &removed {
                        removed_id = Some(tab.id);
                        this.workspace.borrow_mut().remove(tab.id);
                        tab.cancel_scratchpad_save();
                        tab.wait_handles.borrow_mut().clear();
                        tab.history.clear(tab.id);
                        this.remove_tab_from_history(tab.id);
                        this.remember_detached_tab(tab);
                    } else if let Some(shell) = this.shells.borrow_mut().remove(page) {
                        removed_id = Some(shell.id);
                        this.workspace.borrow_mut().remove(shell.id);
                        this.remove_tab_from_history(shell.id);
                    }
                    if let Some(id) = removed_id
                        && this.tab_popover_tab_id.get() == Some(id)
                    {
                        this.tab_popover_tab_id.set(None);
                        if this.tab_popover.is_visible() {
                            this.tab_popover.popdown();
                        }
                    }
                    // Drop outside the borrow so StatusState timers and GTK widgets
                    // clean up cleanly.
                    drop(removed);

                    if tab_view.n_pages() == 0
                        && this.close_state.get().should_keep_sole_tab()
                        && !this.suppress_auto_materialize.get()
                    {
                        let fresh = this.create_tab();
                        tab_view.set_selected_page(fresh.page());
                        this.on_selected_page_changed();
                        fresh.editor_view.grab_focus();
                    } else {
                        this.update_tab_history_ui();
                    }
                });
        }

        Self::connect_search(this);
        Self::connect_menu_actions(this);
        Self::connect_tab_history(this);
        Self::connect_editing(this);
        Self::connect_file_actions(this);
        Self::connect_diff_actions(this, diff_button);
        Self::connect_status_activity(this);
        Self::connect_alt_indicator(this);
        Self::connect_theme_keys(this);
    }

    /// Single choke point that ensures the currently selected page is a live
    /// tab before the window is presented (or after a selection change).
    pub(super) fn materialize_selected(self: &Rc<Self>) {
        let Some(page) = self.tab_view.selected_page() else {
            return;
        };
        if self.shell_for_page(&page).is_none() {
            return;
        }
        self.on_selected_page_changed();
    }

    fn materialize_shell_entry(
        self: &Rc<Self>,
        shell: Rc<TabShell>,
    ) -> Result<Rc<DocumentTab>, (String, String)> {
        let kind = shell.kind.borrow().clone();
        match kind {
            ShellKind::File { canonical, view } => {
                self.materialize_file_shell(shell, &canonical, view)
            }
            ShellKind::Scratchpad { pad, view } => {
                self.materialize_scratchpad_shell(shell, pad, view)
            }
            ShellKind::CompareFile { left, right } => {
                self.materialize_compare_file_shell(shell, &left, &right)
            }
            ShellKind::CompareFolder {
                left,
                right,
                folder_view,
            } => self.materialize_compare_folder_shell(shell, &left, &right, folder_view),
        }
    }

    /// Materialize the currently selected page if it is a dormant shell. On
    /// failure, removes the failing shell, prefers selecting the nearest live
    /// tab (or otherwise the nearest remaining tab, falling back to an empty
    /// untitled tab if none remain), and returns every failure incurred during
    /// this action so the caller can report them in a single dialog.
    fn materialize_selected_or_fallback(self: &Rc<Self>) -> Vec<(String, String)> {
        let prev_suppress = self.suppress_auto_materialize.replace(true);
        let mut failures = Vec::new();
        loop {
            let Some(page) = self.tab_view.selected_page() else {
                break;
            };
            let Some(shell) = self.shell_for_page(&page) else {
                break;
            };
            let failed_pos = self.tab_view.page_position(&page);
            match self.materialize_shell_entry(shell) {
                Ok(_tab) => break,
                Err(err) => {
                    failures.push(err);
                    self.close_page_immediately(&page);
                    // Prefer selecting the nearest live tab so we do not
                    // cascade into adjacent failing shells.
                    let nearest_live = self
                        .tabs
                        .borrow()
                        .iter()
                        .min_by_key(|tab| {
                            (self.tab_view.page_position(tab.page()) - failed_pos).abs()
                        })
                        .cloned();
                    if let Some(live) = nearest_live {
                        self.tab_view.set_selected_page(live.page());
                        break;
                    }
                    let count = self.tab_view.n_pages();
                    if count > 0 {
                        let next_pos = failed_pos.clamp(0, count - 1);
                        let next_page = self.tab_view.nth_page(next_pos);
                        self.tab_view.set_selected_page(&next_page);
                    } else {
                        let fresh = self.create_tab();
                        self.tab_view.set_selected_page(fresh.page());
                        break;
                    }
                }
            }
        }
        self.suppress_auto_materialize.set(prev_suppress);
        failures
    }

    fn report_materialization_failures(&self, failures: &[(String, String)]) {
        match failures {
            [] => {}
            [(heading, detail)] => self.show_error(heading, detail),
            many => {
                let body = many
                    .iter()
                    .map(|(heading, detail)| format!("{heading}: {detail}"))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                self.show_error("Could not open tabs", &body);
            }
        }
    }

    fn on_selected_page_changed(self: &Rc<Self>) {
        if self.suppress_auto_materialize.get() {
            return;
        }
        let failures = self.materialize_selected_or_fallback();

        let prev_id = self.workspace.borrow().active_id().unwrap_or(0);
        if let Some(prev) = self.tab_by_id(prev_id) {
            prev.status_state.cancel_timer();
            prev.status.set_alt_held(false);
            prev.status.dismiss_whitespace_popover();
            if let Some(page) = prev
                .compare
                .borrow()
                .as_ref()
                .and_then(|c| c.folder_page.borrow().clone())
            {
                page.set_alt_held(false);
            }
        }

        let Some(tab) = self.try_active_tab() else {
            self.workspace.borrow_mut().set_active(None);
            self.update_tab_history_ui();
            self.report_materialization_failures(&failures);
            return;
        };
        let (alt_left, alt_right) = self.alt_keys.get();
        let alt_held = alt_left || alt_right;
        tab.status.set_alt_held(alt_held);
        if let Some(page) = tab
            .compare
            .borrow()
            .as_ref()
            .and_then(|c| c.folder_page.borrow().clone())
        {
            page.set_alt_held(alt_held);
        }
        self.workspace.borrow_mut().set_active(Some(tab.id));
        self.record_tab_visit(tab.id);
        self.sync_active_tab_chrome();
        if self.window.is_visible() && !self.scroll_active_tab_into_view(true) {
            self.schedule_scroll_active_tab_into_view_animated(true);
        }

        if self.window.is_active() {
            self.resume_last_edit_for(&tab);
            if !self
                .close_state
                .get()
                .should_skip_external_check_on_select()
                && (tab.doc.borrow().path().is_some()
                    || tab
                        .compare
                        .borrow()
                        .as_ref()
                        .is_some_and(|c| c.review_active()))
                && !tab.flags.external_dialog_open.get()
            {
                self.check_external_for(&tab, ExternalCheck::Focus);
            }
        }
        self.restore_content_focus();
        self.report_materialization_failures(&failures);
    }

    /// Keep the active tab's vertical scrollbar thin while the F12 Spelling
    /// popover or the Alt-revealed Back/Forward overlay occupies the top-right
    /// corner, and restore every other tab's scrollbar.
    pub(super) fn sync_editor_scrollbar(&self) {
        let active = self.try_active_tab();
        let thin = self.tab_history_overlay.revealer.reveals_child()
            || active
                .as_ref()
                .is_some_and(|tab| tab.is_spelling_menu_visible());
        for tab in self.tabs.borrow().iter() {
            let thin = thin && active.as_ref().is_some_and(|active| active.id == tab.id);
            tab.set_editor_scrollbar_thin(thin);
        }
    }

    fn sync_active_tab_chrome(&self) {
        let Some(tab) = self.try_active_tab() else {
            return;
        };
        self.flash.cancel();
        self.reconcile_tab_chrome(&tab);
    }

    /// Reconcile header chrome, menus, window actions, and status bar for `tab`.
    /// Updates tab-local title/page state even for inactive tabs, and refreshes
    /// window-level actions only when `tab` is active.
    fn reconcile_tab_chrome(&self, tab: &DocumentTab) {
        self.update_title_for(tab);
        self.update_status_for(tab);
        if !self.is_active_tab(tab) {
            return;
        }
        menus::update_save_as_label(&self.file_menu, tab.scratchpad.get().is_some());
        self.update_diff_button();
        self.sync_markdown_action();
        self.update_file_actions();
        self.sync_editing_actions_for(tab);
        self.update_search_actions();
        self.update_tab_history_ui();
    }

    /// Synchronize `tab`'s canonical path in the workspace with `tab.doc`.
    ///
    /// Panics if another tab already owns the path, enforcing the single-tab
    /// canonical-path invariant instead of silently replacing ownership.
    fn sync_tab_path(&self, tab: &DocumentTab) {
        let path = tab.doc.borrow().path().map(Path::to_path_buf);
        if let Err(owner) = self.workspace.borrow_mut().set_path(tab.id, path.clone()) {
            panic!(
                "canonical path {path:?} is already owned by tab {owner} (cannot assign to tab {})",
                tab.id
            );
        }
    }

    /// Atomically synchronize canonical paths for multiple tabs and dormant
    /// shells (such as a directory rename).
    fn sync_tab_and_shell_paths(&self, tabs: &[Rc<DocumentTab>], shells: &[Rc<TabShell>]) {
        let mut updates: Vec<(u64, Option<PathBuf>)> =
            Vec::with_capacity(tabs.len() + shells.len());
        for tab in tabs {
            updates.push((tab.id, tab.doc.borrow().path().map(Path::to_path_buf)));
        }
        for shell in shells {
            updates.push((shell.id, shell.canonical_path()));
        }
        if let Err(owner) = self.workspace.borrow_mut().set_paths(&updates) {
            panic!("canonical path batch update conflicted with existing owner tab {owner}");
        }
    }

    fn is_sole_tab(&self) -> bool {
        self.tab_view.n_pages() == 1 && self.close_state.get().should_keep_sole_tab()
    }

    /// Clear the sole remaining tab in place to a clean untitled document
    /// instead of destroying and recreating its widgets when the user closes it
    /// (avoiding tab-bar transition flicker).
    fn reset_tab_to_untitled_in_place(&self, tab: &DocumentTab) {
        if tab.is_empty_untitled() {
            return;
        }
        if self.tab_popover_tab_id.get() == Some(tab.id) {
            self.tab_popover_tab_id.set(None);
            if self.tab_popover.is_visible() {
                self.tab_popover.popdown();
            }
        }
        tab.diff_state.borrow_mut().take();
        if let Some(diff_page) = tab.diff.borrow_mut().take() {
            tab.stack.set_visible_child_name("editor");
            tab.stack.remove(&diff_page.root);
        }
        if let Some(md_page) = tab.markdown.borrow_mut().take() {
            tab.stack.set_visible_child_name("editor");
            tab.stack.remove(&md_page.root);
        }
        tab.search_bar.set_search_mode(false);
        tab.search_entry.set_text("");
        tab.clear_compare_state();
        tab.wait_handles.borrow_mut().clear();
        let _ = self.workspace.borrow_mut().set_pair(tab.id, None);
        tab.clear_process_state();
        let was_scratchpad = tab.scratchpad.take().is_some();
        if was_scratchpad {
            tab.cancel_scratchpad_save();
            tab.scratchpad_save_failed.set(false);
            tab.page().set_icon(None::<&gio::Icon>);
        }
        *tab.doc.borrow_mut() = crate::core::document::Document::new();
        self.sync_tab_path(tab);
        tab.untitled_name.borrow_mut().take();
        tab.set_editor_text("");
        tab.reset_cursor_to_top();
        tab.flags.dirty.set(false);
        tab.flags.read_only.set(false);
        tab.flags.external_dialog_open.set(false);
        tab.editor_view.set_editable(true);
        tab.editor_view.set_overwrite(false);
        tab.word_wrap.set(true);
        tab.editor_view.set_wrap_mode(gtk::WrapMode::WordChar);
        tab.last_copy_view.set(Some(&tab.editor_view));
        tab.status_state.clear_edit();
        tab.status_state.invalidate_text();
        tab.status.set_last_edit(None);
        tab.invalidate_baseline_cache();
        tab.set_baseline_differs(false);
        tab.update_tab_page();
        self.sync_tab_widget_process_class(tab);
        self.reset_tab_history_to_active();
        self.sync_active_tab_chrome();
        self.refresh_pinned_scripts_for(tab);
        if was_scratchpad {
            self.set_tab_widget_tooltip_enabled(tab, true);
        }
        tab.editor_view.grab_focus();
    }

    pub(super) fn select_relative_tab(&self, delta: i32) {
        let count = self.tab_view.n_pages();
        if count <= 1 {
            return;
        }
        let Some(current) = self.tab_view.selected_page() else {
            return;
        };
        let pos = self.tab_view.page_position(&current);
        let next = (pos + delta).rem_euclid(count);
        let page = self.tab_view.nth_page(next);
        self.tab_view.set_selected_page(&page);
    }

    fn try_active_tab(&self) -> Option<Rc<DocumentTab>> {
        if let Some(page) = self.tab_view.selected_page() {
            if let Some(tab) = self.tab_for_page(&page) {
                return Some(tab);
            }
            if self.shell_for_page(&page).is_some() {
                return None;
            }
        }
        self.tabs.borrow().first().cloned()
    }

    fn active_tab_entry_id(&self) -> Option<u64> {
        if let Some(page) = self.tab_view.selected_page()
            && let Some(entry) = self.tab_entry_for_page(&page)
        {
            return Some(entry.id());
        }
        self.try_active_tab().map(|tab| tab.id)
    }

    fn active_tab(&self) -> Rc<DocumentTab> {
        self.try_active_tab()
            .expect("AppWindow always has at least one active tab")
    }

    fn is_active_tab(&self, tab: &DocumentTab) -> bool {
        self.try_active_tab()
            .is_some_and(|active| active.id == tab.id)
    }

    fn tab_by_id(&self, id: u64) -> Option<Rc<DocumentTab>> {
        self.tabs.borrow().iter().find(|tab| tab.id == id).cloned()
    }

    fn tab_for_page(&self, page: &adw::TabPage) -> Option<Rc<DocumentTab>> {
        self.tabs
            .borrow()
            .iter()
            .find(|tab| tab.page() == page)
            .cloned()
    }

    fn shell_for_page(&self, page: &adw::TabPage) -> Option<Rc<TabShell>> {
        self.shells.borrow().get(page).cloned()
    }

    fn shell_by_id(&self, id: u64) -> Option<Rc<TabShell>> {
        self.shells
            .borrow()
            .values()
            .find(|shell| shell.id == id)
            .cloned()
    }

    fn shell_for_canonical_path(&self, canonical: &Path) -> Option<Rc<TabShell>> {
        let id = self.workspace.borrow().tab_for_path(canonical)?;
        self.shell_by_id(id)
    }

    fn shell_for_scratchpad(
        &self,
        pad: crate::core::scratchpads::Scratchpad,
    ) -> Option<Rc<TabShell>> {
        self.shells
            .borrow()
            .values()
            .find(|shell| shell.scratchpad() == Some(pad))
            .cloned()
    }

    fn tab_entry_for_page(&self, page: &adw::TabPage) -> Option<TabEntryRef> {
        if let Some(tab) = self.tab_for_page(page) {
            Some(TabEntryRef::Live(tab))
        } else {
            self.shell_for_page(page).map(TabEntryRef::Shell)
        }
    }

    fn tab_entry_by_id(&self, id: u64) -> Option<TabEntryRef> {
        if let Some(tab) = self.tab_by_id(id) {
            Some(TabEntryRef::Live(tab))
        } else {
            self.shell_by_id(id).map(TabEntryRef::Shell)
        }
    }

    /// Return all open live tabs in their current visual order inside `TabView`.
    fn ordered_tabs(&self) -> Vec<Rc<DocumentTab>> {
        let count = self.tab_view.n_pages();
        let mut out = Vec::with_capacity(count.max(0) as usize);
        for index in 0..count {
            let page = self.tab_view.nth_page(index);
            if let Some(tab) = self.tab_for_page(&page) {
                out.push(tab);
            }
        }
        out
    }

    /// Return all open tab entries (both live tabs and dormant shells) in
    /// their current visual order inside `TabView`.
    fn ordered_tab_entries(&self) -> Vec<TabEntryRef> {
        let count = self.tab_view.n_pages();
        let mut out = Vec::with_capacity(count.max(0) as usize);
        for index in 0..count {
            let page = self.tab_view.nth_page(index);
            if let Some(entry) = self.tab_entry_for_page(&page) {
                out.push(entry);
            }
        }
        out
    }

    pub(super) fn sync_tab_reorder_shortcuts(&self) {
        let shortcuts = adw::TabViewShortcuts::CONTROL_SHIFT_PAGE_UP
            | adw::TabViewShortcuts::CONTROL_SHIFT_PAGE_DOWN;
        if self.behavior.borrow().clone().sort_tabs_alphabetically {
            self.tab_view.remove_shortcuts(shortcuts);
        } else {
            self.tab_view.add_shortcuts(shortcuts);
        }
    }

    pub(super) fn sort_tabs_if_enabled(&self) {
        if !self.behavior.borrow().clone().sort_tabs_alphabetically || self.sorting_tabs.get() {
            return;
        }
        if self.tab_view.n_pages() <= 1 {
            return;
        }
        let mut desired = self.ordered_tab_entries();
        desired.sort_by_key(|entry| entry.sort_key());
        self.sorting_tabs.set(true);
        for (index, entry) in desired.iter().enumerate() {
            let target = index as i32;
            if self.tab_view.page_position(entry.page()) != target {
                self.tab_view.reorder_page(entry.page(), target);
            }
        }
        self.sorting_tabs.set(false);
    }

    fn tab_for_canonical_path(&self, canonical: &Path) -> Option<Rc<DocumentTab>> {
        let id = self.workspace.borrow().tab_for_path(canonical)?;
        self.tab_by_id(id)
    }

    #[cfg(test)]
    fn tab_for_open_path(&self, path: &Path) -> Option<Rc<DocumentTab>> {
        let canonical = path.canonicalize().ok()?;
        self.tab_for_canonical_path(&canonical)
    }

    fn open_tab_texts_under(&self, folder: &Path) -> std::collections::HashMap<PathBuf, String> {
        self.tabs
            .borrow()
            .iter()
            .filter_map(|tab| {
                let path = tab.canonical_path()?;
                path.starts_with(folder).then(|| (path, tab.current_text()))
            })
            .collect()
    }

    pub(super) fn default_folder(&self) -> PathBuf {
        if let Some(root) = self.explorer.root_folder() {
            return root;
        }
        let current = self.try_active_tab().and_then(|t| t.canonical_path());
        find_in_files_dialog::default_folder_for(current.as_deref())
    }

    fn connect_explorer_actions(this: &Rc<Self>) {
        let toggle = gio::SimpleAction::new_stateful("toggle-explorer", None, &false.to_variant());
        let weak = Rc::downgrade(this);
        toggle.connect_change_state(move |_, state| {
            let (Some(this), Some(visible)) = (weak.upgrade(), state.and_then(|s| s.get::<bool>()))
            else {
                return;
            };
            if visible {
                if this.explorer.has_folder() {
                    this.set_explorer_visible(true);
                } else if !this.explorer.existing_recent_folders().is_empty() {
                    this.open_recent_folders_dialog();
                } else {
                    // Never expand the panel without a folder; prompt to pick one.
                    this.open_folder_dialog();
                }
            } else {
                this.set_explorer_visible(false);
            }
        });
        this.window.add_action(&toggle);

        add_action(&this.window, this, "open-folder", |this| {
            this.open_folder_dialog();
        });
        add_action(&this.window, this, "folder-menu", |this| {
            this.clear_alt_held_ui();
            if this.explorer.has_folder() {
                if this.explorer.root.is_visible() {
                    this.explorer.toggle_folder_popover();
                } else {
                    this.set_explorer_visible(true);
                    let explorer = Rc::clone(&this.explorer);
                    glib::idle_add_local_once(move || {
                        explorer.toggle_folder_popover();
                    });
                }
            } else if !this.explorer.existing_recent_folders().is_empty() {
                this.open_recent_folders_dialog();
            } else {
                this.open_folder_dialog();
            }
        });
        add_action(&this.window, this, "recent-folders-dialog", |this| {
            this.clear_alt_held_ui();
            if this.window.visible_dialog().is_some() {
                return;
            }
            if this.open_popover.is_visible() {
                this.open_popover.popdown();
            }
            if this.explorer.folder_popover.is_visible() {
                this.explorer.folder_popover.popdown();
            }
            this.open_recent_folders_dialog();
        });
        add_action(&this.window, this, "close-explorer", |this| {
            this.set_explorer_visible(false);
        });
        add_action(&this.window, this, "parent-folder", |this| {
            this.move_explorer_to_parent();
        });
        this.set_action_enabled("parent-folder", false);
        {
            let weak = Rc::downgrade(this);
            this.window.connect_visible_dialog_notify(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.update_parent_folder_action();
                }
            });
        }

        let show_hidden =
            gio::SimpleAction::new_stateful("explorer-show-hidden", None, &false.to_variant());
        let weak = Rc::downgrade(this);
        show_hidden.connect_change_state(move |action, state| {
            let (Some(this), Some(show)) = (weak.upgrade(), state.and_then(|s| s.get::<bool>()))
            else {
                return;
            };
            action.set_state(&show.to_variant());
            this.explorer.set_show_hidden(show);
        });
        this.window.add_action(&show_hidden);
    }

    pub(super) fn set_explorer_visible(&self, visible: bool) {
        if visible && !self.explorer.has_folder() {
            return;
        }
        if visible && let Err(err) = self.explorer.ensure_listed() {
            self.show_error("Could not open folder", &err);
            return;
        }
        if !visible {
            self.explorer.folder_popover.popdown();
            self.explorer.diffs_popover.popdown();
            self.explorer.item_popover.popdown();
            self.explorer.trash_popover.popdown();
        }
        self.explorer.set_shown(visible);
        self.explorer.set_auto_refresh(visible);
        self.update_tab_folder_action();
        self.update_parent_folder_action();
        if let Some(action) = self.lookup_simple_action("toggle-explorer") {
            action.set_state(&visible.to_variant());
        }
        if visible {
            self.explorer.refresh_diffs();
            let active_path = self.try_active_tab().and_then(|t| t.canonical_path());
            self.explorer.set_active_file(active_path.as_deref());
        } else {
            self.restore_content_focus();
        }
    }

    pub(super) fn refresh_explorer_diffs(&self) {
        if self.explorer.root.is_visible() {
            self.explorer.refresh_diffs();
        }
    }

    pub(super) fn open_recent_folders_dialog(self: &Rc<Self>) -> adw::Dialog {
        let base_dir = self
            .try_active_tab()
            .and_then(|t| t.canonical_path())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| self.explorer.root_folder())
            .unwrap_or_else(glib::home_dir);
        let weak = Rc::downgrade(self);
        let dialog = self
            .explorer
            .open_recent_folders_dialog(&self.window, base_dir, move || {
                if let Some(this) = weak.upgrade() {
                    this.open_folder_dialog();
                }
            });
        let weak = Rc::downgrade(self);
        dialog.connect_closed(move |_| {
            if let Some(this) = weak.upgrade()
                && this.window.visible_dialog().is_none()
            {
                this.restore_content_focus();
            }
        });
        dialog
    }

    pub(super) fn chooser_context_folders(&self) -> Vec<(String, PathBuf)> {
        let mut folders = Vec::new();
        if let Some(root) = self.explorer.root_folder() {
            folders.push(("Sidebar Folder".to_string(), root));
        }
        if let Some(doc_dir) = self
            .try_active_tab()
            .and_then(|t| t.canonical_path())
            .and_then(|p| p.parent().map(Path::to_path_buf))
        {
            folders.push(("Current Document".to_string(), doc_dir));
        }
        folders
    }

    fn open_folder_dialog(self: &Rc<Self>) {
        let initial_folder = self.explorer.root_folder().or_else(|| {
            self.try_active_tab()
                .and_then(|t| t.canonical_path())
                .and_then(|p| p.parent().map(Path::to_path_buf))
        });
        let request = crate::ui::file_chooser_dialog::ChooserRequest::select_folder("Open Folder")
            .initial_folder(initial_folder)
            .context_folders(self.chooser_context_folders())
            .show_recent_folders(self.behavior.borrow().clone().remember_recent);
        let this = self.clone();
        crate::ui::file_chooser_dialog::choose_folder(&self.window, request, move |result| {
            if let Some(path) = result {
                this.set_explorer_folder(&path);
            } else {
                this.restore_content_focus();
            }
        });
    }

    pub(super) fn move_explorer_to_parent(&self) {
        if self.window.visible_dialog().is_some() {
            return;
        }
        let Some(parent) = self.explorer.parent_folder() else {
            return;
        };
        let Some(previous) = self.explorer.root_folder() else {
            return;
        };
        let tree_focused = gtk::prelude::GtkWindowExt::focus(&self.window)
            .is_some_and(|focus| self.explorer.is_tree_widget(&focus));
        self.explorer.folder_popover.popdown();
        let focus = if tree_focused {
            ExplorerFocus::Path(previous)
        } else {
            ExplorerFocus::Keep
        };
        self.change_explorer_folder(&parent, false, focus);
    }

    pub(super) fn set_explorer_folder(&self, dir: &Path) -> bool {
        self.change_explorer_folder(dir, true, ExplorerFocus::Keep)
    }

    pub(super) fn navigate_explorer_folder_first_row(&self, dir: &Path) -> bool {
        self.change_explorer_folder(dir, false, ExplorerFocus::FirstRow)
    }

    fn navigate_explorer_folder_from_popover(&self, dir: &Path, focus_first: bool) -> bool {
        let focus = if focus_first {
            ExplorerFocus::FirstRow
        } else {
            ExplorerFocus::Keep
        };
        self.change_explorer_folder(dir, false, focus)
    }

    fn change_explorer_folder(
        &self,
        dir: &Path,
        record_recent: bool,
        focus: ExplorerFocus,
    ) -> bool {
        match self.explorer.set_folder(dir, record_recent) {
            Ok(()) => {
                self.set_explorer_visible(true);
                match focus {
                    ExplorerFocus::Keep => {}
                    ExplorerFocus::FirstRow => {
                        self.explorer.focus_first_row_or_tree();
                    }
                    ExplorerFocus::Path(path) => {
                        self.explorer.focus_path_or_first_row(&path);
                    }
                }
                true
            }
            Err(err) => {
                self.show_error("Could not open folder", &err);
                false
            }
        }
    }

    fn open_from_explorer(self: &Rc<Self>, path: &Path) {
        self.open_path_in_tab_then(path, false, |this, _| {
            this.explorer.focus_tree();
        });
    }

    pub(super) fn refresh_explorer_if_affected(
        &self,
        old_path: Option<&Path>,
        new_path: Option<&Path>,
    ) {
        let affected = old_path.is_some_and(|p| self.explorer.contains_path(p))
            || new_path.is_some_and(|p| self.explorer.contains_path(p));
        if affected {
            self.explorer.refresh();
        }
    }

    fn connect_open_menu(this: &Rc<Self>) {
        let weak = Rc::downgrade(this);
        this.open_popover.connect_visible_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.update_open_tooltip();
            }
        });

        let row = menus::build_open_location_row();
        {
            let weak = Rc::downgrade(this);
            row.entry.connect_activate(move |entry| {
                if let Some(this) = weak.upgrade() {
                    this.request_open_location(entry.text().as_str());
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            row.browse.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_popover.popdown();
                    this.request_open_dialog();
                }
            });
        }
        *this.open_location_row.borrow_mut() = Some(row);

        {
            let weak = Rc::downgrade(this);
            let nav_keys = gtk::EventControllerKey::new();
            nav_keys.set_name(Some("based-open-popover-nav"));
            nav_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            nav_keys.connect_key_pressed(move |_, key, _, modifiers| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) {
                    return glib::Propagation::Proceed;
                }
                if matches!(key, gtk::gdk::Key::Delete | gtk::gdk::Key::KP_Delete) {
                    let target = this
                        .open_recent_rows
                        .borrow()
                        .iter()
                        .find(|row| row.open.is_focus() || row.trash.is_focus())
                        .map(|row| row.trash.clone());
                    if let Some(trash) = target {
                        trash.emit_clicked();
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                let mut rows: Vec<Vec<gtk::Widget>> = Vec::new();
                if let Some(loc) = this.open_location_row.borrow().as_ref() {
                    rows.push(vec![
                        loc.entry.clone().upcast(),
                        loc.browse.clone().upcast(),
                    ]);
                }
                for row in this.open_recent_rows.borrow().iter() {
                    rows.push(vec![row.open.clone().upcast(), row.trash.clone().upcast()]);
                }
                if let Some(scratchpads) = this.open_scratchpad_row.get() {
                    for swatch in
                        std::iter::successors(scratchpads.first_child(), |w| w.next_sibling())
                            .filter(|w| w.get_visible() && w.is_sensitive())
                    {
                        rows.push(vec![swatch]);
                    }
                }
                crate::ui::handle_row_grid_navigation(&rows, key, modifiers)
            });
            this.open_popover.add_controller(nav_keys);
        }

        add_action(&this.window, this, "open-menu", |this| {
            this.toggle_open_popover();
        });

        let weak = Rc::downgrade(this);
        this.open_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.toggle_open_popover();
            }
        });
    }

    fn toggle_open_popover(self: &Rc<Self>) {
        self.clear_alt_held_ui();
        if self.open_popover.is_visible() {
            self.open_popover.popdown();
            return;
        }
        let entries = self.recent_entries();
        self.fill_open_menu(&entries);
        if let Some(row) = self.open_location_row.borrow().as_ref() {
            row.entry.set_text("");
            row.clear_error();
        }
        self.open_popover.popup();
    }

    /// Right-clicking the document title opens the active tab's full context menu.
    fn connect_title_menu(this: &Rc<Self>) {
        let gesture = gtk::GestureClick::new();
        gesture.set_button(3);
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        gesture.connect_pressed(move |gesture, _, x, y| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if this.open_active_tab_menu_at_title_point(x, y) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        this.title_box.add_controller(gesture);
    }

    /// Right-clicking a tab header (outside its close button),
    /// right-clicking the header document title,
    /// Alt+right-clicking in the active tab's editor/preview/diff view, or
    /// pressing Alt+Menu while a document view has keyboard focus opens the tab
    /// header context menu and suppresses the tab and title tooltips while open.
    fn connect_tab_menu(this: &Rc<Self>) {
        let weak = Rc::downgrade(this);
        this.tab_popover.connect_visible_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.sync_tab_popover_tooltip();
                this.update_title_tooltip();
            }
        });
        let gesture = gtk::GestureClick::new();
        gesture.set_button(3);
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        gesture.connect_pressed(move |gesture, _, x, y| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if this.open_tab_menu_at(x, y) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        this.tab_bar.add_controller(gesture);

        let alt_click = gtk::GestureClick::new();
        alt_click.set_name(Some("based-tab-menu-alt-click"));
        alt_click.set_button(gtk::gdk::BUTTON_SECONDARY);
        alt_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        alt_click.connect_pressed(move |gesture, _, x, y| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            if this.window.visible_dialog().is_some() {
                return;
            }
            let mods = gesture.current_event_state() & gtk::accelerator_get_default_mod_mask();
            if mods != gtk::gdk::ModifierType::ALT_MASK {
                return;
            }
            if !this.view_point_in_content(x, y) {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            this.open_active_tab_menu_at_view_point(x, y);
        });
        this.tab_view.add_controller(alt_click);

        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-tab-menu-shortcut"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        keys.connect_key_pressed(move |_, key, _, state| {
            let mods = state & gtk::accelerator_get_default_mod_mask();
            if key != gtk::gdk::Key::Menu || mods != gtk::gdk::ModifierType::ALT_MASK {
                return glib::Propagation::Proceed;
            }
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if this.window.visible_dialog().is_some() {
                return glib::Propagation::Proceed;
            }
            if this.focused_content_target().is_none() {
                return glib::Propagation::Proceed;
            }
            this.open_active_tab_menu_at_caret();
            glib::Propagation::Stop
        });
        this.tab_view.add_controller(keys);
    }

    /// Block pointer drag-reordering on the tab bar while alphabetical sorting
    /// is enabled, without interfering with tab clicks or close/scroll buttons.
    fn connect_tab_drag_block(this: &Rc<Self>) {
        let drag = gtk::GestureDrag::new();
        drag.set_button(gtk::gdk::BUTTON_PRIMARY);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let active_on_tab = Rc::new(Cell::new(false));
        {
            let weak = Rc::downgrade(this);
            let active_on_tab = active_on_tab.clone();
            drag.connect_drag_begin(move |_, x, y| {
                let on_tab = weak.upgrade().is_some_and(|this| {
                    this.behavior.borrow().clone().sort_tabs_alphabetically
                        && tab_page_at(&this.tab_bar, x, y).is_some()
                });
                active_on_tab.set(on_tab);
            });
        }
        {
            let weak = Rc::downgrade(this);
            let active_on_tab = active_on_tab.clone();
            drag.connect_drag_update(move |gesture, offset_x, offset_y| {
                if !active_on_tab.get() {
                    return;
                }
                let Some(this) = weak.upgrade() else {
                    return;
                };
                if !this.behavior.borrow().clone().sort_tabs_alphabetically {
                    active_on_tab.set(false);
                    return;
                }
                if this.tab_bar.drag_check_threshold(
                    0,
                    0,
                    offset_x.round() as i32,
                    offset_y.round() as i32,
                ) {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            });
        }
        {
            let active_on_tab = active_on_tab.clone();
            drag.connect_drag_end(move |_, _, _| {
                active_on_tab.set(false);
            });
        }
        this.tab_bar.add_controller(drag);
    }

    /// Ensure a primary click on a partially offscreen tab header activates that
    /// tab on the first click. On some libadwaita builds, `AdwTabBox` scrolls a
    /// clipped tab into view without changing the selected page.
    fn connect_clipped_tab_click(this: &Rc<Self>) {
        let click = gtk::GestureClick::new();
        click.set_name(Some("based-clipped-tab-click"));
        click.set_button(gtk::gdk::BUTTON_PRIMARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        click.connect_pressed(move |_, n_press, x, y| {
            if n_press != 1 {
                return;
            }
            let Some(this) = weak.upgrade() else {
                return;
            };
            let Some(page) = tab_page_at(&this.tab_bar, x, y) else {
                return;
            };
            if this.tab_view.selected_page().as_ref() == Some(&page) {
                return;
            }
            if !is_tab_widget_partially_offscreen(&this.tab_bar, &page) {
                return;
            }
            let weak = Rc::downgrade(&this);
            let page_weak = page.downgrade();
            glib::idle_add_local_once(move || {
                let (Some(this), Some(page)) = (weak.upgrade(), page_weak.upgrade()) else {
                    return;
                };
                if this.tab_entry_for_page(&page).is_none() {
                    return;
                }
                if this.tab_view.selected_page().as_ref() != Some(&page) {
                    this.tab_view.set_selected_page(&page);
                }
            });
        });
        this.tab_bar.add_controller(click);
    }

    /// Dropping a file from an external file manager onto the tab bar or editor
    /// area opens it in a tab. Folders are rejected; text drags pass through to
    /// the editor untouched.
    fn connect_tab_area_file_drop(this: &Rc<Self>, tab_area: &gtk::Box) {
        let drop_target = gtk::DropTarget::new(
            gio::File::static_type(),
            gtk::gdk::DragAction::COPY | gtk::gdk::DragAction::MOVE,
        );
        drop_target.set_propagation_phase(gtk::PropagationPhase::Capture);
        drop_target.connect_motion(|_, _, _| gtk::gdk::DragAction::COPY);
        {
            let weak = Rc::downgrade(this);
            drop_target.connect_drop(move |_, value, _, _| {
                let Some(this) = weak.upgrade() else {
                    return false;
                };
                let Ok(file) = value.get::<gio::File>() else {
                    return false;
                };
                let Some(path) = file.path() else {
                    return false;
                };
                if path.is_dir() {
                    return false;
                }
                this.open_path_in_tab(&path, false);
                true
            });
        }
        tab_area.add_controller(drop_target);
    }

    fn open_tab_menu_at(self: &Rc<Self>, x: f64, y: f64) -> bool {
        let Some(page) = tab_page_at(&self.tab_bar, x, y) else {
            return false;
        };
        let Some(entry) = self.tab_entry_for_page(&page) else {
            return false;
        };
        self.open_tab_menu_for_entry(&entry, x, y)
    }

    #[cfg(test)]
    fn open_tab_menu_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, x: f64, y: f64) -> bool {
        self.open_tab_menu_for_entry(&TabEntryRef::Live(tab.clone()), x, y)
    }

    fn open_tab_menu_for_entry(self: &Rc<Self>, entry: &TabEntryRef, x: f64, y: f64) -> bool {
        let (ax, ay) = self
            .tab_bar
            .compute_point(
                &self.toolbar_view,
                &gtk::graphene::Point::new(x as f32, y as f32),
            )
            .map(|p| (p.x().round() as i32, p.y().round() as i32))
            .unwrap_or((x as i32, y as i32));
        self.open_tab_menu_for_rect(entry, gtk::gdk::Rectangle::new(ax, ay, 1, 1), false)
    }

    pub(super) fn open_active_tab_menu_at_title_point(self: &Rc<Self>, x: f64, y: f64) -> bool {
        let Some(tab) = self.try_active_tab() else {
            return false;
        };
        let (ax, ay) = self
            .title_box
            .compute_point(
                &self.toolbar_view,
                &gtk::graphene::Point::new(x as f32, y as f32),
            )
            .map(|p| (p.x().round() as i32, p.y().round() as i32))
            .unwrap_or((x as i32, y as i32));
        self.open_tab_menu_for_rect(
            &TabEntryRef::Live(tab),
            gtk::gdk::Rectangle::new(ax, ay, 1, 1),
            false,
        )
    }

    /// Return `true` when `(x, y)` inside `tab_view` lies over a tab content
    /// surface (editor, Markdown Preview, Diff Mode / Compare review panes
    /// including absent panes, Folder Compare list/empty state, or Folder
    /// Compare summary panes) rather than surrounding toolbars, headers, search
    /// bars, status bars, or scrollbars.
    fn view_point_in_content(&self, x: f64, y: f64) -> bool {
        let Some(picked) = self.tab_view.pick(x, y, gtk::PickFlags::DEFAULT) else {
            return false;
        };
        if ancestor_text_view(&self.tab_view, &picked).is_some() {
            return true;
        }
        let Some(tab) = self.try_active_tab() else {
            return false;
        };
        if let Some(compare) = tab.compare.borrow().clone() {
            if compare.review_active() {
                return compare
                    .diff_page
                    .borrow()
                    .as_ref()
                    .is_some_and(|diff| diff.is_content_widget(&picked));
            }
            if compare.summary_active() {
                return compare
                    .summary_page
                    .borrow()
                    .as_ref()
                    .is_some_and(|page| page.is_content_widget(&picked));
            }
            return compare
                .folder_page
                .borrow()
                .as_ref()
                .is_some_and(|page| page.is_content_widget(&picked));
        }
        if tab.diff_active() {
            return tab
                .diff_page()
                .is_some_and(|diff| diff.is_content_widget(&picked));
        }
        false
    }

    pub(super) fn open_active_tab_menu_at_view_point(self: &Rc<Self>, x: f64, y: f64) -> bool {
        if !self.view_point_in_content(x, y) {
            return false;
        }
        let Some(tab) = self.try_active_tab() else {
            return false;
        };
        let (ax, ay) = self
            .tab_view
            .compute_point(
                &self.toolbar_view,
                &gtk::graphene::Point::new(x as f32, y as f32),
            )
            .map(|p| (p.x().round() as i32, p.y().round() as i32))
            .unwrap_or((x as i32, y as i32));
        self.open_tab_menu_for_rect(
            &TabEntryRef::Live(tab),
            gtk::gdk::Rectangle::new(ax, ay, 1, 1),
            true,
        )
    }

    fn focused_content_target(&self) -> Option<FocusedContentTarget> {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window)?;
        if let Some(view) = ancestor_text_view(&self.tab_view, &focus) {
            return Some(FocusedContentTarget::TextView(view));
        }
        let tab = self.try_active_tab()?;
        let compare = tab.compare.borrow().clone()?;
        if compare.summary_active() {
            let page = compare.summary_page.borrow().clone()?;
            return page
                .is_focused_content_widget(&focus)
                .then_some(FocusedContentTarget::FolderCompareSummary(page));
        }
        if !compare.review_active() {
            let page = compare.folder_page.borrow().clone()?;
            return page
                .is_content_widget(&focus)
                .then_some(FocusedContentTarget::FolderCompareList(page));
        }
        None
    }

    pub(super) fn open_active_tab_menu_at_caret(self: &Rc<Self>) -> bool {
        let Some(target) = self.focused_content_target() else {
            return false;
        };
        let Some(tab) = self.try_active_tab() else {
            return false;
        };
        let (ax, ay) = match target {
            FocusedContentTarget::TextView(view) => {
                let buffer = view.buffer();
                let iter = buffer.iter_at_mark(&buffer.get_insert());
                let loc = view.iter_location(&iter);
                let (wx, wy) = view.buffer_to_window_coords(
                    gtk::TextWindowType::Widget,
                    loc.x(),
                    loc.y() + loc.height(),
                );
                let visible = view.visible_rect();
                let (min_x, min_y) = view.buffer_to_window_coords(
                    gtk::TextWindowType::Widget,
                    visible.x(),
                    visible.y(),
                );
                let (max_x, max_y) = view.buffer_to_window_coords(
                    gtk::TextWindowType::Widget,
                    visible.x() + visible.width(),
                    visible.y() + visible.height(),
                );
                let cx = wx.clamp(min_x, max_x.max(min_x));
                let cy = wy.clamp(min_y, max_y.max(min_y));
                view.compute_point(
                    &self.toolbar_view,
                    &gtk::graphene::Point::new(cx as f32, cy as f32),
                )
                .map(|p| (p.x().round() as i32, p.y().round() as i32))
                .unwrap_or((cx, cy))
            }
            FocusedContentTarget::FolderCompareList(page) => {
                page.tab_menu_anchor(&self.toolbar_view).unwrap_or((24, 24))
            }
            FocusedContentTarget::FolderCompareSummary(page) => {
                page.tab_menu_anchor(&self.toolbar_view).unwrap_or((24, 24))
            }
        };
        self.open_tab_menu_for_rect(
            &TabEntryRef::Live(tab),
            gtk::gdk::Rectangle::new(ax, ay, 1, 1),
            true,
        )
    }

    fn open_tab_menu_for_rect(
        self: &Rc<Self>,
        entry: &TabEntryRef,
        rect: gtk::gdk::Rectangle,
        pointer_corner: bool,
    ) -> bool {
        let entry_id = entry.id();
        let has_path = entry.canonical_path().is_some();
        let close_label = self.close_other_saved_tabs_label(entry_id);
        let show_switcher = self.tab_bar.is_overflowing();
        if !has_path && close_label.is_none() && !show_switcher {
            return false;
        }
        let prev_id = self.tab_popover_tab_id.get();
        if self.tab_popover.is_visible() {
            self.tab_popover.popdown();
            if prev_id == Some(entry_id) {
                return true;
            }
        }
        if let Some(prev_id) = prev_id
            && prev_id != entry_id
            && let Some(prev) = self.tab_entry_by_id(prev_id)
        {
            self.set_page_tooltip_enabled(prev.page(), prev.scratchpad().is_some(), true);
        }
        self.clear_alt_held_ui();
        self.tab_popover_tab_id.set(Some(entry_id));
        self.set_action_enabled("close-other-saved-tabs", close_label.is_some());
        let show_open_folder = self.update_tab_folder_action();
        if let Some(old_switcher) = self.tab_switcher.take() {
            self.tab_popover.remove_child(&old_switcher);
        }
        self.tab_popover.set_menu_model(Some(&menus::build_tab_menu(
            has_path,
            close_label,
            show_open_folder,
            show_switcher,
        )));
        if show_switcher {
            let switcher = self.build_tab_switcher();
            self.tab_popover
                .add_child(&switcher, menus::TAB_SWITCHER_ID);
            self.tab_switcher.replace(Some(switcher));
        }
        self.tab_popover.set_has_arrow(!pointer_corner);
        self.tab_popover.set_halign(if pointer_corner {
            gtk::Align::Start
        } else {
            gtk::Align::Fill
        });
        self.tab_popover.set_pointing_to(Some(&rect));
        crate::ui::popup_menu_popover(&self.tab_popover, None);
        true
    }

    fn close_other_saved_tabs_label(&self, keep_id: u64) -> Option<&'static str> {
        let mut can_close = false;
        let mut skips_pending_review = false;
        for entry in self
            .ordered_tab_entries()
            .into_iter()
            .filter(|entry| entry.id() != keep_id && entry.is_clean_saved_tab())
        {
            if entry.has_accepted_diff() {
                skips_pending_review = true;
            } else {
                can_close = true;
            }
            if can_close && skips_pending_review {
                return Some("Close other saved tabs without unconfirmed changes");
            }
        }
        can_close.then_some("Close other saved tabs")
    }

    fn tab_menu_path(&self) -> Option<PathBuf> {
        let entry = self.tab_entry_by_id(self.tab_popover_tab_id.get()?)?;
        entry.canonical_path()
    }

    fn tab_menu_folder(&self) -> Option<PathBuf> {
        self.tab_menu_path()?.parent().map(Path::to_path_buf)
    }

    fn update_tab_folder_action(&self) -> bool {
        let enabled = self.tab_menu_folder().is_some_and(|folder| {
            !self.explorer.is_shown()
                || self.explorer.root_folder().as_deref() != Some(folder.as_path())
        });
        self.set_action_enabled("open-tab-folder-in-sidebar", enabled);
        enabled
    }

    fn update_parent_folder_action(&self) {
        let enabled = self.explorer.is_shown()
            && self.window.visible_dialog().is_none()
            && self.explorer.parent_folder().is_some();
        self.set_action_enabled("parent-folder", enabled);
    }

    pub(super) fn open_tab_folder_in_sidebar(self: &Rc<Self>) {
        let Some(path) = self.tab_menu_path() else {
            return;
        };
        let Some(folder) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        if self.explorer.root_folder().as_deref() == Some(folder.as_path()) {
            self.set_explorer_visible(true);
        } else {
            self.set_explorer_folder(&folder);
        }
        if !self.explorer.is_shown()
            || self.explorer.root_folder().as_deref() != Some(folder.as_path())
        {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(this) = weak.upgrade()
                && this.explorer.root_folder().as_deref() == Some(folder.as_path())
            {
                this.explorer.focus_path_or_first_row(&path);
            }
        });
    }

    pub(super) fn close_other_saved_tabs(&self) {
        let Some(keep_id) = self
            .tab_popover_tab_id
            .get()
            .or_else(|| self.active_tab_entry_id())
        else {
            return;
        };
        let active_id = self.active_tab_entry_id();
        let to_close: Vec<TabEntryRef> = self
            .ordered_tab_entries()
            .into_iter()
            .filter(|entry| entry.id() != keep_id && entry.can_close_as_saved_tab())
            .collect();
        let active_will_close = active_id.is_some_and(|id| to_close.iter().any(|e| e.id() == id));
        // Close non-active entries first without switching focus, and suppress
        // intermediate materialization until we explicitly select `keep_id`.
        let prev_suppress = self.suppress_auto_materialize.replace(active_will_close);
        for entry in to_close {
            self.close_page_immediately(entry.page());
        }
        self.suppress_auto_materialize.set(prev_suppress);
        if active_will_close && let Some(keep_entry) = self.tab_entry_by_id(keep_id) {
            self.tab_view.set_selected_page(keep_entry.page());
        }
    }

    fn sync_tab_popover_tooltip(&self) {
        let enabled = !self.tab_popover.is_visible();
        if let Some(id) = self.tab_popover_tab_id.get()
            && let Some(entry) = self.tab_entry_by_id(id)
        {
            self.set_page_tooltip_enabled(entry.page(), entry.scratchpad().is_some(), enabled);
        }
    }

    /// Toggle `has-tooltip` on the `AdwTab` widget directly instead of clearing
    /// `AdwTabPage::tooltip`, because `AdwTab` falls back to showing the tab
    /// title as a tooltip whenever `AdwTabPage::tooltip` is empty.
    fn set_tab_widget_tooltip_enabled(&self, tab: &DocumentTab, enabled: bool) {
        self.set_page_tooltip_enabled(tab.page(), tab.scratchpad.get().is_some(), enabled);
    }

    fn set_page_tooltip_enabled(&self, page: &adw::TabPage, is_scratchpad: bool, enabled: bool) {
        let root = self.tab_bar.clone().upcast::<gtk::Widget>();
        if let Some(widget) = find_tab_widget(&root, page) {
            widget.set_has_tooltip(enabled && !is_scratchpad);
        }
    }

    fn sync_shell_tab_widget_classes(&self, shell: &TabShell) {
        let root = self.tab_bar.clone().upcast::<gtk::Widget>();
        if let Some(widget) = find_tab_widget(&root, &shell.page) {
            widget.remove_css_class("based-process-tab");
            if shell.is_read_only_file() {
                widget.add_css_class("based-read-only-tab");
            } else {
                widget.remove_css_class("based-read-only-tab");
            }
        }
    }

    fn sync_tab_widget_process_class(&self, tab: &DocumentTab) {
        let root = self.tab_bar.clone().upcast::<gtk::Widget>();
        if let Some(widget) = find_tab_widget(&root, tab.page()) {
            if tab.is_process_tab() {
                widget.add_css_class("based-process-tab");
            } else {
                widget.remove_css_class("based-process-tab");
            }
            if tab.scratchpad.get().is_none() && !tab.is_process_tab() && tab.flags.read_only.get()
            {
                widget.add_css_class("based-read-only-tab");
            } else {
                widget.remove_css_class("based-read-only-tab");
            }
        }
    }

    fn fill_open_menu(self: &Rc<Self>, entries: &[PathBuf]) {
        let scratchpads = self
            .open_scratchpad_row
            .get_or_init(|| self.build_scratchpad_row());
        if scratchpads.parent().is_some() {
            self.open_popover.remove_child(scratchpads);
        }
        let old_rows = std::mem::take(&mut *self.open_recent_rows.borrow_mut());
        for row in old_rows {
            if row.root.parent().is_some() {
                row.root.unparent();
            }
        }
        if let Some(row) = self.open_location_row.borrow().as_ref()
            && row.root.parent().is_some()
        {
            row.root.unparent();
        }
        self.open_popover
            .set_menu_model(Some(&menus::build_open_menu(entries)));

        if let Some(row) = self.open_location_row.borrow().as_ref() {
            let _ = self
                .open_popover
                .add_child(&row.root, menus::OPEN_LOCATION_ID);
        }

        let mut rows = Vec::with_capacity(entries.len());
        for (index, path) in entries.iter().enumerate() {
            let row = menus::build_recent_row(path);
            let _ = self
                .open_popover
                .add_child(&row.root, &menus::recent_row_id(index));

            let weak = Rc::downgrade(self);
            let open_path = path.clone();
            row.open.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_popover.popdown();
                    this.open_path_in_tab(&open_path, true);
                }
            });

            {
                let weak = Rc::downgrade(self);
                crate::ui::attach_right_click_copy_full_path(&row.open, path.clone(), move || {
                    if let Some(this) = weak.upgrade() {
                        this.flash_copy_button();
                        this.toast(ToastKind::Success, "Copied full path");
                    }
                });
            }

            let weak = Rc::downgrade(self);
            let delete_path = path.clone();
            row.trash.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.remove_recent_entry(&delete_path, index);
                }
            });
            rows.push(row);
        }
        *self.open_recent_rows.borrow_mut() = rows;
        let _ = self
            .open_popover
            .add_child(scratchpads, menus::SCRATCHPADS_ID);
    }

    fn remove_recent_entry(self: &Rc<Self>, path: &Path, index: usize) {
        self.remove_recent_path(path);
        if !self.open_popover.is_visible() {
            return;
        }
        let entries = self.recent_entries();
        self.fill_open_menu(&entries);
        let rows = self.open_recent_rows.borrow();
        let focus = index.min(rows.len().saturating_sub(1));
        if let Some(row) = rows.get(focus).cloned() {
            glib::idle_add_local_once(move || {
                crate::ui::focus_popover_menu_item(&row.open);
            });
        } else if let Some(location) = self.open_location_row.borrow().clone() {
            glib::idle_add_local_once(move || {
                crate::ui::focus_popover_menu_item(&location.entry);
            });
        }
    }

    /// Refresh the header button for the active tab.
    pub(super) fn update_diff_button(&self) {
        let Some(tab) = self.try_active_tab() else {
            return;
        };
        if tab.compare_active() {
            self.diff_button.set_sensitive(false);
            self.diff_button.set_tooltip_text(None);
            self.diff_button.add_css_class("flat");
            self.diff_button.remove_css_class("suggested-action");
            if !self.flash.is_active() {
                self.diff_button.set_label(REVIEW_LABEL);
            }
            return;
        }
        let differs = tab.refresh_baseline_differs(&self.store);

        let has_path = tab.doc.borrow().path().is_some();
        let has_baseline = tab.baseline_exists(&self.store);

        let diff_active = tab.diff_active();
        let is_scratchpad = tab.scratchpad.get().is_some();
        let suggested = !is_scratchpad && save_as_suggested(has_path);
        let sensitive = !tab.is_process_running()
            && !tab.process_log_active()
            && review_enabled(has_path, has_baseline, differs, diff_active);
        self.diff_button.set_sensitive(sensitive);

        if suggested {
            self.diff_button.remove_css_class("flat");
            self.diff_button.add_css_class("suggested-action");
        } else {
            self.diff_button.add_css_class("flat");
            self.diff_button.remove_css_class("suggested-action");
        }

        let (label, tooltip) = if is_scratchpad {
            (scratchpad_actions::SAVE_COPY_LABEL, None)
        } else if !has_path {
            (SAVE_AS_LABEL, None)
        } else if has_baseline {
            let tooltip = (!diff_active).then_some("Compare with baseline");
            (REVIEW_LABEL, tooltip)
        } else {
            (
                CREATE_LABEL,
                Some("Save current text as a baseline for later comparison"),
            )
        };

        self.diff_button.set_tooltip_text(tooltip);

        if !self.flash.is_active() {
            self.diff_button.set_label(label);
        }
    }

    fn record_user_edit_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        self.note_edit_for(tab);
        tab.flags.dirty.set(self.dirty_after_edit_for(tab));
        self.update_title_for(tab);
        self.enable_review_on_edit_for(tab);
        if tab.scratchpad.get().is_some() {
            self.schedule_scratchpad_save(tab);
        }
    }

    fn enable_review_on_edit_for(&self, tab: &DocumentTab) {
        if !tab.diff_active() && tab.baseline.borrow().key.is_some() {
            tab.set_baseline_differs(true);
            if self.is_active_tab(tab) {
                self.diff_button.set_sensitive(true);
            }
        }
    }

    pub(super) fn invalidate_all_baseline_caches(&self) {
        for tab in self.tabs.borrow().iter() {
            tab.invalidate_baseline_cache();
            tab.refresh_baseline_differs(&self.store);
        }
        self.refresh_explorer_diffs();
    }

    fn update_title_for(&self, tab: &DocumentTab) {
        tab.update_tab_page();
        self.sync_tab_widget_process_class(tab);
        self.sort_tabs_if_enabled();
        if self.tab_popover.is_visible() && self.tab_popover_tab_id.get() == Some(tab.id) {
            self.set_tab_widget_tooltip_enabled(tab, false);
        }
        if !self.is_active_tab(tab) {
            return;
        }
        if let Some(compare) = tab.compare.borrow().as_ref() {
            let name = compare.display_name();
            let title = format!("{}{name}", compare.title_prefix());
            self.window.remove_css_class(theme::DIRTY_CLASS);
            let icon_name = tab.tab_icon_name();
            match icon_name {
                Some(icon_name) => {
                    self.title_icon.set_icon_name(Some(icon_name));
                    self.title_icon.set_visible(true);
                }
                None => self.title_icon.set_visible(false),
            }
            self.title_label
                .set_markup(&title_markup(&title, None, None, icon_name.is_some()));
            self.subtitle_label.set_text("");
            self.subtitle_label.set_visible(false);
            self.title_box.set_tooltip_text(Some(&compare.tooltip()));
            self.window.set_title(Some(&format!("{title} — Based")));
            self.explorer.set_active_file(None);
            return;
        }
        let path = tab.doc.borrow().path().map(Path::to_path_buf);
        let name = tab.display_name();
        let is_scratchpad = tab.scratchpad.get().is_some();
        let is_dirty = tab.flags.dirty.get();
        let is_ro = tab.flags.read_only.get();
        if is_dirty {
            self.window.add_css_class(theme::DIRTY_CLASS);
        } else {
            self.window.remove_css_class(theme::DIRTY_CLASS);
        }
        let diff_marker = tab.diff_title_marker();
        let marker = title_marker(is_dirty, is_scratchpad);
        // Mirror the active tab's icon at the front of the header title;
        // hidden when the tab has none.
        let icon_name = tab.tab_icon_name();
        self.title_label.set_markup(&title_markup(
            &name,
            diff_marker,
            marker,
            icon_name.is_some(),
        ));
        match icon_name {
            Some(icon_name) => {
                self.title_icon.set_icon_name(Some(icon_name));
                self.title_icon.set_visible(true);
            }
            None => self.title_icon.set_visible(false),
        }
        if let Some(parent) = path.as_deref().and_then(Path::parent) {
            let dir = menus::display_directory(parent, &glib::home_dir());
            self.subtitle_label.set_text(&dir);
            self.subtitle_label.set_visible(true);
        } else {
            self.subtitle_label.set_text("");
            self.subtitle_label.set_visible(false);
        }
        self.update_title_tooltip();
        self.window
            .set_title(Some(&title_text(&name, diff_marker, marker, is_ro)));
        self.explorer.set_active_file(path.as_deref());
    }

    pub(super) fn lookup_simple_action(&self, name: &str) -> Option<gio::SimpleAction> {
        self.window
            .lookup_action(name)
            .and_then(|action| action.downcast::<gio::SimpleAction>().ok())
    }

    pub(super) fn set_action_enabled(&self, name: &str, enabled: bool) {
        if let Some(action) = self.lookup_simple_action(name) {
            action.set_enabled(enabled);
        }
    }

    fn update_title_tooltip(&self) {
        let tooltip = if self.tab_popover.is_visible() {
            None
        } else {
            self.try_active_tab().and_then(|tab| {
                tab.doc
                    .borrow()
                    .path()
                    .map(|path| path.display().to_string())
            })
        };
        self.title_label.set_tooltip_text(tooltip.as_deref());
        self.title_icon.set_tooltip_text(tooltip.as_deref());
        self.subtitle_label.set_tooltip_text(tooltip.as_deref());
    }

    fn dirty_after_edit_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) -> bool {
        if tab.doc.borrow().path().is_none() && tab.scratchpad.get().is_none() {
            return tab.editor_buffer.char_count() > 0;
        }
        self.schedule_dirty_check_for(tab);
        true
    }

    fn schedule_dirty_check_for(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        if tab.flags.dirty_check_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::idle_add_local_once(move || {
            let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            tab.flags.dirty_check_pending.set(false);
            this.settle_dirty_for(&tab);
        });
    }

    fn settle_dirty_for(&self, tab: &DocumentTab) {
        let (dirty, differs) = {
            let doc = tab.doc.borrow();
            if doc.path().is_none() && tab.scratchpad.get().is_none() {
                return;
            }
            tab.status_state.measure(
                || tab.buffer_text(),
                |text, _| {
                    (
                        tab.editor_buffer.char_count() as usize != doc.saved_chars()
                            || doc.differs_from(text),
                        tab.baseline_differs_from(text),
                    )
                },
            )
        };
        if tab.flags.dirty.replace(dirty) != dirty {
            self.update_title_for(tab);
        }
        if tab.set_baseline_differs(differs) && self.is_active_tab(tab) {
            self.update_diff_button();
        }
    }

    pub(super) fn open_run_script_dialog(
        self: &Rc<Self>,
        initial_preset: Option<(PathBuf, String)>,
    ) {
        let current_file = self.active_tab().doc.borrow().path().map(Path::to_path_buf);
        let sidebar_root = self.explorer.root_folder();
        let weak_docs = Rc::downgrade(self);
        let weak_script = Rc::downgrade(self);
        let weak_stream = Rc::downgrade(self);
        let weak_pins = Rc::downgrade(self);
        crate::ui::run_script_dialog::present(
            &self.window,
            current_file,
            sidebar_root,
            self.behavior.borrow().clone().remember_recent,
            initial_preset,
            move || {
                if let Some(this) = weak_docs.upgrade() {
                    this.open_reference_tab("scripts.md", include_str!("../../docs/scripts.md"));
                }
            },
            move |path| {
                if let Some(this) = weak_script.upgrade() {
                    this.open_path_in_tab(path, false);
                }
            },
            move |launch| {
                if let Some(this) = weak_stream.upgrade() {
                    this.launch_streaming_script(launch);
                }
            },
            move || {
                if let Some(this) = weak_pins.upgrade() {
                    this.refresh_pinned_scripts();
                }
            },
        );
    }

    fn pinned_script_presets(&self) -> Vec<(PathBuf, String)> {
        if !self.persist_settings {
            return Vec::new();
        }
        crate::core::script_state::ScriptStateStore::default()
            .load()
            .pinned_presets()
            .into_iter()
            .filter(|(path, _)| path.is_file())
            .collect()
    }

    pub(super) fn refresh_pinned_scripts(&self) {
        let running = self.any_streaming_script_running();
        let has_pending_stderr = self.has_pending_stderr();
        let visible = running || has_pending_stderr || !self.pinned_script_presets().is_empty();
        for tab in self.tabs.borrow().iter() {
            tab.status.set_pinned_scripts_visible(visible);
            tab.status.set_pinned_scripts_running(running);
            tab.status.set_pinned_scripts_warning(has_pending_stderr);
        }
        self.sync_open_pinned_popover_refresh();
    }

    fn refresh_pinned_scripts_for(&self, tab: &DocumentTab) {
        let running = self.any_streaming_script_running();
        let has_pending_stderr = self.has_pending_stderr();
        let visible = running || has_pending_stderr || !self.pinned_script_presets().is_empty();
        tab.status.set_pinned_scripts_visible(visible);
        tab.status.set_pinned_scripts_running(running);
        tab.status.set_pinned_scripts_warning(has_pending_stderr);
    }

    fn collect_pinned_popover_scripts(&self) -> Vec<(PathBuf, String)> {
        let mut script_entries = self.pinned_script_presets();
        for running_key in self.running_streaming_script_presets() {
            let canon = crate::core::script_state::canonical_script_key(&running_key.0);
            if !script_entries.iter().any(|(p, name)| {
                crate::core::script_state::canonical_script_key(p) == canon
                    && name == &running_key.1
            }) {
                script_entries.push(running_key);
            }
        }
        script_entries
    }

    fn live_pinned_row_state(&self, key: &(PathBuf, String)) -> &'static str {
        if self.is_streaming_script_preset_running(&key.0, &key.1) {
            "running"
        } else {
            "idle"
        }
    }

    fn is_open_pinned_popover_stale(&self, open: &OpenPinnedPopover) -> bool {
        let live_stderr_ids: Vec<u64> = self
            .pending_stderr_runs
            .borrow()
            .iter()
            .map(|entry| entry.borrow().id())
            .collect();
        if open.shown_stderr_ids != live_stderr_ids {
            return true;
        }
        let live_scripts = self.collect_pinned_popover_scripts();
        if open.shown_scripts != live_scripts {
            return true;
        }
        let rows = self.pinned_popover_rows.borrow();
        for key in &open.shown_scripts {
            let displayed = rows
                .get(key)
                .and_then(|row| row.status.visible_child_name());
            if displayed.as_deref() != Some(self.live_pinned_row_state(key)) {
                return true;
            }
        }
        false
    }

    fn sync_open_pinned_popover_refresh(&self) {
        let (refresh_btn, stale) = {
            let open = self.open_pinned_popover.borrow();
            let Some(open) = open.as_ref() else {
                return;
            };
            (
                open.refresh_btn.clone(),
                self.is_open_pinned_popover_stale(open),
            )
        };
        set_popover_refresh_active(&refresh_btn, stale);
    }

    fn sync_pinned_row(&self, key: &(PathBuf, String)) {
        {
            let rows = self.pinned_popover_rows.borrow();
            let Some(row) = rows.get(key) else {
                return;
            };
            let state = self.live_pinned_row_state(key);
            // Keep a row that was already showing "Running…" visually frozen while
            // the popover stays open so it cannot silently flip into a launch row
            // right before the user clicks to stop it.
            if !(state == "idle" && row.status.visible_child_name().as_deref() == Some("running")) {
                row.status.set_visible_child_name(state);
            }
        }
        self.sync_open_pinned_popover_refresh();
    }

    fn open_pinned_scripts_popover(self: &Rc<Self>, button: &gtk::Button) {
        let popover = gtk::Popover::new();
        popover.set_position(gtk::PositionType::Top);
        popover.add_css_class("based-trim-popover");
        popover.add_css_class("based-pinned-popover");
        popover.set_parent(button);
        popover.set_autohide(true);

        if !self.populate_pinned_scripts_popover(&popover, "") {
            popover.unparent();
            self.refresh_pinned_scripts();
            return;
        }

        button.set_tooltip_text(None);
        Self::connect_popover_focus(self, &popover, self.focus_action_chosen.clone());
        let btn_weak = button.downgrade();
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |pop| {
            let running = if let Some(this) = weak.upgrade() {
                this.pinned_popover_rows.borrow_mut().clear();
                this.open_pinned_popover.borrow_mut().take();
                this.any_streaming_script_running()
            } else {
                false
            };
            if let Some(btn) = btn_weak.upgrade() {
                btn.set_tooltip_text(Some(if running { "Running…" } else { "Run script" }));
            }
            let pop_weak = pop.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(pop) = pop_weak.upgrade() {
                    pop.unparent();
                }
            });
        });
        popover.popup();
    }

    fn populate_pinned_scripts_popover(
        self: &Rc<Self>,
        popover: &gtk::Popover,
        initial_filter: &str,
    ) -> bool {
        let pending_stderr: Vec<Rc<RefCell<script_actions::BackgroundRunShared>>> =
            self.pending_stderr_runs.borrow().clone();
        let script_entries = self.collect_pinned_popover_scripts();
        if pending_stderr.is_empty() && script_entries.is_empty() {
            self.pinned_popover_rows.borrow_mut().clear();
            self.open_pinned_popover.borrow_mut().take();
            return false;
        }

        self.pinned_popover_rows.borrow_mut().clear();
        self.open_pinned_popover.borrow_mut().take();
        let shown_stderr_ids: Vec<u64> = pending_stderr
            .iter()
            .map(|entry| entry.borrow().id())
            .collect();
        let shown_scripts = script_entries.clone();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        let header_overlay = gtk::Overlay::new();
        let pinned_header = crate::ui::popover_header_label("Run Script");
        pinned_header.set_margin_bottom(2);
        let refresh_icon = gtk::Image::from_icon_name("view-refresh-symbolic");
        refresh_icon.set_pixel_size(12);
        let refresh_btn = gtk::Button::new();
        refresh_btn.set_child(Some(&refresh_icon));
        refresh_btn.add_css_class("flat");
        refresh_btn.add_css_class("circular");
        refresh_btn.add_css_class("based-popover-refresh");
        refresh_btn.set_halign(gtk::Align::End);
        refresh_btn.set_valign(gtk::Align::Center);
        set_popover_refresh_active(&refresh_btn, false);
        header_overlay.set_child(Some(&pinned_header));
        header_overlay.add_overlay(&refresh_btn);
        content.append(&header_overlay);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let has_scripts = !script_entries.is_empty();
        let list_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let stderr_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list_box.append(&stderr_box);

        let stderr_section_sep = has_scripts.then(|| {
            let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
            // Status-bar CSS adds 2px top / 4px bottom margins; adding 2px
            // here plus 2px box spacing gives a symmetric 6px above and below.
            sep.set_margin_top(2);
            sep.set_visible(!pending_stderr.is_empty());
            list_box.append(&sep);
            sep
        });

        let remaining_stderr = Rc::new(Cell::new(pending_stderr.len()));
        let mut first_stderr_btn: Option<gtk::Button> = None;
        let mut stderr_rows: Vec<(gtk::Overlay, gtk::Button, gtk::Button)> =
            Vec::with_capacity(pending_stderr.len());

        for shared in pending_stderr {
            let (row_overlay, row_btn, dismiss_btn) = self.append_pending_stderr_row(
                popover,
                &stderr_box,
                stderr_section_sep.as_ref(),
                &remaining_stderr,
                has_scripts,
                shared,
            );
            if first_stderr_btn.is_none() {
                first_stderr_btn = Some(row_btn.clone());
            }
            stderr_rows.push((row_overlay, row_btn, dismiss_btn));
        }

        let mut filterable_rows: Vec<(gtk::Button, String, String)> =
            Vec::with_capacity(script_entries.len());

        for (script_path, preset_name) in script_entries {
            let key = (script_path.clone(), preset_name.clone());
            let script_name = crate::core::scripts::inspect_script(&script_path).display_name();

            let row_btn = gtk::Button::new();
            row_btn.add_css_class("flat");
            row_btn.set_hexpand(true);
            row_btn.set_halign(gtk::Align::Fill);

            let labels = gtk::Box::new(gtk::Orientation::Vertical, 1);
            let preset_label = gtk::Label::new(Some(&preset_name));
            preset_label.set_xalign(0.0);
            preset_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            preset_label.set_max_width_chars(36);
            let attrs = gtk::pango::AttrList::new();
            attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
            preset_label.set_attributes(Some(&attrs));
            labels.append(&preset_label);

            let status = pinned_script_status(&script_name);
            labels.append(&status);

            row_btn.set_child(Some(&labels));

            {
                let weak = Rc::downgrade(self);
                let pop_weak = popover.downgrade();
                let status_weak = status.downgrade();
                let path = script_path.clone();
                let preset = preset_name.clone();
                row_btn.connect_clicked(move |_| {
                    let Some(this) = weak.upgrade() else {
                        return;
                    };
                    let was_running_row = status_weak
                        .upgrade()
                        .and_then(|s| s.visible_child_name())
                        .as_deref()
                        == Some("running");
                    if this.stop_streaming_script_preset(&path, &preset) {
                        if let Some(pop) = pop_weak.upgrade() {
                            pop.popdown();
                        }
                        return;
                    }
                    // If the row was showing "Running…" when clicked, the
                    // script finished while the popover was open; dismiss
                    // without starting a new run.
                    if was_running_row {
                        if let Some(pop) = pop_weak.upgrade() {
                            pop.popdown();
                        }
                        return;
                    }
                    if let Some(pop) = pop_weak.upgrade() {
                        pop.popdown();
                    }
                    let current_file = this.active_tab().doc.borrow().path().map(Path::to_path_buf);
                    let sidebar_root = this.explorer.root_folder();
                    let weak_toast = Rc::downgrade(&this);
                    let weak_stream = Rc::downgrade(&this);
                    crate::ui::run_script_dialog::run_pinned_preset(
                        &this.window,
                        path.clone(),
                        preset.clone(),
                        current_file,
                        sidebar_root,
                        move |kind, msg| {
                            if let Some(this) = weak_toast.upgrade() {
                                this.toast(kind, msg);
                            }
                        },
                        move |launch| {
                            if let Some(this) = weak_stream.upgrade() {
                                this.launch_streaming_script(launch);
                            }
                        },
                    );
                });
            }

            {
                let weak = Rc::downgrade(self);
                let pop_weak = popover.downgrade();
                let path = script_path.clone();
                let preset = preset_name.clone();
                let right_click = gtk::GestureClick::new();
                right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
                right_click.connect_released(move |gesture, _, _, _| {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    if let Some(pop) = pop_weak.upgrade() {
                        pop.popdown();
                    }
                    if let Some(this) = weak.upgrade() {
                        this.open_run_script_dialog(Some((path.clone(), preset.clone())));
                    }
                });
                row_btn.add_controller(right_click);
            }

            filterable_rows.push((
                row_btn.clone(),
                preset_name.to_lowercase(),
                script_name.to_lowercase(),
            ));

            self.pinned_popover_rows.borrow_mut().insert(
                key.clone(),
                PinnedRowWidgets {
                    #[cfg(test)]
                    row_btn: row_btn.clone(),
                    status,
                },
            );
            self.sync_pinned_row(&key);

            list_box.append(&row_btn);
        }

        let empty_label = gtk::Label::new(Some("No matching scripts"));
        empty_label.add_css_class("dim-label");
        empty_label.add_css_class("caption");
        empty_label.set_margin_top(6);
        empty_label.set_margin_bottom(6);
        empty_label.set_visible(false);
        list_box.append(&empty_label);

        let list_max_height = crate::ui::popover_max_list_height(&self.window, 140);
        let list_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_height(list_max_height)
            .child(&list_box)
            .build();
        content.append(&list_scroller);

        let filter_entry = gtk::Entry::new();
        filter_entry.set_placeholder_text(Some("Filter"));
        filter_entry.set_margin_top(4);
        filter_entry.set_visible(has_scripts);
        content.append(&filter_entry);

        let filterable_rows = Rc::new(filterable_rows);
        let min_width_floor = Rc::new(Cell::new(0));
        {
            let rows = filterable_rows.clone();
            let empty = empty_label.clone();
            let content = content.clone();
            let list_box = list_box.clone();
            let list_scroller = list_scroller.clone();
            let min_width_floor = min_width_floor.clone();
            filter_entry.connect_changed(move |entry| {
                crate::ui::ratchet_min_width(&content, &min_width_floor);
                let query = entry.text().trim().to_lowercase();
                let mut any_visible = false;
                for (btn, primary_lower, secondary_lower) in rows.iter() {
                    let visible = query.is_empty()
                        || primary_lower.contains(&query)
                        || secondary_lower.contains(&query);
                    btn.set_visible(visible);
                    if visible {
                        any_visible = true;
                    }
                }
                empty.set_visible(!any_visible);
                sync_pinned_list_scroller_policy(&list_box, &list_scroller, list_max_height);
            });
        }
        {
            let rows = filterable_rows.clone();
            filter_entry.connect_activate(move |_| {
                if let Some((btn, _, _)) = rows.iter().find(|(btn, _, _)| btn.is_visible()) {
                    btn.emit_clicked();
                }
            });
        }
        {
            let entry_weak = filter_entry.downgrade();
            let pop_weak = popover.downgrade();
            let keys = gtk::EventControllerKey::new();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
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
            filter_entry.add_controller(keys);
        }

        // Keyboard navigation across the popover:
        // - Up/Down step row-by-row with wraparound.
        // - Left/Right are near-aliases for Up/Down (preserving text caret
        //   movement inside Filter until its start/end boundary, and stepping
        //   between a stderr row and its dismiss button).
        // - Home/End jump to the first/last row when outside Filter.
        // - Delete dismisses a focused pending-stderr row.
        {
            let refresh_btn = refresh_btn.clone();
            let stderr_rows = Rc::new(stderr_rows);
            let script_rows = filterable_rows;
            let filter_entry = filter_entry.clone();
            let nav_keys = gtk::EventControllerKey::new();
            nav_keys.set_name(Some("based-pinned-popover-nav"));
            nav_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            nav_keys.connect_key_pressed(move |_, key, _, modifiers| {
                if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) {
                    return glib::Propagation::Proceed;
                }
                if key == gtk::gdk::Key::F5
                    && refresh_btn.is_sensitive()
                    && refresh_btn.is_focusable()
                {
                    refresh_btn.emit_clicked();
                    return glib::Propagation::Stop;
                }
                if matches!(key, gtk::gdk::Key::Delete | gtk::gdk::Key::KP_Delete) {
                    for (row_box, row_btn, dismiss_btn) in stderr_rows.iter() {
                        if row_box.get_visible() && (row_btn.is_focus() || dismiss_btn.is_focus()) {
                            dismiss_btn.emit_clicked();
                            return glib::Propagation::Stop;
                        }
                    }
                    return glib::Propagation::Proceed;
                }

                let mut rows: Vec<Vec<gtk::Widget>> = Vec::new();
                if refresh_btn.is_sensitive() && refresh_btn.is_focusable() {
                    rows.push(vec![refresh_btn.clone().upcast()]);
                }
                for (row_box, row_btn, dismiss_btn) in stderr_rows.iter() {
                    if row_box.get_visible() {
                        rows.push(vec![row_btn.clone().upcast(), dismiss_btn.clone().upcast()]);
                    }
                }
                for (btn, _, _) in script_rows.iter() {
                    if btn.get_visible() && btn.is_sensitive() {
                        rows.push(vec![btn.clone().upcast()]);
                    }
                }
                if filter_entry.get_visible() {
                    rows.push(vec![filter_entry.clone().upcast()]);
                }
                crate::ui::handle_row_grid_navigation(&rows, key, modifiers)
            });
            content.add_controller(nav_keys);
        }

        if has_scripts && !initial_filter.is_empty() {
            filter_entry.set_text(initial_filter);
        }

        {
            let weak = Rc::downgrade(self);
            let pop_weak = popover.downgrade();
            let entry_weak = filter_entry.downgrade();
            refresh_btn.connect_clicked(move |_| {
                let (Some(this), Some(pop)) = (weak.upgrade(), pop_weak.upgrade()) else {
                    return;
                };
                let filter_text = entry_weak
                    .upgrade()
                    .map(|e| e.text().to_string())
                    .unwrap_or_default();
                if !this.populate_pinned_scripts_popover(&pop, &filter_text) {
                    pop.popdown();
                }
            });
        }

        *self.open_pinned_popover.borrow_mut() = Some(OpenPinnedPopover {
            refresh_btn,
            shown_stderr_ids,
            shown_scripts,
        });

        crate::ui::clear_initial_popover_prelight(&content);
        popover.set_child(Some(&content));
        // Sync after attaching: the detached build-time measure can understate
        // the list height, leaving the uncapped policy in place until the
        // first filter change appears to shrink the popover.
        sync_pinned_list_scroller_policy(&list_box, &list_scroller, list_max_height);
        let focus_target: Option<gtk::Widget> = if has_scripts {
            Some(filter_entry.upcast())
        } else {
            first_stderr_btn.map(glib::object::Cast::upcast)
        };
        if let Some(target) = focus_target {
            let target_weak = target.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(widget) = target_weak.upgrade() {
                    crate::ui::focus_popover_menu_item(&widget);
                    if let Some(entry) = widget.downcast_ref::<gtk::Entry>() {
                        entry.set_position(-1);
                    }
                }
            });
        }
        true
    }

    fn append_pending_stderr_row(
        self: &Rc<Self>,
        popover: &gtk::Popover,
        list_box: &gtk::Box,
        section_sep: Option<&gtk::Separator>,
        remaining_stderr: &Rc<Cell<usize>>,
        has_scripts: bool,
        shared: Rc<RefCell<script_actions::BackgroundRunShared>>,
    ) -> (gtk::Overlay, gtk::Button, gtk::Button) {
        let (run_id, display_name, time_str) = {
            let s = shared.borrow();
            (s.id(), s.display_name(), s.stderr_time())
        };
        let row_overlay = gtk::Overlay::new();
        row_overlay.add_css_class("based-overlay-row");

        let row_btn = gtk::Button::new();
        row_btn.add_css_class("flat");
        row_btn.set_hexpand(true);
        row_btn.set_halign(gtk::Align::Fill);

        let labels = gtk::Box::new(gtk::Orientation::Vertical, 1);
        // Reserve room for the overlaid circular close button so text never
        // runs underneath it.
        labels.set_margin_end(30);
        let title_label = gtk::Label::new(Some(&display_name));
        title_label.set_xalign(0.0);
        title_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title_label.set_max_width_chars(32);
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
        title_label.set_attributes(Some(&attrs));
        labels.append(&title_label);

        let sub_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let sub_label = gtk::Label::new(Some("View stderr"));
        sub_label.set_xalign(0.0);
        sub_label.add_css_class("caption");
        sub_label.add_css_class("warning");
        sub_box.append(&sub_label);
        if let Some(time) = time_str {
            let time_label = gtk::Label::new(Some(&format!(" ({time})")));
            time_label.set_xalign(0.0);
            time_label.add_css_class("caption");
            time_label.add_css_class("dim-label");
            sub_box.append(&time_label);
        }
        labels.append(&sub_box);

        row_btn.set_child(Some(&labels));

        {
            let weak = Rc::downgrade(self);
            let pop_weak = popover.downgrade();
            let shared = Rc::clone(&shared);
            row_btn.connect_clicked(move |_| {
                if let Some(pop) = pop_weak.upgrade() {
                    pop.popdown();
                }
                if let Some(this) = weak.upgrade() {
                    this.promote_background_script(&shared);
                }
            });
        }

        let dismiss_btn = gtk::Button::from_icon_name("window-close-symbolic");
        dismiss_btn.add_css_class("flat");
        dismiss_btn.add_css_class("circular");
        dismiss_btn.set_halign(gtk::Align::End);
        dismiss_btn.set_valign(gtk::Align::Center);
        dismiss_btn.set_margin_end(4);
        {
            let weak = Rc::downgrade(self);
            let pop_weak = popover.downgrade();
            let row_weak = row_overlay.downgrade();
            let row_btn_weak = row_btn.downgrade();
            let dismiss_weak = dismiss_btn.downgrade();
            let list_weak = list_box.downgrade();
            let sep_weak = section_sep.map(glib::object::ObjectExt::downgrade);
            let remaining = Rc::clone(remaining_stderr);
            dismiss_btn.connect_clicked(move |_| {
                let had_focus = row_btn_weak.upgrade().is_some_and(|w| w.is_focus())
                    || dismiss_weak.upgrade().is_some_and(|w| w.is_focus());
                let next_focus: Option<gtk::Widget> = if had_focus
                    && let (Some(row), Some(list)) = (row_weak.upgrade(), list_weak.upgrade())
                {
                    let mut after = row.next_sibling();
                    let mut found = None;
                    while let Some(sib) = after {
                        if sib.get_visible()
                            && let Some(first) = sib.first_child()
                        {
                            found = Some(first);
                            break;
                        }
                        after = sib.next_sibling();
                    }
                    if found.is_none() {
                        let mut before = row.prev_sibling();
                        while let Some(sib) = before {
                            if sib.get_visible()
                                && let Some(first) = sib.first_child()
                            {
                                found = Some(first);
                                break;
                            }
                            before = sib.prev_sibling();
                        }
                    }
                    if found.is_none() {
                        let mut sib = list.next_sibling();
                        while let Some(w) = sib {
                            if w.get_visible() && w.is_sensitive() && w.is_focusable() {
                                found = Some(w);
                                break;
                            }
                            sib = w.next_sibling();
                        }
                    }
                    found
                } else {
                    None
                };

                if let Some(this) = weak.upgrade() {
                    if let Some(open) = this.open_pinned_popover.borrow_mut().as_mut() {
                        open.shown_stderr_ids.retain(|id| *id != run_id);
                    }
                    this.dismiss_pending_stderr(run_id);
                }
                if let Some(row) = row_weak.upgrade() {
                    row.set_visible(false);
                }
                let left = remaining.get().saturating_sub(1);
                remaining.set(left);
                if left == 0 {
                    if let Some(sep) = sep_weak.as_ref().and_then(glib::WeakRef::upgrade) {
                        sep.set_visible(false);
                    }
                    if !has_scripts && let Some(pop) = pop_weak.upgrade() {
                        pop.popdown();
                        return;
                    }
                }
                if let Some(target) = next_focus {
                    crate::ui::focus_popover_menu_item(&target);
                }
            });
        }

        {
            let dismiss_weak = dismiss_btn.downgrade();
            let right_click = gtk::GestureClick::new();
            right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
            right_click.connect_released(move |gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(btn) = dismiss_weak.upgrade() {
                    btn.emit_clicked();
                }
            });
            row_overlay.add_controller(right_click);
        }

        row_overlay.set_child(Some(&row_btn));
        row_overlay.add_overlay(&dismiss_btn);
        list_box.append(&row_overlay);
        (row_overlay, row_btn, dismiss_btn)
    }

    fn toast(&self, kind: ToastKind, message: &str) {
        let toast = toast::new(kind, message);
        toast.set_timeout(4);
        #[cfg(test)]
        self.last_toast.replace(Some(toast.clone()));
        self.toast_overlay.add_toast(toast);
    }

    fn show_error(&self, heading: &str, body: &str) {
        dialogs::ask(
            &self.window,
            heading,
            body,
            &[Response::new("close", "Close")],
            "close",
            "close",
            |_| {},
        );
    }

    fn current_document(&self) -> Option<CurrentDocument> {
        let tab = self.try_active_tab()?;
        if let Some(pad) = tab.scratchpad.get() {
            return Some(CurrentDocument::Scratchpad(pad));
        }
        if let Some(path) = tab.canonical_path() {
            return Some(CurrentDocument::File(LinkTarget {
                path,
                text: tab.current_text(),
                dirty: tab.flags.dirty.get(),
                diff_active: tab.diff_active() || tab.has_accepted_diff(),
            }));
        }
        Some(CurrentDocument::Untitled(tab.display_name()))
    }

    pub(super) fn short_editor_selection(&self) -> Option<String> {
        let tab = self.try_active_tab()?;
        if tab.diff_active() {
            return None;
        }
        let (start, end) = tab.editor_buffer.selection_bounds()?;
        let text = tab.editor_buffer.text(&start, &end, false);
        let s = text.as_str();
        if s.is_empty() || s.contains(['\n', '\r', '\u{2029}']) || s.chars().count() > 256 {
            return None;
        }
        Some(s.to_string())
    }

    fn current_match_range(
        tab: &DocumentTab,
        line: usize,
        column: usize,
        query: &MatchQuery,
    ) -> Option<(gtk::TextIter, gtk::TextIter)> {
        let line_idx = i32::try_from(line.checked_sub(1)?).ok()?;
        let buffer = &tab.editor_buffer;
        if line_idx >= buffer.line_count() {
            return None;
        }
        let start = buffer.iter_at_line(line_idx)?;
        let mut end = start;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        let line_text = buffer.text(&start, &end, false);
        let end_column = query.match_end_at(&line_text, column)?;
        Some((
            buffer.iter_at_line_offset(line_idx, column as i32)?,
            buffer.iter_at_line_offset(line_idx, end_column as i32)?,
        ))
    }

    fn finish_search_jump_for(&self, tab: &DocumentTab, jump: SearchJump) -> bool {
        let Some((start, end)) =
            Self::current_match_range(tab, jump.line, jump.column, &jump.query)
        else {
            (jump.on_stale)();
            self.toast(ToastKind::Warning, "Aborted stale search");
            return false;
        };
        tab.editor_buffer.select_range(&end, &start);
        let mark = tab.editor_buffer.get_insert();
        tab.editor_view.scroll_to_mark(&mark, 0.2, true, 0.0, 0.35);
        let view = tab.editor_view.downgrade();
        let buffer = tab.editor_buffer.downgrade();
        glib::idle_add_local_once(move || {
            if let (Some(view), Some(buffer)) = (view.upgrade(), buffer.upgrade()) {
                let mark = buffer.get_insert();
                view.scroll_to_mark(&mark, 0.2, true, 0.0, 0.35);
            }
        });
        true
    }

    /// Open a Find in Files match: focus the existing tab or open a new tab,
    /// then jump to the match when the target editor is available.
    pub(super) fn open_search_match(self: &Rc<Self>, path: &Path, jump: SearchJump) -> bool {
        if let Ok(canonical) = path.canonicalize() {
            if let Some(shell) = self.shell_for_canonical_path(&canonical) {
                self.tab_view.set_selected_page(&shell.page);
                self.window.present();
                if let Some(target) = self.tab_for_canonical_path(&canonical) {
                    if target.diff_active() {
                        self.toast(
                            ToastKind::Info,
                            "Leave Diff Mode to jump to the search match",
                        );
                        return false;
                    }
                    let jumped = self.finish_search_jump_for(&target, jump);
                    if jumped {
                        target.editor_view.grab_focus();
                    }
                    return jumped;
                }
                return false;
            }
            if let Some(target) = self.tab_for_canonical_path(&canonical) {
                self.tab_view.set_selected_page(target.page());
                self.window.present();
                if target.doc.borrow().path() != Some(canonical.as_path()) {
                    return false;
                }
                if target.diff_active() {
                    self.toast(
                        ToastKind::Info,
                        "Leave Diff Mode to jump to the search match",
                    );
                    return false;
                }
                let jumped = self.finish_search_jump_for(&target, jump);
                if jumped {
                    target.editor_view.grab_focus();
                }
                return jumped;
            }
        }
        self.open_path_in_tab_then(path, false, move |this, tab| {
            this.finish_search_jump_for(tab, jump);
        });
        false
    }

    /// Open a clean, strictly read-only tab displaying built-in reference
    /// documentation, focusing the existing tab if the same reference
    /// document is already open. The text is embedded rather than backed by
    /// a file, so (like process-output tabs) it cannot be unlocked via
    /// `Alt+R` or the MODE popover; a real `scripts.md` file opened from
    /// disk is an ordinary document instead.
    pub(super) fn open_reference_tab(self: &Rc<Self>, title: &str, text: &str) {
        let existing = self.tabs.borrow().iter().find_map(|tab| {
            let matches = tab.doc.borrow().path().is_none()
                && tab.untitled_name.borrow().as_deref() == Some(title)
                && tab.flags.read_only.get()
                && tab.flags.locked_read_only.get()
                && !tab.flags.dirty.get();
            matches.then(|| tab.clone())
        });
        if let Some(tab) = existing {
            self.tab_view.set_selected_page(tab.page());
            self.window.present();
            if tab.markdown_active()
                && let Some(md) = tab.markdown_page()
            {
                md.view.grab_focus();
            } else {
                tab.editor_view.grab_focus();
            }
            return;
        }
        let (tab, is_new) = match self.try_active_tab() {
            Some(tab) if tab.is_empty_untitled() => (tab, false),
            _ => (
                self.create_tab_with_key(|id| TabSortKey::for_name(title, id)),
                true,
            ),
        };
        tab.doc
            .borrow_mut()
            .set_line_ending(detect_line_ending(text));
        *tab.untitled_name.borrow_mut() = Some(title.to_string());
        self.clear_edit_for(&tab);
        tab.set_editor_text(text);
        tab.flags.dirty.set(false);
        tab.flags.locked_read_only.set(true);
        self.set_read_only_for(&tab, true);
        tab.sync_mode_menu();
        tab.reset_cursor_to_top();
        self.update_title_for(&tab);
        if is_new {
            self.tab_view.set_selected_page(tab.page());
        }
        self.update_diff_button();
        self.update_status_for(&tab);
        self.window.present();
        if tab.is_markdown() {
            self.enter_markdown_preview_for(&tab);
        } else {
            self.sync_markdown_action();
            self.update_file_actions();
            tab.editor_view.grab_focus();
        }
    }

    #[cfg(test)]
    fn open_path(self: &Rc<Self>, path: &Path) {
        self.open_path_in_tab(path, true);
    }

    #[cfg(test)]
    fn persist(&self, path: Option<&Path>) -> Result<(), String> {
        let destination = path
            .map(crate::core::fsutil::SaveTarget::observe)
            .transpose()
            .map_err(|err| err.to_string())?;
        self.persist_for(&self.active_tab(), destination.as_ref())
    }

    #[cfg(test)]
    fn save_then(self: &Rc<Self>, then: Option<crate::core::pending::PendingAction>) {
        let tab = self.active_tab();
        self.save_then_for(&tab, then);
    }

    #[cfg(test)]
    fn save_as_path(
        self: &Rc<Self>,
        path: &Path,
        then: Option<crate::core::pending::PendingAction>,
    ) {
        let tab = self.active_tab();
        self.save_as_path_for(&tab, path, then);
    }

    #[cfg(test)]
    fn rename_file(&self, input: &str) {
        self.rename_file_for(&self.active_tab(), input);
    }

    #[cfg(test)]
    fn create_baseline(self: &Rc<Self>) {
        let tab = self.active_tab();
        self.create_baseline_for(&tab);
    }

    #[cfg(test)]
    fn accept_focused(&self) {
        self.accept_focused_for(&self.active_tab());
    }

    #[cfg(test)]
    fn undo_accept(&self) {
        self.undo_accept_for(&self.active_tab());
    }

    #[cfg(test)]
    fn exit_diff(self: &Rc<Self>) {
        let tab = self.active_tab();
        self.exit_diff_for(&tab);
    }

    #[cfg(test)]
    fn focus_relative(&self, dir: i32) {
        self.focus_relative_for(&self.active_tab(), dir);
    }

    #[cfg(test)]
    fn update_status(&self) {
        self.update_status_for(&self.active_tab());
    }

    #[cfg(test)]
    fn diff_active(&self) -> bool {
        self.active_tab().diff_active()
    }

    #[cfg(test)]
    fn current_text(&self) -> String {
        self.active_tab().current_text()
    }

    #[cfg(test)]
    fn set_read_only(&self, read_only: bool) {
        self.set_read_only_for(&self.active_tab(), read_only);
    }

    #[cfg(test)]
    fn check_external(self: &Rc<Self>, after: ExternalCheck) {
        let tab = self.active_tab();
        self.check_external_for(&tab, after);
    }

    #[cfg(test)]
    fn has_accepted_diff(&self) -> bool {
        self.active_tab().has_accepted_diff()
    }

    #[cfg(test)]
    fn selection_offsets(&self) -> Option<(usize, usize)> {
        self.active_tab().selection_offsets()
    }

    #[cfg(test)]
    fn edit_mode(&self) -> crate::ui::status_bar::EditMode {
        self.active_tab().edit_mode()
    }

    #[cfg(test)]
    fn copy_baseline_from(&self, previous: &Path) {
        self.copy_baseline_from_for(&self.active_tab(), previous);
    }

    #[cfg(test)]
    fn update_last_edit(&self) {
        self.update_last_edit_for(&self.active_tab());
    }

    #[cfg(test)]
    fn settle_dirty(&self) {
        self.settle_dirty_for(&self.active_tab());
    }

    #[cfg(test)]
    fn set_editor_text(&self, text: &str) {
        self.active_tab().set_editor_text(text);
    }

    #[cfg(test)]
    fn ensure_diff_for_test(self: &Rc<Self>) -> Rc<crate::ui::diff_page::DiffPage> {
        let tab = self.active_tab();
        self.ensure_diff_page(&tab)
    }

    /// Ensure the active tab's header is scrolled into view inside `tab_bar`,
    /// leaving a `6px` margin from clipped edges so it matches Adwaita's tabbox
    /// edge padding (and lands at `0` / `max_value` for the first/last tabs).
    /// Returns `true` once the tab bar has a usable allocation and the active
    /// tab is within the visible strip (or does not need scrolling).
    pub(super) fn scroll_active_tab_into_view(&self, animate: bool) -> bool {
        self.scroll_active_tab_into_view_inner(animate, false)
    }

    fn cancel_tab_scroll(&self) {
        self.tab_scroll_gen
            .set(self.tab_scroll_gen.get().wrapping_add(1));
        if let Some(prev) = self.tab_scroll_animation.borrow_mut().take() {
            prev.pause();
        }
    }

    fn scroll_active_tab_into_view_inner(&self, animate: bool, track_layout: bool) -> bool {
        const TAB_SCROLL_DURATION_MS: u32 = 260;
        let Some(page) = self.tab_view.selected_page() else {
            return true;
        };
        let Some(tab_widget) = find_tab_widget(self.tab_bar.upcast_ref(), &page) else {
            return false;
        };
        let Some(scrolled) = find_ancestor_scrolled_window(&tab_widget, self.tab_bar.upcast_ref())
        else {
            return true;
        };
        let start_value = scrolled.hadjustment().value();
        let Some(bounds) = tab_scroll_bounds(&scrolled, &tab_widget, start_value) else {
            return false;
        };
        let needs_scroll = (bounds.target - bounds.effective_start).abs() > 0.5;
        if !needs_scroll && !(animate && track_layout) {
            if let Some(prev) = self.tab_scroll_animation.borrow_mut().take() {
                prev.pause();
            }
            return bounds.left >= 0.0 && bounds.right <= bounds.visible_width;
        }
        self.cancel_tab_scroll();
        if animate {
            let tab_view_weak = self.tab_view.downgrade();
            let scrolled_weak = scrolled.downgrade();
            let tab_widget_weak = tab_widget.downgrade();
            let page_weak = page.downgrade();
            let initial_start = bounds.effective_start;
            let animation = adw::TimedAnimation::new(
                &scrolled,
                0.0,
                1.0,
                TAB_SCROLL_DURATION_MS,
                adw::CallbackAnimationTarget::new(move |progress| {
                    let (Some(tab_view), Some(scrolled), Some(tab_widget), Some(page)) = (
                        tab_view_weak.upgrade(),
                        scrolled_weak.upgrade(),
                        tab_widget_weak.upgrade(),
                        page_weak.upgrade(),
                    ) else {
                        return;
                    };
                    if tab_view.selected_page().as_ref() != Some(&page) {
                        return;
                    }
                    let Some(bounds) = tab_scroll_bounds(&scrolled, &tab_widget, initial_start)
                    else {
                        return;
                    };
                    if (bounds.target - bounds.effective_start).abs() > 0.5 {
                        let value = bounds.effective_start
                            + (bounds.target - bounds.effective_start) * progress;
                        scrolled.hadjustment().set_value(value);
                    }
                }),
            );
            animation.set_easing(adw::Easing::EaseOutCubic);
            animation.play();
            self.tab_scroll_animation.replace(Some(animation));
        } else {
            scrolled.hadjustment().set_value(bounds.target);
        }
        true
    }

    /// Scroll the active tab header into view once the tab bar finishes its
    /// initial layout after window presentation.
    pub(super) fn schedule_scroll_active_tab_into_view(self: &Rc<Self>) {
        self.schedule_scroll_active_tab_into_view_animated(false);
    }

    fn schedule_scroll_active_tab_into_view_animated(self: &Rc<Self>, animate: bool) {
        self.cancel_tab_scroll();
        let generation = self.tab_scroll_gen.get();
        let weak = Rc::downgrade(self);
        let remaining = Cell::new(30u8);
        self.tab_bar.add_tick_callback(move |_, _| {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if this.tab_scroll_gen.get() != generation {
                return glib::ControlFlow::Break;
            }
            let left = remaining.get();
            if this.scroll_active_tab_into_view_inner(animate, animate) || left == 0 {
                return glib::ControlFlow::Break;
            }
            remaining.set(left - 1);
            glib::ControlFlow::Continue
        });
    }

    #[cfg(test)]
    fn diff(&self) -> Rc<crate::ui::diff_page::DiffPage> {
        self.active_tab()
            .diff_page()
            .expect("DiffPage is lazily created on Diff Mode entry")
    }
}

/// Measured tab bounds and scroll target relative to `scrolled`.
struct TabScrollBounds {
    left: f64,
    right: f64,
    visible_width: f64,
    effective_start: f64,
    target: f64,
}

/// Compute `tab_widget`'s current viewport bounds inside `scrolled` and the
/// adjustment target that keeps it visible with a `6px` edge margin relative to
/// `start_value`.
fn tab_scroll_bounds(
    scrolled: &gtk::ScrolledWindow,
    tab_widget: &gtk::Widget,
    start_value: f64,
) -> Option<TabScrollBounds> {
    const TAB_SCROLL_MARGIN: f64 = 6.0;
    let visible_width = f64::from(scrolled.width());
    if visible_width <= 0.0 {
        return None;
    }
    let bounds = tab_widget.compute_bounds(scrolled)?;
    let tab_width = f64::from(bounds.width());
    if tab_width <= 0.0 {
        return None;
    }
    let left = f64::from(bounds.x());
    let right = left + tab_width;
    let margin = TAB_SCROLL_MARGIN.min(((visible_width - tab_width) / 2.0).max(0.0));
    let adj = scrolled.hadjustment();
    let lower = adj.lower();
    let max_value = (adj.upper() - adj.page_size()).max(lower);
    let current = adj.value();
    let content_left = current + left;
    let content_right = current + right;
    let effective_start = start_value.clamp(lower, max_value);
    let start_left = content_left - effective_start;
    let start_right = content_right - effective_start;
    let target = if start_left < margin && effective_start > lower {
        (content_left - margin).clamp(lower, max_value)
    } else if start_right > visible_width - margin && effective_start < max_value {
        (content_right - (visible_width - margin)).clamp(lower, max_value)
    } else {
        effective_start
    };
    Some(TabScrollBounds {
        left,
        right,
        visible_width,
        effective_start,
        target,
    })
}

/// Find the nearest ancestor `gtk::ScrolledWindow` of `widget`, stopping at
/// `stop_at`.
fn find_ancestor_scrolled_window(
    widget: &gtk::Widget,
    stop_at: &gtk::Widget,
) -> Option<gtk::ScrolledWindow> {
    let mut current = widget.parent();
    while let Some(parent) = current {
        if let Ok(scrolled) = parent.clone().downcast::<gtk::ScrolledWindow>() {
            return Some(scrolled);
        }
        if parent == *stop_at {
            break;
        }
        current = parent.parent();
    }
    None
}

/// Find the internal `AdwTab` widget in `tab_bar` corresponding to `page`.
fn find_tab_widget(root: &gtk::Widget, page: &adw::TabPage) -> Option<gtk::Widget> {
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if widget.css_name() == "tab"
            && widget.find_property("page").is_some()
            && widget.property::<Option<adw::TabPage>>("page").as_ref() == Some(page)
        {
            return Some(widget);
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            stack.push(next);
        }
    }
    None
}

/// Return `true` when `page`'s tab header is currently partially clipped by
/// `tab_bar`'s horizontal viewport.
fn is_tab_widget_partially_offscreen(tab_bar: &adw::TabBar, page: &adw::TabPage) -> bool {
    let Some(tab_widget) = find_tab_widget(tab_bar.upcast_ref(), page) else {
        return false;
    };
    let Some(scrolled) = find_ancestor_scrolled_window(&tab_widget, tab_bar.upcast_ref()) else {
        return false;
    };
    let start_value = scrolled.hadjustment().value();
    tab_scroll_bounds(&scrolled, &tab_widget, start_value)
        .is_some_and(|bounds| bounds.left < 0.0 || bounds.right > bounds.visible_width)
}

enum FocusedContentTarget {
    TextView(sourceview5::View),
    FolderCompareList(Rc<FolderComparePage>),
    FolderCompareSummary(Rc<FolderCompareSummaryPage>),
}

/// Return the enclosing `sourceview5::View` inside `tab_view` when `widget` is
/// a text content view (editor, Markdown Preview, process log, or Diff/Compare
/// text pane) or one of its descendants.
fn ancestor_text_view(tab_view: &adw::TabView, widget: &gtk::Widget) -> Option<sourceview5::View> {
    let mut current = Some(widget.clone());
    while let Some(w) = current {
        if let Ok(view) = w.clone().downcast::<sourceview5::View>() {
            return view.is_ancestor(tab_view).then_some(view);
        }
        if w == *tab_view {
            break;
        }
        current = w.parent();
    }
    None
}

/// Resolve the `adw::TabPage` at `(x, y)` inside `tab_bar`, returning `None`
/// when the pointer is over a button (such as a tab's close button or scroll
/// button) or outside any tab header.
fn tab_page_at(tab_bar: &adw::TabBar, x: f64, y: f64) -> Option<adw::TabPage> {
    let mut current = tab_bar.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(widget) = current {
        if widget.is::<gtk::Button>() {
            return None;
        }
        if widget.css_name() == "tab" {
            if widget.find_property("page").is_some() {
                return widget.property::<Option<adw::TabPage>>("page");
            }
            return None;
        }
        if widget == *tab_bar {
            break;
        }
        current = widget.parent();
    }
    None
}

fn connect_button<F>(button: &gtk::Button, this: &Rc<AppWindow>, action: F)
where
    F: Fn(&Rc<AppWindow>) + 'static,
{
    button.connect_clicked(weak_handler!(this, |_| {
        action(&this);
    }));
}

fn add_action<F>(window: &adw::ApplicationWindow, this: &Rc<AppWindow>, name: &str, handler: F)
where
    F: Fn(&Rc<AppWindow>) + 'static,
{
    let action = gio::SimpleAction::new(name, None);
    action.connect_activate(weak_handler!(this, |_, _| {
        handler(&this);
    }));
    window.add_action(&action);
}

fn add_string_action<F>(
    window: &adw::ApplicationWindow,
    this: &Rc<AppWindow>,
    name: &str,
    handler: F,
) where
    F: Fn(&Rc<AppWindow>, &str) + 'static,
{
    let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
    let weak = Rc::downgrade(this);
    action.connect_activate(move |_, parameter| {
        let Some(this) = weak.upgrade() else {
            return;
        };
        let Some(value) = parameter.and_then(|parameter| parameter.str()) else {
            return;
        };
        handler(&this, value);
    });
    window.add_action(&action);
}

/// Return the singleton window, creating it if it does not exist yet.
fn ensure_window(app: &adw::Application, explicit_folder: bool) -> Rc<AppWindow> {
    if let Some(existing) = WINDOW.with_borrow(Clone::clone) {
        return existing;
    }
    let data_dir = crate::core::fsutil::data_home().join("based");
    let window = AppWindow::with_parts_with_initial(
        app,
        BaselineStore::default(),
        TrashStore::default(),
        true,
        RecentDocuments::default(),
        RecentComparisons::default(),
        data_dir.join("scratchpads"),
        Some(data_dir),
        false,
    );
    window.restore_session(explicit_folder);
    if window.tab_view.n_pages() == 0 {
        let initial = window.create_tab();
        window.tab_view.set_selected_page(initial.page());
        window.record_tab_visit(initial.id);
        window.sync_active_tab_chrome();
    }
    window
}

/// Present the existing window, or create it with one empty untitled tab.
pub fn activate_window(app: &adw::Application) {
    let window = ensure_window(app, false);
    window.materialize_selected();
    window.window.present();
    window.schedule_scroll_active_tab_into_view();
    window.restore_content_focus();
}

/// Keeps a forwarded `gio::ApplicationCommandLine` alive until every tab that
/// owns a clone closes (or resets in place), then explicitly finishes it so the
/// invoking CLI process exits promptly.
pub struct WaitHandle {
    command_line: Option<gio::ApplicationCommandLine>,
    attached: Cell<bool>,
    #[cfg(test)]
    on_release: Option<Box<dyn FnOnce()>>,
}

impl WaitHandle {
    pub fn new(command_line: gio::ApplicationCommandLine) -> Rc<Self> {
        Rc::new(Self {
            command_line: Some(command_line),
            attached: Cell::new(false),
            #[cfg(test)]
            on_release: None,
        })
    }

    #[cfg(test)]
    pub(super) fn for_test(on_release: impl FnOnce() + 'static) -> Rc<Self> {
        Rc::new(Self {
            command_line: None,
            attached: Cell::new(false),
            on_release: Some(Box::new(on_release)),
        })
    }

    pub(super) fn mark_attached(&self) {
        self.attached.set(true);
    }
}

impl Drop for WaitHandle {
    fn drop(&mut self) {
        if self.attached.get() {
            if let Some(command_line) = self.command_line.take() {
                command_line.done();
            }
            #[cfg(test)]
            if let Some(on_release) = self.on_release.take() {
                on_release();
            }
        }
    }
}

/// Ensure the single window exists, open each command-line path (directories
/// in the Explorer panel, files in tabs), and then present the window so it
/// does not briefly appear empty first. Returns `true` if at least one file
/// tab was opened or focused.
pub fn open_paths(app: &adw::Application, paths: &[PathBuf], wait: Option<Rc<WaitHandle>>) -> bool {
    let window = ensure_window(app, paths.iter().any(|path| path.is_dir()));
    let opened_file = Rc::new(Cell::new(false));
    for path in paths {
        if path.is_dir() {
            window.set_explorer_folder(path);
        } else {
            let wait_clone = wait.clone();
            let opened_clone = opened_file.clone();
            window.open_path_in_tab_then(path, false, move |_, tab| {
                if let Some(handle) = wait_clone {
                    tab.attach_wait_handle(handle);
                }
                opened_clone.set(true);
            });
        }
    }
    window.materialize_selected();
    window.window.present();
    window.schedule_scroll_active_tab_into_view();
    window.restore_content_focus();
    opened_file.get()
}

/// Ensure the single window exists, open or focus a file/folder comparison tab
/// for `(left, right)`, and then present the window. Returns `true` when the
/// comparison tab was opened or focused.
pub fn open_compare(
    app: &adw::Application,
    left: &Path,
    right: &Path,
    wait: Option<Rc<WaitHandle>>,
) -> bool {
    let window = ensure_window(app, false);
    let opened = if let Some(tab) = window.open_compare_paths(left, right) {
        if let Some(handle) = wait {
            tab.attach_wait_handle(handle);
        }
        true
    } else {
        false
    };
    window.materialize_selected();
    window.window.present();
    window.schedule_scroll_active_tab_into_view();
    window.restore_content_focus();
    opened
}

/// Capture the live in-memory text of every dirty file-backed tab in the
/// singleton window, keyed by canonical path, so Find in Files searches unsaved
/// edits instead of stale on-disk content.
pub(super) fn dirty_open_buffers() -> std::collections::HashMap<PathBuf, String> {
    let mut map = std::collections::HashMap::new();
    WINDOW.with_borrow(|slot| {
        if let Some(window) = slot {
            for tab in window.tabs.borrow().iter() {
                if tab.flags.dirty.get()
                    && let Some(path) = tab.doc.borrow().path()
                {
                    map.insert(path.to_path_buf(), tab.current_text());
                }
            }
        }
    });
    map
}
