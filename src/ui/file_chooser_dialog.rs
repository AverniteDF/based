//! Custom libadwaita file and folder chooser dialog (`adw::Dialog`).
//!
//! Replaces `gtk::FileDialog` across the application so file and folder picking
//! matches Based's themes, stays inside the main window as an overlay sheet,
//! exposes ChromeOS shared mounts under `/mnt/chromeos`, and remembers sorting
//! and hidden-file preferences.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::explorer::path_breadcrumbs;
use crate::core::file_chooser::{
    self, ChooserEntry, ChooserListing, ChooserPrefs, ChooserSortColumn, LocationTarget,
    NavHistory, PlaceGroup, PlaceItem,
};
use crate::core::fsutil::SaveTarget;
use crate::core::recent::RecentDocuments;
use crate::core::trash::SortDirection;
use crate::ui::{dialogs, display_path, format_local_time, toast};

const CHROMEOS_MOUNT_ROOT: &str = "/mnt/chromeos";
const DIALOG_WIDTH: i32 = 860;
const DIALOG_HEIGHT: i32 = 560;
const SIDEBAR_WIDTH: i32 = 188;
const SIZE_COL_WIDTH: i32 = 88;
const MODIFIED_COL_WIDTH: i32 = 136;

enum Choice {
    Paths(Vec<PathBuf>),
    Save(SaveTarget),
}

type DoneCallback = Box<dyn FnOnce(Option<Choice>)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChooserMode {
    /// Pick one existing file.
    OpenFile,
    /// Pick one or more existing files.
    OpenMultiple,
    /// Pick a destination file path (existing or new).
    SaveFile { confirm_overwrite: bool },
    /// Pick an existing directory.
    SelectFolder,
}

fn recent_folders_for(show: bool, load: impl FnOnce() -> Vec<PathBuf>) -> Vec<PathBuf> {
    if show { load() } else { Vec::new() }
}

#[derive(Clone, Debug)]
pub struct ChooserRequest {
    pub title: String,
    pub accept_label: Option<String>,
    pub mode: ChooserMode,
    pub initial_folder: Option<PathBuf>,
    pub initial_file: Option<PathBuf>,
    pub initial_name: Option<String>,
    pub context_folders: Vec<(String, PathBuf)>,
    pub show_recent_folders: bool,
}

impl ChooserRequest {
    pub fn open_file(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            accept_label: None,
            mode: ChooserMode::OpenFile,
            initial_folder: None,
            initial_file: None,
            initial_name: None,
            context_folders: Vec::new(),
            show_recent_folders: true,
        }
    }

    pub fn open_multiple(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            accept_label: None,
            mode: ChooserMode::OpenMultiple,
            initial_folder: None,
            initial_file: None,
            initial_name: None,
            context_folders: Vec::new(),
            show_recent_folders: true,
        }
    }

    pub fn save_file(title: impl Into<String>, confirm_overwrite: bool) -> Self {
        Self {
            title: title.into(),
            accept_label: None,
            mode: ChooserMode::SaveFile { confirm_overwrite },
            initial_folder: None,
            initial_file: None,
            initial_name: None,
            context_folders: Vec::new(),
            show_recent_folders: true,
        }
    }

    pub fn select_folder(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            accept_label: None,
            mode: ChooserMode::SelectFolder,
            initial_folder: None,
            initial_file: None,
            initial_name: None,
            context_folders: Vec::new(),
            show_recent_folders: true,
        }
    }

    pub fn accept_label(mut self, label: impl Into<String>) -> Self {
        self.accept_label = Some(label.into());
        self
    }

    pub fn initial_folder(mut self, folder: Option<PathBuf>) -> Self {
        self.initial_folder = folder;
        self
    }

    pub fn initial_file(mut self, file: Option<PathBuf>) -> Self {
        self.initial_file = file;
        self
    }

    pub fn initial_name(mut self, name: Option<String>) -> Self {
        self.initial_name = name;
        self
    }

    pub fn context_folders(mut self, folders: Vec<(String, PathBuf)>) -> Self {
        self.context_folders = folders;
        self
    }

    pub fn show_recent_folders(mut self, show: bool) -> Self {
        self.show_recent_folders = show;
        self
    }

    fn resolved_accept_label(&self) -> String {
        if let Some(ref label) = self.accept_label {
            return label.clone();
        }
        match self.mode {
            ChooserMode::OpenFile | ChooserMode::OpenMultiple => "Open".to_string(),
            ChooserMode::SaveFile { .. } => "Save".to_string(),
            ChooserMode::SelectFolder => "Select".to_string(),
        }
    }
}

/// Present the chooser and invoke `on_done` with `Some(paths)` on confirm or
/// `None` if cancelled/dismissed.
pub fn choose(
    parent: &impl IsA<gtk::Widget>,
    request: ChooserRequest,
    on_done: impl FnOnce(Option<Vec<PathBuf>>) + 'static,
) -> adw::Dialog {
    present(parent, request, move |result| {
        on_done(result.and_then(|choice| match choice {
            Choice::Paths(paths) => Some(paths),
            Choice::Save(_) => None,
        }));
    })
}

fn present(
    parent: &impl IsA<gtk::Widget>,
    request: ChooserRequest,
    on_done: impl FnOnce(Option<Choice>) + 'static,
) -> adw::Dialog {
    let state = ChooserState::new(request, Box::new(on_done));
    state.wire();
    state.start_initial_load();
    state.dialog.present(Some(parent));
    state.dialog.clone()
}

pub fn choose_file(
    parent: &impl IsA<gtk::Widget>,
    request: ChooserRequest,
    on_done: impl FnOnce(Option<PathBuf>) + 'static,
) -> adw::Dialog {
    choose(parent, request, move |res| {
        on_done(res.and_then(|mut v| v.drain(..).next()));
    })
}

pub fn choose_files(
    parent: &impl IsA<gtk::Widget>,
    request: ChooserRequest,
    on_done: impl FnOnce(Option<Vec<PathBuf>>) + 'static,
) -> adw::Dialog {
    choose(parent, request, on_done)
}

pub fn choose_folder(
    parent: &impl IsA<gtk::Widget>,
    request: ChooserRequest,
    on_done: impl FnOnce(Option<PathBuf>) + 'static,
) -> adw::Dialog {
    choose(parent, request, move |res| {
        on_done(res.and_then(|mut v| v.drain(..).next()));
    })
}

pub fn choose_save(
    parent: &impl IsA<gtk::Widget>,
    request: ChooserRequest,
    on_done: impl FnOnce(Option<SaveTarget>) + 'static,
) -> adw::Dialog {
    present(parent, request, move |result| {
        on_done(result.and_then(|choice| match choice {
            Choice::Save(target) => Some(target),
            Choice::Paths(_) => None,
        }));
    })
}

#[derive(Clone)]
enum SelectionWrapper {
    Single(gtk::SingleSelection),
    Multi(gtk::MultiSelection),
}

impl SelectionWrapper {
    fn as_model(&self) -> gtk::SelectionModel {
        match self {
            Self::Single(s) => s.clone().upcast(),
            Self::Multi(m) => m.clone().upcast(),
        }
    }

    fn selected_entries(&self, store: &gio::ListStore) -> Vec<ChooserEntry> {
        let mut out = Vec::new();
        match self {
            Self::Single(s) => {
                let pos = s.selected();
                if pos != gtk::INVALID_LIST_POSITION
                    && let Some(item) = store.item(pos)
                    && let Ok(boxed) = item.downcast::<glib::BoxedAnyObject>()
                {
                    out.push(boxed.borrow::<ChooserEntry>().clone());
                }
            }
            Self::Multi(m) => {
                let bitset = m.selection();
                let mut iter = gtk::BitsetIter::init_first(&bitset);
                while let Some((mut it, pos)) = iter {
                    if let Some(item) = store.item(pos)
                        && let Ok(boxed) = item.downcast::<glib::BoxedAnyObject>()
                    {
                        out.push(boxed.borrow::<ChooserEntry>().clone());
                    }
                    iter = it.next().map(|next_pos| (it, next_pos));
                }
            }
        }
        out
    }

    fn select_position(&self, pos: u32) {
        match self {
            Self::Single(s) => s.set_selected(pos),
            Self::Multi(m) => {
                m.unselect_all();
                m.select_item(pos, true);
            }
        }
    }

    fn unselect_all(&self) {
        match self {
            Self::Single(s) => s.set_selected(gtk::INVALID_LIST_POSITION),
            Self::Multi(m) => {
                m.unselect_all();
            }
        }
    }
}

struct ChooserState {
    dialog: adw::Dialog,
    toasts: adw::ToastOverlay,
    mode: ChooserMode,
    base_accept_label: String,
    home: PathBuf,
    prefs_path: PathBuf,
    prefs: Cell<ChooserPrefs>,
    history: RefCell<NavHistory>,
    current_dir: RefCell<PathBuf>,
    pending_select_name: RefCell<Option<String>>,
    all_entries: RefCell<Vec<ChooserEntry>>,
    load_gen: Cell<u64>,
    on_done: RefCell<Option<DoneCallback>>,

    cancel_button: gtk::Button,
    accept_button: gtk::Button,
    back_button: gtk::Button,
    forward_button: gtk::Button,
    up_button: gtk::Button,
    location_stack: gtk::Stack,
    breadcrumbs_box: gtk::Box,
    edit_path_button: gtk::Button,
    location_entry: gtk::Entry,
    filter_toggle: gtk::ToggleButton,
    filter_revealer: gtk::Revealer,
    filter_entry: gtk::SearchEntry,
    hidden_toggle: gtk::ToggleButton,
    new_folder_button: gtk::Button,

    places_list: gtk::ListBox,
    places_items: RefCell<Vec<PlaceItem>>,
    syncing_places: Cell<bool>,

    name_sort_btn: gtk::Button,
    name_sort_icon: gtk::Image,
    size_sort_btn: gtk::Button,
    size_sort_icon: gtk::Image,
    modified_sort_btn: gtk::Button,
    modified_sort_icon: gtk::Image,

    content_stack: gtk::Stack,
    loading_spinner: gtk::Spinner,
    empty_status: adw::StatusPage,
    error_status: adw::StatusPage,
    truncated_label: gtk::Label,

    store: gio::ListStore,
    selection: SelectionWrapper,
    list_view: gtk::ListView,

    filename_entry: Option<gtk::Entry>,
    folder_target_label: Option<gtk::Label>,
    initial_name: Option<String>,
}

impl ChooserState {
    fn new(request: ChooserRequest, on_done: DoneCallback) -> Rc<Self> {
        let home = glib::home_dir();
        let prefs_path = ChooserPrefs::default_path();
        let prefs = ChooserPrefs::load(&prefs_path);
        let start_dir = file_chooser::initial_directory(
            request.initial_folder.as_deref(),
            request.initial_file.as_deref(),
            &home,
        );
        let pending_select_name = request
            .initial_file
            .as_deref()
            .and_then(|f| f.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let base_accept_label = request.resolved_accept_label();

        let dialog = adw::Dialog::builder()
            .title(&request.title)
            .content_width(DIALOG_WIDTH)
            .content_height(DIALOG_HEIGHT)
            .build();

        let cancel_button = gtk::Button::with_label("Cancel");
        let accept_button = gtk::Button::with_label(&base_accept_label);
        accept_button.add_css_class("suggested-action");

        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel_button);
        header.pack_end(&accept_button);

        // Navigation bar: Back / Forward / Up | Breadcrumbs or Path Entry | Filter / Hidden / New Folder.
        let nav_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        nav_box.add_css_class("file-chooser-nav-bar");

        let nav_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        nav_buttons.add_css_class("linked");
        let back_button = gtk::Button::from_icon_name("go-previous-symbolic");
        back_button.set_tooltip_text(Some("Back (Alt+Left)"));
        back_button.set_sensitive(false);
        let forward_button = gtk::Button::from_icon_name("go-next-symbolic");
        forward_button.set_tooltip_text(Some("Forward (Alt+Right)"));
        forward_button.set_sensitive(false);
        let up_button = gtk::Button::from_icon_name("go-up-symbolic");
        up_button.set_tooltip_text(Some("Parent Folder (Alt+Up)"));
        nav_buttons.append(&back_button);
        nav_buttons.append(&forward_button);
        nav_buttons.append(&up_button);
        nav_box.append(&nav_buttons);

        let location_stack = gtk::Stack::new();
        location_stack.set_hexpand(true);
        location_stack.set_transition_type(gtk::StackTransitionType::None);

        let breadcrumbs_row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let breadcrumbs_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .build();
        let breadcrumbs_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        breadcrumbs_box.add_css_class("file-chooser-breadcrumbs");
        breadcrumbs_box.set_valign(gtk::Align::Center);
        breadcrumbs_scroll.set_child(Some(&breadcrumbs_box));

        let edit_path_button = gtk::Button::from_icon_name("document-edit-symbolic");
        edit_path_button.add_css_class("flat");
        edit_path_button.set_tooltip_text(Some("Edit Path (Ctrl+L)"));
        breadcrumbs_row.append(&breadcrumbs_scroll);
        breadcrumbs_row.append(&edit_path_button);

        let location_entry = gtk::Entry::new();
        location_entry.set_hexpand(true);
        location_entry.set_placeholder_text(Some("Enter path and press Enter…"));

        location_stack.add_named(&breadcrumbs_row, Some("breadcrumbs"));
        location_stack.add_named(&location_entry, Some("entry"));
        location_stack.set_visible_child_name("breadcrumbs");
        nav_box.append(&location_stack);

        let filter_toggle = gtk::ToggleButton::new();
        filter_toggle.set_icon_name("system-search-symbolic");
        filter_toggle.add_css_class("flat");
        filter_toggle.set_tooltip_text(Some("Filter Folder (Ctrl+F)"));

        let hidden_toggle = gtk::ToggleButton::new();
        hidden_toggle.set_icon_name(if prefs.show_hidden {
            "view-reveal-symbolic"
        } else {
            "view-conceal-symbolic"
        });
        hidden_toggle.set_active(prefs.show_hidden);
        hidden_toggle.add_css_class("flat");
        hidden_toggle.set_tooltip_text(Some("Show Hidden Files (Ctrl+H)"));

        let new_folder_button = gtk::Button::from_icon_name("folder-new-symbolic");
        new_folder_button.add_css_class("flat");
        new_folder_button.set_tooltip_text(Some("New Folder (Ctrl+Shift+N)"));

        nav_box.append(&filter_toggle);
        nav_box.append(&hidden_toggle);
        nav_box.append(&new_folder_button);

        // Filter revealer bar.
        let filter_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .reveal_child(false)
            .build();
        let filter_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        filter_bar.add_css_class("file-chooser-filter-bar");
        let filter_entry = gtk::SearchEntry::new();
        filter_entry.set_hexpand(true);
        filter_entry.set_placeholder_text(Some("Filter items in this folder…"));
        filter_bar.append(&filter_entry);
        filter_revealer.set_child(Some(&filter_bar));

        // Left Places sidebar.
        let recent_folders = recent_folders_for(request.show_recent_folders, || {
            RecentDocuments::default_folders().pruned_directories()
        });
        let places = file_chooser::discover_places(
            &home,
            Path::new(CHROMEOS_MOUNT_ROOT),
            &request.context_folders,
            &recent_folders,
        );

        let places_list = gtk::ListBox::new();
        places_list.set_selection_mode(gtk::SelectionMode::Single);
        places_list.add_css_class("navigation-sidebar");
        populate_places_list(&places_list, &places);

        let places_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .vexpand(true)
            .width_request(SIDEBAR_WIDTH)
            .child(&places_list)
            .build();
        places_scroll.add_css_class("file-chooser-sidebar");

        // Column header row (aligned with ListView rows).
        let (name_sort_btn, name_sort_icon) = build_sort_header("Name", false);
        name_sort_btn.set_hexpand(true);
        let (size_sort_btn, size_sort_icon) = build_sort_header("Size", true);
        size_sort_btn.set_width_request(SIZE_COL_WIDTH);
        let (modified_sort_btn, modified_sort_icon) = build_sort_header("Modified", true);
        modified_sort_btn.set_width_request(MODIFIED_COL_WIDTH);

        let col_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        col_header.add_css_class("file-chooser-col-header");
        col_header.append(&name_sort_btn);
        col_header.append(&size_sort_btn);
        col_header.append(&modified_sort_btn);

        // ListView + model + factory.
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = match request.mode {
            ChooserMode::OpenMultiple => {
                SelectionWrapper::Multi(gtk::MultiSelection::new(Some(store.clone())))
            }
            _ => {
                let s = gtk::SingleSelection::new(Some(store.clone()));
                s.set_autoselect(false);
                s.set_can_unselect(true);
                SelectionWrapper::Single(s)
            }
        };

        let factory = build_row_factory(request.mode);
        let list_view = gtk::ListView::new(Some(selection.as_model()), Some(factory));
        list_view.add_css_class("file-chooser-list");
        list_view.set_single_click_activate(false);

        let list_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .hexpand(true)
            .vexpand(true)
            .child(&list_view)
            .build();

        let loading_spinner = gtk::Spinner::new();
        loading_spinner.set_width_request(32);
        loading_spinner.set_height_request(32);
        loading_spinner.set_halign(gtk::Align::Center);
        loading_spinner.set_valign(gtk::Align::Center);

        let empty_status = adw::StatusPage::builder()
            .icon_name("folder-open-symbolic")
            .title("Empty Folder")
            .build();
        empty_status.add_css_class("compact");

        let error_status = adw::StatusPage::builder()
            .icon_name("dialog-error-symbolic")
            .title("Could Not Open Folder")
            .build();
        error_status.add_css_class("compact");

        let content_stack = gtk::Stack::new();
        content_stack.set_hexpand(true);
        content_stack.set_vexpand(true);
        content_stack.add_named(&list_scroll, Some("list"));
        content_stack.add_named(&loading_spinner, Some("loading"));
        content_stack.add_named(&empty_status, Some("empty"));
        content_stack.add_named(&error_status, Some("error"));
        content_stack.set_visible_child_name("list");

        let truncated_label = gtk::Label::new(Some("Showing first 5,000 items"));
        truncated_label.add_css_class("dim-label");
        truncated_label.add_css_class("caption");
        truncated_label.set_halign(gtk::Align::Start);
        truncated_label.set_margin_start(12);
        truncated_label.set_margin_end(12);
        truncated_label.set_margin_top(4);
        truncated_label.set_margin_bottom(4);
        truncated_label.set_visible(false);

        let right_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        right_pane.set_hexpand(true);
        right_pane.set_vexpand(true);
        right_pane.append(&col_header);
        right_pane.append(&content_stack);
        right_pane.append(&truncated_label);

        let split = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        split.set_hexpand(true);
        split.set_vexpand(true);
        split.append(&places_scroll);
        split.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        split.append(&right_pane);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&nav_box);
        body.append(&filter_revealer);
        body.append(&split);

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&header);
        toolbar_view.set_content(Some(&body));

        let mut filename_entry = None;
        let mut folder_target_label = None;

        match request.mode {
            ChooserMode::SaveFile { .. } => {
                let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                bottom.add_css_class("file-chooser-bottom-bar");
                let label = gtk::Label::new(Some("Name:"));
                label.add_css_class("dim-label");
                let entry = gtk::Entry::new();
                entry.set_hexpand(true);
                entry.set_placeholder_text(Some("File name"));
                if let Some(ref name) = request.initial_name {
                    entry.set_text(name);
                }
                bottom.append(&label);
                bottom.append(&entry);
                toolbar_view.add_bottom_bar(&bottom);
                filename_entry = Some(entry);
            }
            ChooserMode::SelectFolder => {
                let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                bottom.add_css_class("file-chooser-bottom-bar");
                let label = gtk::Label::new(None);
                label.add_css_class("dim-label");
                label.add_css_class("caption");
                label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                label.set_halign(gtk::Align::Start);
                label.set_hexpand(true);
                bottom.append(&label);
                toolbar_view.add_bottom_bar(&bottom);
                folder_target_label = Some(label);
            }
            ChooserMode::OpenFile | ChooserMode::OpenMultiple => {}
        }

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&toolbar_view));
        dialog.set_child(Some(&toasts));

        let state = Rc::new(Self {
            dialog,
            toasts,
            mode: request.mode,
            base_accept_label,
            home,
            prefs_path,
            prefs: Cell::new(prefs),
            history: RefCell::new(NavHistory::new()),
            current_dir: RefCell::new(start_dir),
            pending_select_name: RefCell::new(pending_select_name),
            all_entries: RefCell::new(Vec::new()),
            load_gen: Cell::new(0),
            on_done: RefCell::new(Some(on_done)),
            cancel_button,
            accept_button,
            back_button,
            forward_button,
            up_button,
            location_stack,
            breadcrumbs_box,
            edit_path_button,
            location_entry,
            filter_toggle,
            filter_revealer,
            filter_entry,
            hidden_toggle,
            new_folder_button,
            places_list,
            places_items: RefCell::new(places),
            syncing_places: Cell::new(false),
            name_sort_btn,
            name_sort_icon,
            size_sort_btn,
            size_sort_icon,
            modified_sort_btn,
            modified_sort_icon,
            content_stack,
            loading_spinner,
            empty_status,
            error_status,
            truncated_label,
            store,
            selection,
            list_view,
            filename_entry,
            folder_target_label,
            initial_name: request.initial_name,
        });
        state.update_sort_indicators();
        state
    }

    fn wire(self: &Rc<Self>) {
        // Cancel / Close.
        // Keep one strong Rc<ChooserState> alive until the dialog closes so all
        // weak signal handlers remain valid while open and drop cleanly on close.
        {
            let weak = Rc::downgrade(self);
            self.cancel_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.dialog.close();
                }
            });
        }
        {
            let keeper: Rc<RefCell<Option<Rc<Self>>>> = Rc::new(RefCell::new(Some(self.clone())));
            self.dialog.connect_closed(move |_| {
                if let Some(this) = keeper.borrow_mut().take()
                    && let Some(cb) = this.on_done.borrow_mut().take()
                {
                    cb(None);
                }
            });
        }

        // Accept button.
        {
            let weak = Rc::downgrade(self);
            self.accept_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.confirm_current_selection();
                }
            });
        }

        // Back / Forward / Up.
        {
            let weak = Rc::downgrade(self);
            self.back_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.go_back();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.forward_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.go_forward();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.up_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.go_up();
                }
            });
        }

        // Location edit button + entry.
        {
            let weak = Rc::downgrade(self);
            self.edit_path_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_location_entry();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.location_entry.connect_activate(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.submit_location_entry();
                }
            });
        }

        // Filter toggle + entry.
        {
            let weak = Rc::downgrade(self);
            self.filter_toggle.connect_toggled(move |btn| {
                if let Some(this) = weak.upgrade() {
                    let active = btn.is_active();
                    this.filter_revealer.set_reveal_child(active);
                    if active {
                        this.filter_entry.grab_focus();
                    } else {
                        if !this.filter_entry.text().is_empty() {
                            this.filter_entry.set_text("");
                        }
                        this.list_view.grab_focus();
                    }
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.filter_entry.connect_search_changed(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.apply_filter_and_sort(None);
                }
            });
        }

        // Show hidden toggle.
        {
            let weak = Rc::downgrade(self);
            self.hidden_toggle.connect_toggled(move |btn| {
                if let Some(this) = weak.upgrade() {
                    let show = btn.is_active();
                    btn.set_icon_name(if show {
                        "view-reveal-symbolic"
                    } else {
                        "view-conceal-symbolic"
                    });
                    let mut prefs = this.prefs.get();
                    if prefs.show_hidden != show {
                        prefs.show_hidden = show;
                        this.prefs.set(prefs);
                        let _ = prefs.save(&this.prefs_path);
                        let dir = this.current_dir.borrow().clone();
                        this.load_directory(dir, false);
                    }
                }
            });
        }

        // New Folder button.
        {
            let weak = Rc::downgrade(self);
            self.new_folder_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.prompt_new_folder();
                }
            });
        }

        // Places sidebar.
        {
            let weak = Rc::downgrade(self);
            self.places_list.connect_row_selected(move |_, row| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                if this.syncing_places.get() {
                    return;
                }
                let Some(row) = row else {
                    return;
                };
                let idx = row.widget_name();
                if let Ok(i) = idx.as_str().parse::<usize>()
                    && let Some(place) = this.places_items.borrow().get(i).cloned()
                {
                    this.load_directory(place.path, true);
                }
            });
        }

        // Sort header buttons.
        for (btn, col) in [
            (&self.name_sort_btn, ChooserSortColumn::Name),
            (&self.size_sort_btn, ChooserSortColumn::Size),
            (&self.modified_sort_btn, ChooserSortColumn::Modified),
        ] {
            let weak = Rc::downgrade(self);
            btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    let mut prefs = this.prefs.get();
                    prefs.toggle_sort(col);
                    this.prefs.set(prefs);
                    let _ = prefs.save(&this.prefs_path);
                    this.update_sort_indicators();
                    this.apply_filter_and_sort(None);
                }
            });
        }

        // Selection changes.
        match &self.selection {
            SelectionWrapper::Single(s) => {
                let weak = Rc::downgrade(self);
                s.connect_selected_notify(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.on_selection_changed();
                    }
                });
            }
            SelectionWrapper::Multi(m) => {
                let weak = Rc::downgrade(self);
                m.connect_selection_changed(move |_, _, _| {
                    if let Some(this) = weak.upgrade() {
                        this.on_selection_changed();
                    }
                });
            }
        }

        // ListView double-click / Enter activation.
        {
            let weak = Rc::downgrade(self);
            self.list_view.connect_activate(move |_, pos| {
                if let Some(this) = weak.upgrade() {
                    this.activate_position(pos);
                }
            });
        }

        // Save filename entry.
        if let Some(ref entry) = self.filename_entry {
            {
                let weak = Rc::downgrade(self);
                entry.connect_changed(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.update_accept_state();
                    }
                });
            }
            {
                let weak = Rc::downgrade(self);
                entry.connect_activate(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.confirm_current_selection();
                    }
                });
            }
        }

        // Keyboard shortcuts (capture phase).
        {
            let weak = Rc::downgrade(self);
            let key_ctrl = gtk::EventControllerKey::new();
            key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
            key_ctrl.connect_key_pressed(move |_, key, _, state| {
                let Some(this) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                this.handle_key_pressed(key, state)
            });
            self.dialog.add_controller(key_ctrl);
        }

        // Focus initial widget after map.
        {
            let weak = Rc::downgrade(self);
            self.dialog.connect_map(move |_| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                if let Some(ref entry) = this.filename_entry {
                    entry.grab_focus();
                    if let Some(ref name) = this.initial_name {
                        let stem_len = file_chooser::filename_stem_char_len(name) as i32;
                        entry.select_region(0, stem_len);
                    }
                } else {
                    this.list_view.grab_focus();
                }
            });
        }
    }

    fn start_initial_load(self: &Rc<Self>) {
        let dir = self.current_dir.borrow().clone();
        self.load_directory(dir, true);
    }

    fn handle_key_pressed(&self, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let mods = state
            & (gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::SHIFT_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK);

        if mods == gdk::ModifierType::CONTROL_MASK {
            match key {
                gdk::Key::l | gdk::Key::L => {
                    self.open_location_entry();
                    return glib::Propagation::Stop;
                }
                gdk::Key::f | gdk::Key::F => {
                    self.filter_toggle.set_active(true);
                    self.filter_entry.grab_focus();
                    return glib::Propagation::Stop;
                }
                gdk::Key::h | gdk::Key::H => {
                    self.hidden_toggle
                        .set_active(!self.hidden_toggle.is_active());
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }

        if mods == (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK)
            && matches!(key, gdk::Key::n | gdk::Key::N)
        {
            self.prompt_new_folder_from_ref();
            return glib::Propagation::Stop;
        }

        if mods == gdk::ModifierType::ALT_MASK {
            match key {
                gdk::Key::Left => {
                    self.go_back_from_ref();
                    return glib::Propagation::Stop;
                }
                gdk::Key::Right => {
                    self.go_forward_from_ref();
                    return glib::Propagation::Stop;
                }
                gdk::Key::Up => {
                    self.go_up_from_ref();
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }

        if mods.is_empty() && key == gdk::Key::Escape {
            if self.location_stack.visible_child_name().as_deref() == Some("entry") {
                self.close_location_entry();
                return glib::Propagation::Stop;
            }
            if self.filter_toggle.is_active() {
                self.filter_toggle.set_active(false);
                return glib::Propagation::Stop;
            }
        }

        glib::Propagation::Proceed
    }

    fn go_back_from_ref(&self) {
        self.back_button.emit_clicked();
    }

    fn go_forward_from_ref(&self) {
        self.forward_button.emit_clicked();
    }

    fn go_up_from_ref(&self) {
        self.up_button.emit_clicked();
    }

    fn prompt_new_folder_from_ref(&self) {
        self.new_folder_button.emit_clicked();
    }

    fn open_location_entry(&self) {
        let dir = self.current_dir.borrow().clone();
        self.location_entry
            .set_text(&display_path(&dir, &self.home));
        self.location_entry
            .remove_css_class("based-open-location-error");
        self.location_stack.set_visible_child_name("entry");
        self.location_entry.grab_focus();
        self.location_entry.select_region(0, -1);
    }

    fn close_location_entry(&self) {
        self.location_entry
            .remove_css_class("based-open-location-error");
        self.location_stack.set_visible_child_name("breadcrumbs");
        self.list_view.grab_focus();
    }

    fn flash_location_error(&self, message: &str) {
        self.location_entry
            .add_css_class("based-open-location-error");
        self.toasts
            .add_toast(toast::new(toast::ToastKind::Warning, message));
        let entry_weak = self.location_entry.downgrade();
        glib::timeout_add_local_once(Duration::from_secs(1), move || {
            if let Some(entry) = entry_weak.upgrade() {
                entry.remove_css_class("based-open-location-error");
            }
        });
    }

    fn submit_location_entry(self: &Rc<Self>) {
        let text = self.location_entry.text();
        let current = self.current_dir.borrow().clone();
        match file_chooser::resolve_location_input(&text, &current, &self.home) {
            LocationTarget::Directory(dir) => {
                self.close_location_entry();
                self.load_directory(dir, true);
            }
            LocationTarget::File(path) => match self.mode {
                ChooserMode::OpenFile | ChooserMode::OpenMultiple => {
                    self.finish_with(vec![path]);
                }
                ChooserMode::SaveFile { confirm_overwrite } => {
                    self.confirm_save_path(path, confirm_overwrite);
                }
                ChooserMode::SelectFolder => {
                    if let Some(parent) = path.parent() {
                        self.close_location_entry();
                        self.load_directory(parent.to_path_buf(), true);
                    } else {
                        self.flash_location_error("Select a folder, not a file");
                    }
                }
            },
            LocationTarget::NewPath { parent, name } => {
                if let ChooserMode::SaveFile { confirm_overwrite } = self.mode {
                    let target = parent.join(&name);
                    self.close_location_entry();
                    self.confirm_save_path(target, confirm_overwrite);
                } else {
                    self.flash_location_error("Path not found");
                }
            }
            LocationTarget::Invalid => {
                self.flash_location_error("Path not found");
            }
        }
    }

    fn go_back(self: &Rc<Self>) {
        let target = self.history.borrow_mut().go_back().map(Path::to_path_buf);
        if let Some(dir) = target {
            self.load_directory(dir, false);
        }
    }

    fn go_forward(self: &Rc<Self>) {
        let target = self
            .history
            .borrow_mut()
            .go_forward()
            .map(Path::to_path_buf);
        if let Some(dir) = target {
            self.load_directory(dir, false);
        }
    }

    fn go_up(self: &Rc<Self>) {
        let current = self.current_dir.borrow().clone();
        if let Some(parent) = current.parent() {
            let child_name = current
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            *self.pending_select_name.borrow_mut() = child_name;
            self.load_directory(parent.to_path_buf(), true);
        }
    }

    fn load_directory(self: &Rc<Self>, dir: PathBuf, record_history: bool) {
        if record_history {
            self.history.borrow_mut().visit(dir.clone());
        }
        *self.current_dir.borrow_mut() = dir.clone();
        self.update_nav_controls();
        self.rebuild_breadcrumbs(&dir);
        self.sync_places_selection(&dir);

        if self.filter_toggle.is_active() {
            self.filter_toggle.set_active(false);
        }

        let generation = self.load_gen.get().wrapping_add(1);
        self.load_gen.set(generation);
        let show_hidden = self.prefs.get().show_hidden;

        // Only show spinner if directory read takes longer than 100 ms.
        {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(100), move || {
                if let Some(this) = weak.upgrade()
                    && this.load_gen.get() == generation
                {
                    this.loading_spinner.start();
                    this.content_stack.set_visible_child_name("loading");
                }
            });
        }

        let (tx, rx) = mpsc::channel();
        let dir_for_thread = dir.clone();
        thread::spawn(move || {
            let res = file_chooser::list_directory(&dir_for_thread, show_hidden);
            let _ = tx.send(res);
        });

        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(20), move || match rx.try_recv() {
            Ok(result) => {
                if let Some(this) = weak.upgrade()
                    && this.load_gen.get() == generation
                {
                    // Bump generation so the delayed spinner timer won't fire.
                    this.load_gen.set(generation.wrapping_add(1));
                    this.loading_spinner.stop();
                    this.finish_directory_load(result);
                }
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => {
                if weak
                    .upgrade()
                    .is_none_or(|t| t.load_gen.get() != generation)
                {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        });
    }

    fn finish_directory_load(&self, result: std::io::Result<ChooserListing>) {
        match result {
            Ok(listing) => {
                self.truncated_label.set_visible(listing.truncated);
                *self.all_entries.borrow_mut() = listing.entries;
                let select_name = self.pending_select_name.borrow_mut().take();
                self.apply_filter_and_sort(select_name.as_deref());
            }
            Err(err) => {
                self.truncated_label.set_visible(false);
                self.all_entries.borrow_mut().clear();
                self.store.remove_all();
                self.error_status.set_description(Some(&err.to_string()));
                self.content_stack.set_visible_child_name("error");
                self.update_accept_state();
            }
        }
    }

    fn apply_filter_and_sort(&self, select_name: Option<&str>) {
        let query = self.filter_entry.text();
        let prefs = self.prefs.get();
        let mut entries = file_chooser::filter_entries(&self.all_entries.borrow(), &query);
        file_chooser::sort_entries(&mut entries, prefs.sort_column, prefs.sort_direction);

        self.store.remove_all();
        let mut target_pos: Option<u32> = None;
        for (idx, entry) in entries.into_iter().enumerate() {
            if let Some(name) = select_name
                && entry.name == name
            {
                target_pos = Some(idx as u32);
            }
            self.store.append(&glib::BoxedAnyObject::new(entry));
        }

        if self.store.n_items() == 0 {
            if query.trim().is_empty() {
                self.empty_status.set_title("Empty Folder");
                self.empty_status
                    .set_description(Some("This folder contains no visible items."));
            } else {
                self.empty_status.set_title("No Matching Items");
                self.empty_status
                    .set_description(Some("Try a different filter or clear the search."));
            }
            self.content_stack.set_visible_child_name("empty");
        } else {
            self.content_stack.set_visible_child_name("list");
            if let Some(pos) = target_pos {
                self.selection.select_position(pos);
                self.list_view
                    .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
            } else {
                self.selection.unselect_all();
            }
        }

        self.update_accept_state();
    }

    fn update_nav_controls(&self) {
        let history = self.history.borrow();
        self.back_button.set_sensitive(history.can_go_back());
        self.forward_button.set_sensitive(history.can_go_forward());
        let has_parent = self.current_dir.borrow().parent().is_some();
        self.up_button.set_sensitive(has_parent);
    }

    fn rebuild_breadcrumbs(self: &Rc<Self>, dir: &Path) {
        while let Some(child) = self.breadcrumbs_box.first_child() {
            self.breadcrumbs_box.remove(&child);
        }
        let segments = path_breadcrumbs(dir);
        let last_idx = segments.len().saturating_sub(1);
        for (i, seg) in segments.iter().enumerate() {
            if i > 0 && segments[i - 1].label != "/" {
                let sep = gtk::Label::new(Some("/"));
                sep.add_css_class("dim-label");
                self.breadcrumbs_box.append(&sep);
            }
            let btn = gtk::Button::with_label(&seg.label);
            btn.add_css_class("flat");
            if i == last_idx {
                btn.add_css_class("heading");
            }
            let weak = Rc::downgrade(self);
            let target = seg.path.clone();
            btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.load_directory(target.clone(), true);
                }
            });
            self.breadcrumbs_box.append(&btn);
        }
    }

    fn sync_places_selection(&self, dir: &Path) {
        self.syncing_places.set(true);
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let items = self.places_items.borrow();
        let matched = items.iter().position(|p| {
            fs::canonicalize(&p.path).unwrap_or_else(|_| p.path.clone()) == canonical
        });

        if let Some(idx) = matched {
            let target_name = idx.to_string();
            let mut row = self.places_list.first_child();
            while let Some(widget) = row {
                if let Ok(list_row) = widget.clone().downcast::<gtk::ListBoxRow>()
                    && list_row.widget_name() == target_name
                {
                    self.places_list.select_row(Some(&list_row));
                    break;
                }
                row = widget.next_sibling();
            }
        } else {
            self.places_list.unselect_all();
        }
        self.syncing_places.set(false);
    }

    fn update_sort_indicators(&self) {
        let prefs = self.prefs.get();
        let arrow = match prefs.sort_direction {
            SortDirection::Ascending => "pan-up-symbolic",
            SortDirection::Descending => "pan-down-symbolic",
        };
        for (col, icon) in [
            (ChooserSortColumn::Name, &self.name_sort_icon),
            (ChooserSortColumn::Size, &self.size_sort_icon),
            (ChooserSortColumn::Modified, &self.modified_sort_icon),
        ] {
            if prefs.sort_column == col {
                icon.set_icon_name(Some(arrow));
                icon.set_visible(true);
            } else {
                icon.set_visible(false);
            }
        }
    }

    fn on_selection_changed(&self) {
        if let ChooserMode::SaveFile { .. } = self.mode
            && let Some(ref entry) = self.filename_entry
        {
            let selected = self.selection.selected_entries(&self.store);
            if let Some(first) = selected.first()
                && !first.is_dir
            {
                entry.set_text(&first.name);
            }
        }
        self.update_accept_state();
    }

    fn update_accept_state(&self) {
        let selected = self.selection.selected_entries(&self.store);
        match self.mode {
            ChooserMode::OpenFile => {
                let valid = selected.len() == 1 && !selected[0].is_dir;
                self.accept_button.set_sensitive(valid);
                self.accept_button.set_label(&self.base_accept_label);
            }
            ChooserMode::OpenMultiple => {
                let files: Vec<_> = selected.iter().filter(|e| !e.is_dir).collect();
                self.accept_button.set_sensitive(!files.is_empty());
                if files.len() > 1 {
                    self.accept_button.set_label(&format!(
                        "{} ({})",
                        self.base_accept_label,
                        files.len()
                    ));
                } else {
                    self.accept_button.set_label(&self.base_accept_label);
                }
            }
            ChooserMode::SaveFile { .. } => {
                let valid = self
                    .filename_entry
                    .as_ref()
                    .is_some_and(|e| file_chooser::validate_entry_name(&e.text()).is_ok());
                self.accept_button.set_sensitive(valid);
                self.accept_button.set_label(&self.base_accept_label);
            }
            ChooserMode::SelectFolder => {
                let target = self.selected_folder_target(&selected);
                self.accept_button.set_sensitive(target.is_dir());
                self.accept_button.set_label(&self.base_accept_label);
                if let Some(ref label) = self.folder_target_label {
                    label.set_text(&format!("Folder: {}", display_path(&target, &self.home)));
                }
            }
        }
    }

    fn selected_folder_target(&self, selected: &[ChooserEntry]) -> PathBuf {
        if let Some(first) = selected.first()
            && first.is_dir
        {
            return first.path.clone();
        }
        self.current_dir.borrow().clone()
    }

    fn activate_position(self: &Rc<Self>, pos: u32) {
        let Some(item) = self.store.item(pos) else {
            return;
        };
        let Ok(boxed) = item.downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let entry = boxed.borrow::<ChooserEntry>().clone();

        if entry.is_dir {
            self.load_directory(entry.path, true);
            return;
        }

        match self.mode {
            ChooserMode::OpenFile | ChooserMode::OpenMultiple => {
                self.finish_with(vec![entry.path]);
            }
            ChooserMode::SaveFile { confirm_overwrite } => {
                if let Some(ref field) = self.filename_entry {
                    field.set_text(&entry.name);
                }
                self.confirm_save_path(entry.path, confirm_overwrite);
            }
            ChooserMode::SelectFolder => {
                // Files are non-actionable in folder selection mode.
            }
        }
    }

    fn confirm_current_selection(self: &Rc<Self>) {
        let selected = self.selection.selected_entries(&self.store);
        match self.mode {
            ChooserMode::OpenFile => {
                if let Some(first) = selected.first() {
                    if first.is_dir {
                        self.load_directory(first.path.clone(), true);
                    } else {
                        self.finish_with(vec![first.path.clone()]);
                    }
                }
            }
            ChooserMode::OpenMultiple => {
                let files: Vec<PathBuf> = selected
                    .into_iter()
                    .filter(|e| !e.is_dir)
                    .map(|e| e.path)
                    .collect();
                if !files.is_empty() {
                    self.finish_with(files);
                }
            }
            ChooserMode::SaveFile { confirm_overwrite } => {
                let Some(ref field) = self.filename_entry else {
                    return;
                };
                match file_chooser::validate_entry_name(&field.text()) {
                    Ok(name) => {
                        let target = self.current_dir.borrow().join(name);
                        self.confirm_save_path(target, confirm_overwrite);
                    }
                    Err(msg) => {
                        self.toasts
                            .add_toast(toast::new(toast::ToastKind::Warning, msg));
                        field.grab_focus();
                    }
                }
            }
            ChooserMode::SelectFolder => {
                let target = self.selected_folder_target(&selected);
                if target.is_dir() {
                    self.finish_with(vec![target]);
                }
            }
        }
    }

    fn confirm_save_path(self: &Rc<Self>, target: PathBuf, confirm_overwrite: bool) {
        if target.is_dir() {
            self.load_directory(target, true);
            return;
        }
        if !confirm_overwrite {
            self.finish_with(vec![target]);
            return;
        }
        let destination = match SaveTarget::observe(&target) {
            Ok(destination) => destination,
            Err(err) => {
                self.toasts.add_toast(toast::new(
                    toast::ToastKind::Warning,
                    &format!("Could not select save destination: {err}"),
                ));
                return;
            }
        };
        if destination.exists() {
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| target.display().to_string());
            let body = format!(
                "A file named “{name}” already exists in this folder. Replacing it will overwrite its contents."
            );
            let weak = Rc::downgrade(self);
            dialogs::ask(
                &self.dialog,
                "Replace Existing File?",
                &body,
                &[
                    dialogs::Response::new("cancel", "Cancel"),
                    dialogs::Response::destructive("replace", "Replace"),
                ],
                "cancel",
                "cancel",
                move |response| {
                    if response == "replace"
                        && let Some(this) = weak.upgrade()
                    {
                        match destination.verify() {
                            Ok(()) => this.finish_choice(Choice::Save(destination)),
                            Err(err) => this
                                .toasts
                                .add_toast(toast::new(toast::ToastKind::Warning, &err.to_string())),
                        }
                    }
                },
            );
            return;
        }
        self.finish_choice(Choice::Save(destination));
    }

    fn prompt_new_folder(self: &Rc<Self>) {
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("Folder name"));
        entry.set_activates_default(true);

        let alert = dialogs::build(
            "New Folder",
            "Enter a name for the new folder.",
            &[
                dialogs::Response::new("cancel", "Cancel"),
                dialogs::Response::suggested("create", "Create"),
            ],
            "create",
            "cancel",
        );
        alert.set_extra_child(Some(&entry));
        alert.set_response_enabled("create", false);

        {
            let alert_weak = alert.downgrade();
            entry.connect_changed(move |e| {
                if let Some(alert) = alert_weak.upgrade() {
                    let valid = file_chooser::validate_entry_name(&e.text()).is_ok();
                    alert.set_response_enabled("create", valid);
                }
            });
        }
        {
            let entry_weak = entry.downgrade();
            alert.connect_map(move |_| {
                if let Some(e) = entry_weak.upgrade() {
                    e.grab_focus();
                }
            });
        }

        let weak = Rc::downgrade(self);
        dialogs::choose(&alert, &self.dialog, move |response| {
            if response != "create" {
                return;
            }
            let Some(this) = weak.upgrade() else {
                return;
            };
            let Ok(name) = file_chooser::validate_entry_name(&entry.text()) else {
                return;
            };
            let new_path = this.current_dir.borrow().join(&name);
            match fs::create_dir(&new_path) {
                Ok(()) => {
                    this.load_directory(new_path, true);
                }
                Err(err) => {
                    this.toasts.add_toast(toast::new(
                        toast::ToastKind::Warning,
                        &format!("Could not create folder: {err}"),
                    ));
                }
            }
        });
    }

    fn finish_with(&self, paths: Vec<PathBuf>) {
        self.finish_choice(Choice::Paths(paths));
    }

    fn finish_choice(&self, choice: Choice) {
        if let Some(cb) = self.on_done.borrow_mut().take() {
            cb(Some(choice));
        }
        self.dialog.close();
    }
}

fn build_sort_header(title: &str, right_align: bool) -> (gtk::Button, gtk::Image) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let label = gtk::Label::new(Some(title));
    let icon = gtk::Image::new();
    icon.set_visible(false);
    if right_align {
        row.set_halign(gtk::Align::End);
        row.append(&icon);
        row.append(&label);
    } else {
        row.set_halign(gtk::Align::Start);
        row.append(&label);
        row.append(&icon);
    }
    let btn = gtk::Button::builder().child(&row).build();
    btn.add_css_class("flat");
    (btn, icon)
}

fn populate_places_list(list: &gtk::ListBox, places: &[PlaceItem]) {
    let mut last_group: Option<PlaceGroup> = None;
    for (idx, item) in places.iter().enumerate() {
        if last_group != Some(item.group) {
            let heading = match item.group {
                PlaceGroup::Context => "Current",
                PlaceGroup::Standard => "Places",
                PlaceGroup::ChromeOs => "ChromeOS",
                PlaceGroup::Recent => "Recent Folders",
            };
            let header_label = gtk::Label::new(Some(heading));
            header_label.set_halign(gtk::Align::Start);
            header_label.add_css_class("file-chooser-section-label");
            let header_row = gtk::ListBoxRow::builder()
                .child(&header_label)
                .selectable(false)
                .activatable(false)
                .build();
            list.append(&header_row);
            last_group = Some(item.group);
        }

        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row_box.set_margin_top(4);
        row_box.set_margin_bottom(4);
        row_box.set_margin_start(6);
        row_box.set_margin_end(6);

        let icon = gtk::Image::from_icon_name(item.icon);
        let label = gtk::Label::new(Some(&item.label));
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_halign(gtk::Align::Start);
        label.set_hexpand(true);

        row_box.append(&icon);
        row_box.append(&label);

        let row = gtk::ListBoxRow::builder().child(&row_box).build();
        row.set_widget_name(&idx.to_string());
        row.set_tooltip_text(Some(&item.path.display().to_string()));
        list.append(&row);
    }
}

fn build_row_factory(mode: ChooserMode) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();

    factory.connect_setup(move |_, obj| {
        let list_item = obj
            .downcast_ref::<gtk::ListItem>()
            .expect("ListView item must be gtk::ListItem");

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("file-chooser-row");

        let icon = gtk::Image::new();
        let name = gtk::Label::new(None);
        name.set_halign(gtk::Align::Start);
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let size = gtk::Label::new(None);
        size.set_halign(gtk::Align::End);
        size.set_width_request(SIZE_COL_WIDTH);
        size.add_css_class("file-chooser-meta");

        let modified = gtk::Label::new(None);
        modified.set_halign(gtk::Align::End);
        modified.set_width_request(MODIFIED_COL_WIDTH);
        modified.add_css_class("file-chooser-meta");

        row.append(&icon);
        row.append(&name);
        row.append(&size);
        row.append(&modified);

        list_item.set_child(Some(&row));
    });

    factory.connect_bind(move |_, obj| {
        let list_item = obj
            .downcast_ref::<gtk::ListItem>()
            .expect("ListView item must be gtk::ListItem");
        let Some(item) = list_item.item() else {
            return;
        };
        let Ok(boxed) = item.downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let entry = boxed.borrow::<ChooserEntry>();

        let Some(row) = list_item
            .child()
            .and_then(|w| w.downcast::<gtk::Box>().ok())
        else {
            return;
        };
        let Some(icon) = row
            .first_child()
            .and_then(|w| w.downcast::<gtk::Image>().ok())
        else {
            return;
        };
        let Some(name_lbl) = icon
            .next_sibling()
            .and_then(|w| w.downcast::<gtk::Label>().ok())
        else {
            return;
        };
        let Some(size_lbl) = name_lbl
            .next_sibling()
            .and_then(|w| w.downcast::<gtk::Label>().ok())
        else {
            return;
        };
        let Some(mod_lbl) = size_lbl
            .next_sibling()
            .and_then(|w| w.downcast::<gtk::Label>().ok())
        else {
            return;
        };

        let icon_name = if entry.is_dir {
            "folder-symbolic"
        } else {
            "text-x-generic-symbolic"
        };
        icon.set_icon_name(Some(icon_name));
        name_lbl.set_text(&entry.name);

        if let Some(bytes) = entry.size {
            size_lbl.set_text(&file_chooser::format_file_size(bytes));
        } else {
            size_lbl.set_text("");
        }

        if let Some(mtime) = entry.modified
            && let Some(formatted) = format_local_time(mtime)
        {
            mod_lbl.set_text(&formatted);
        } else {
            mod_lbl.set_text("");
        }

        let dim_for_folder_mode = mode == ChooserMode::SelectFolder && !entry.is_dir;
        if dim_for_folder_mode {
            row.add_css_class("file-chooser-row-dim");
        } else {
            row.remove_css_class("file-chooser-row-dim");
        }
        list_item.set_selectable(!dim_for_folder_mode);
    });

    factory
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_recent_folders_skip_stale_state() {
        let stale = vec![PathBuf::from("/stale/folder")];
        assert!(recent_folders_for(false, || stale.clone()).is_empty());
        assert_eq!(recent_folders_for(true, || stale.clone()), stale);
    }
}
