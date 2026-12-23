//! Dedicated `Compare…` dialog (`Ctrl+Alt+C`) for picking two files or two
//! folders to compare, plus a recent-comparisons list.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::recent_comparisons::{
    CompareKind, MAX_RECENT_COMPARISONS_PER_KIND, RecentComparison, RecentComparisons,
};
use crate::ui::display_path;
use crate::ui::file_chooser_dialog::{self, ChooserRequest};

/// Inputs supplied when opening the Compare dialog.
pub struct CompareDialogOptions {
    pub current_file: Option<PathBuf>,
    pub current_folder: Option<PathBuf>,
    pub initial_folder: PathBuf,
    pub remember_recent: bool,
    pub recent: RecentComparisons,
    pub initial_kind: CompareKind,
    pub prefill_left: Option<PathBuf>,
    pub prefill_right: Option<PathBuf>,
}

const INVALID_PATH_CLASS: &str = "based-invalid-path";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Validation {
    Invalid { left: bool, right: bool },
    Ready(PathBuf, PathBuf),
}

struct State {
    dialog: adw::Dialog,
    kind: Cell<CompareKind>,
    files_toggle: gtk::ToggleButton,
    folders_toggle: gtk::ToggleButton,
    left_entry: gtk::Entry,
    right_entry: gtk::Entry,
    left_set_current_action: gio::SimpleAction,
    right_set_current_action: gio::SimpleAction,
    left_browse: gtk::Button,
    right_browse: gtk::Button,
    swap_button: gtk::Button,
    compare_button: gtk::Button,
    recent_container: gtk::Box,
    recent: RecentComparisons,
    remember_recent: bool,
    current_file: Option<PathBuf>,
    current_folder: Option<PathBuf>,
    left_auto_prefilled: RefCell<Option<String>>,
    initial_folder: PathBuf,
    syncing_toggle: Cell<bool>,
    on_open: Rc<dyn Fn(CompareKind, PathBuf, PathBuf)>,
    on_kind_changed: Rc<dyn Fn(CompareKind)>,
    recent_folder_buttons: RefCell<Vec<(gtk::Button, gtk::Button)>>,
    recent_file_buttons: RefCell<Vec<(gtk::Button, gtk::Button)>>,
}

/// Present the dedicated Compare dialog over `parent`.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    options: CompareDialogOptions,
    on_kind_changed: impl Fn(CompareKind) + 'static,
    on_open: impl Fn(CompareKind, PathBuf, PathBuf) + 'static,
) -> adw::Dialog {
    let dialog = adw::Dialog::builder()
        .title("Compare")
        .content_width(760)
        .build();

    let header = adw::HeaderBar::new();
    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(16);
    content.set_margin_start(16);
    content.set_margin_end(16);

    // Explicit Folders / Files mode toggle in the header bar alongside the title.
    let mode_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    mode_box.add_css_class("linked");
    mode_box.set_valign(gtk::Align::Center);
    let folders_toggle = gtk::ToggleButton::with_label("Folders");
    let files_toggle = gtk::ToggleButton::with_label("Files");
    files_toggle.set_group(Some(&folders_toggle));
    match options.initial_kind {
        CompareKind::File => files_toggle.set_active(true),
        CompareKind::Folder => folders_toggle.set_active(true),
    }
    mode_box.append(&folders_toggle);
    mode_box.append(&files_toggle);
    header.pack_start(&mode_box);

    // Side-by-side left picker, Swap button, right picker, and Compare button.
    let (left_box, left_entry, left_browse) = build_side_picker();
    let (right_box, right_entry, right_browse) = build_side_picker();

    let swap_label = gtk::Label::new(None);
    swap_label.set_markup("<span weight=\"bold\" size=\"large\">⇄</span>");
    swap_label.set_valign(gtk::Align::Center);
    let swap_button = gtk::Button::new();
    swap_button.set_child(Some(&swap_label));
    swap_button.add_css_class("flat");
    swap_button.add_css_class("circular");
    swap_button.set_valign(gtk::Align::Center);

    let compare_button = gtk::Button::with_label("Compare");
    compare_button.add_css_class("suggested-action");
    compare_button.set_sensitive(false);
    compare_button.set_valign(gtk::Align::Center);

    // Keep entries, Swap, and Compare aligned on the same horizontal row.
    let row_height_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
    row_height_group.add_widget(&left_entry);
    row_height_group.add_widget(&right_entry);
    row_height_group.add_widget(&swap_button);
    row_height_group.add_widget(&compare_button);

    let picker_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    picker_row.append(&left_box);
    picker_row.append(&swap_button);
    picker_row.append(&right_box);
    picker_row.append(&compare_button);

    content.append(&picker_row);

    let separator = gtk::Separator::new(gtk::Orientation::Horizontal);
    separator.set_margin_top(4);
    content.append(&separator);

    // Recent comparisons section.
    let recent_container = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&recent_container);

    toolbar_view.set_content(Some(&content));
    dialog.set_child(Some(&toolbar_view));

    let left_set_current_action = gio::SimpleAction::new("set-current", None);
    let right_set_current_action = gio::SimpleAction::new("set-current", None);
    let left_group = gio::SimpleActionGroup::new();
    left_group.add_action(&left_set_current_action);
    left_entry.insert_action_group("cmp", Some(&left_group));
    let right_group = gio::SimpleActionGroup::new();
    right_group.add_action(&right_set_current_action);
    right_entry.insert_action_group("cmp", Some(&right_group));

    let state = Rc::new(State {
        dialog: dialog.clone(),
        kind: Cell::new(options.initial_kind),
        files_toggle: files_toggle.clone(),
        folders_toggle: folders_toggle.clone(),
        left_entry: left_entry.clone(),
        right_entry: right_entry.clone(),
        left_set_current_action: left_set_current_action.clone(),
        right_set_current_action: right_set_current_action.clone(),
        left_browse: left_browse.clone(),
        right_browse: right_browse.clone(),
        swap_button: swap_button.clone(),
        compare_button: compare_button.clone(),
        recent_container,
        recent: options.recent,
        remember_recent: options.remember_recent,
        current_file: options.current_file,
        current_folder: options.current_folder,
        left_auto_prefilled: RefCell::new(None),
        initial_folder: options.initial_folder,
        syncing_toggle: Cell::new(false),
        on_open: Rc::new(on_open),
        on_kind_changed: Rc::new(on_kind_changed),
        recent_folder_buttons: RefCell::new(Vec::new()),
        recent_file_buttons: RefCell::new(Vec::new()),
    });

    state.sync_mode_ui();
    if let Some(left) = &options.prefill_left {
        let text = left.to_string_lossy().into_owned();
        state.left_entry.set_text(&text);
        *state.left_auto_prefilled.borrow_mut() = Some(text);
    } else {
        state.maybe_prefill_left();
    }
    if let Some(right) = &options.prefill_right {
        state.right_entry.set_text(&right.to_string_lossy());
    }
    state.revalidate();
    state.rebuild_recent_list();

    // Entry context menu actions (Set to Current File / Folder).
    {
        let st = Rc::downgrade(&state);
        left_set_current_action.connect_activate(move |_, _| {
            if let Some(st) = st.upgrade() {
                st.set_entry_to_current(true);
            }
        });
    }
    {
        let st = Rc::downgrade(&state);
        right_set_current_action.connect_activate(move |_, _| {
            if let Some(st) = st.upgrade() {
                st.set_entry_to_current(false);
            }
        });
    }

    // Mode toggles.
    {
        let st = Rc::downgrade(&state);
        files_toggle.connect_toggled(move |btn| {
            if let Some(st) = st.upgrade()
                && !st.syncing_toggle.get()
                && btn.is_active()
            {
                st.set_kind(CompareKind::File);
            }
        });
    }
    {
        let st = Rc::downgrade(&state);
        folders_toggle.connect_toggled(move |btn| {
            if let Some(st) = st.upgrade()
                && !st.syncing_toggle.get()
                && btn.is_active()
            {
                st.set_kind(CompareKind::Folder);
            }
        });
    }

    // Entry validation and Enter-to-compare.
    for entry in [&left_entry, &right_entry] {
        let st = Rc::downgrade(&state);
        entry.connect_changed(move |_| {
            if let Some(st) = st.upgrade() {
                st.revalidate();
            }
        });
        let st = Rc::downgrade(&state);
        entry.connect_activate(move |_| {
            if let Some(st) = st.upgrade() {
                st.submit();
            }
        });
    }

    // Browse buttons.
    {
        let st = Rc::downgrade(&state);
        left_browse.connect_clicked(move |_| {
            if let Some(st) = st.upgrade() {
                st.browse_for(true);
            }
        });
    }
    {
        let st = Rc::downgrade(&state);
        right_browse.connect_clicked(move |_| {
            if let Some(st) = st.upgrade() {
                st.browse_for(false);
            }
        });
    }

    // Swap and Compare buttons.
    {
        let st = Rc::downgrade(&state);
        swap_button.connect_clicked(move |_| {
            if let Some(st) = st.upgrade() {
                let left = st.left_entry.text();
                let right = st.right_entry.text();
                st.left_entry.set_text(&right);
                st.right_entry.set_text(&left);
            }
        });
    }
    {
        let st = Rc::downgrade(&state);
        compare_button.connect_clicked(move |_| {
            if let Some(st) = st.upgrade() {
                st.submit();
            }
        });
    }

    // Initial focus: Compare button when both sides are prefilled and valid,
    // Right entry when Left is prefilled, otherwise Left entry.
    {
        let left_weak = left_entry.downgrade();
        let right_weak = right_entry.downgrade();
        let compare_weak = compare_button.downgrade();
        dialog.connect_map(move |_| {
            let Some(left) = left_weak.upgrade() else {
                return;
            };
            let left_filled = !left.text().trim().is_empty();
            if let (Some(right), Some(compare)) = (right_weak.upgrade(), compare_weak.upgrade()) {
                let right_filled = !right.text().trim().is_empty();
                if left_filled && right_filled && compare.is_sensitive() {
                    focus_visible(&compare);
                } else if left_filled {
                    focus_visible(&right);
                } else {
                    focus_visible(&left);
                }
            } else {
                focus_visible(&left);
            }
        });
    }

    // Header bar mode toggle keyboard navigation: Left/Right switch between
    // toggles, Down steps into the picker row.
    for (toggle, other_toggle) in [
        (&folders_toggle, &files_toggle),
        (&files_toggle, &folders_toggle),
    ] {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let other_weak = other_toggle.downgrade();
        let left_weak = left_entry.downgrade();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let masked = unmodified_check(mods);
            if !masked.is_empty() {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::Left | gdk::Key::Right => {
                    if let Some(other) = other_weak.upgrade() {
                        focus_visible(&other);
                        return glib::Propagation::Stop;
                    }
                }
                gdk::Key::Down => {
                    if let Some(entry) = left_weak.upgrade() {
                        focus_visible(&entry);
                        return glib::Propagation::Stop;
                    }
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        toggle.add_controller(keys);
    }

    // Picker row keyboard navigation: Up to header mode toggle, Down to
    // recent comparisons, Left/Right across sensitive controls (entries only
    // step out at caret start/end with no selection).
    let picker_widgets: Vec<gtk::Widget> = vec![
        left_entry.clone().upcast(),
        left_browse.clone().upcast(),
        swap_button.clone().upcast(),
        right_entry.clone().upcast(),
        right_browse.clone().upcast(),
        compare_button.clone().upcast(),
    ];
    for (idx, widget) in picker_widgets.iter().enumerate() {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let st = Rc::downgrade(&state);
        let widgets = picker_widgets.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(st) = st.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !unmodified_check(mods).is_empty() {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::Up => {
                    let target = if st.kind.get() == CompareKind::Folder {
                        &st.folders_toggle
                    } else {
                        &st.files_toggle
                    };
                    focus_visible(target);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Down => {
                    let prefer_folders = idx < 3;
                    if let Some(target) = st.first_recent_button(prefer_folders) {
                        focus_visible(&target);
                        return glib::Propagation::Stop;
                    }
                }
                gdk::Key::Left | gdk::Key::Right => {
                    let going_left = key == gdk::Key::Left;
                    if let Some(entry) = widgets[idx].downcast_ref::<gtk::Entry>() {
                        if entry.selection_bounds().is_some() {
                            return glib::Propagation::Proceed;
                        }
                        let pos = entry.position();
                        let at_edge = if going_left {
                            pos == 0
                        } else {
                            pos >= entry.text_length() as i32
                        };
                        if !at_edge {
                            return glib::Propagation::Proceed;
                        }
                    }
                    if let Some(target) = adjacent_sensitive(&widgets, idx, going_left) {
                        focus_visible(target);
                        return glib::Propagation::Stop;
                    }
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        widget.add_controller(keys);
    }

    // Keep `state` alive for as long as the dialog is open, releasing it on close.
    let keeper: Rc<RefCell<Option<Rc<State>>>> = Rc::new(RefCell::new(Some(state)));
    dialog.connect_closed(move |_| {
        let _ = keeper.borrow_mut().take();
    });

    dialog.present(Some(parent));
    dialog
}

fn build_side_picker() -> (gtk::Box, gtk::Entry, gtk::Button) {
    let entry_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    entry_row.add_css_class("linked");
    entry_row.set_hexpand(true);
    let entry = gtk::Entry::new();
    entry.set_hexpand(true);
    let browse = gtk::Button::from_icon_name("text-x-generic-symbolic");
    entry_row.append(&entry);
    entry_row.append(&browse);
    (entry_row, entry, browse)
}

impl State {
    fn set_kind(&self, kind: CompareKind) {
        if self.kind.get() == kind {
            return;
        }
        self.kind.set(kind);
        (self.on_kind_changed)(kind);
        self.sync_mode_ui();
        self.maybe_prefill_left();
        self.revalidate();
    }

    fn sync_mode_ui(&self) {
        let (left_ph, right_ph, icon_name) = match self.kind.get() {
            CompareKind::File => (
                "Path to left file",
                "Path to right file",
                "text-x-generic-symbolic",
            ),
            CompareKind::Folder => (
                "Path to left folder",
                "Path to right folder",
                "folder-open-symbolic",
            ),
        };
        self.left_entry.set_placeholder_text(Some(left_ph));
        self.right_entry.set_placeholder_text(Some(right_ph));
        self.left_browse.set_icon_name(icon_name);
        self.right_browse.set_icon_name(icon_name);
        self.sync_entry_extra_menus();
    }

    fn current_path_for_kind(&self) -> Option<&Path> {
        match self.kind.get() {
            CompareKind::File => self.current_file.as_deref(),
            CompareKind::Folder => self.current_folder.as_deref(),
        }
    }

    fn sync_entry_extra_menus(&self) {
        let label = match self.kind.get() {
            CompareKind::File => "Set to Current File",
            CompareKind::Folder => "Set to Current Folder",
        };
        if self.current_path_for_kind().is_some() {
            let menu = gio::Menu::new();
            menu.append(Some(label), Some("cmp.set-current"));
            self.left_entry.set_extra_menu(Some(&menu));
            self.right_entry.set_extra_menu(Some(&menu));
        } else {
            self.left_entry.set_extra_menu(None::<&gio::MenuModel>);
            self.right_entry.set_extra_menu(None::<&gio::MenuModel>);
        }
        self.sync_set_current_enabled();
    }

    fn sync_set_current_enabled(&self) {
        let current = self
            .current_path_for_kind()
            .map(|p| p.to_string_lossy().into_owned());
        for (entry, action) in [
            (&self.left_entry, &self.left_set_current_action),
            (&self.right_entry, &self.right_set_current_action),
        ] {
            let enabled = current
                .as_deref()
                .is_some_and(|path| entry.text().trim() != path);
            action.set_enabled(enabled);
        }
    }

    fn set_entry_to_current(&self, is_left: bool) {
        let Some(path) = self.current_path_for_kind() else {
            return;
        };
        let text = path.to_string_lossy();
        let entry = if is_left {
            &self.left_entry
        } else {
            &self.right_entry
        };
        entry.set_text(&text);
        entry.set_position(-1);
        self.revalidate();
    }

    fn maybe_prefill_left(&self) {
        let current = self.left_entry.text().to_string();
        let prev_prefill = self.left_auto_prefilled.borrow().clone();
        let can_replace = current.trim().is_empty() || prev_prefill.as_deref() == Some(&current);
        if !can_replace {
            return;
        }
        let next = match self.kind.get() {
            CompareKind::File => self
                .current_file
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            CompareKind::Folder => self
                .current_folder
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
        };
        match next {
            Some(text) => {
                self.left_entry.set_text(&text);
                *self.left_auto_prefilled.borrow_mut() = Some(text);
            }
            None => {
                if prev_prefill.is_some() {
                    self.left_entry.set_text("");
                }
                *self.left_auto_prefilled.borrow_mut() = None;
            }
        }
    }

    fn browse_for(self: &Rc<Self>, is_left: bool) {
        let entry = if is_left {
            &self.left_entry
        } else {
            &self.right_entry
        };
        let other = if is_left {
            &self.right_entry
        } else {
            &self.left_entry
        };
        let start = starting_folder_for(
            entry.text().as_str(),
            other.text().as_str(),
            &self.initial_folder,
        );
        let title = if is_left {
            match self.kind.get() {
                CompareKind::File => "Select Left File",
                CompareKind::Folder => "Select Left Folder",
            }
        } else {
            match self.kind.get() {
                CompareKind::File => "Select Right File",
                CompareKind::Folder => "Select Right Folder",
            }
        };
        let weak = Rc::downgrade(self);
        match self.kind.get() {
            CompareKind::File => {
                let request = ChooserRequest::open_file(title)
                    .accept_label("Select")
                    .initial_folder(Some(start))
                    .show_recent_folders(self.remember_recent);
                file_chooser_dialog::choose_file(&self.dialog, request, move |picked| {
                    if let (Some(st), Some(path)) = (weak.upgrade(), picked) {
                        let target = if is_left {
                            &st.left_entry
                        } else {
                            &st.right_entry
                        };
                        target.set_text(&path.to_string_lossy());
                    }
                });
            }
            CompareKind::Folder => {
                let request = ChooserRequest::select_folder(title)
                    .accept_label("Select")
                    .initial_folder(Some(start))
                    .show_recent_folders(self.remember_recent);
                file_chooser_dialog::choose_folder(&self.dialog, request, move |picked| {
                    if let (Some(st), Some(path)) = (weak.upgrade(), picked) {
                        let target = if is_left {
                            &st.left_entry
                        } else {
                            &st.right_entry
                        };
                        target.set_text(&path.to_string_lossy());
                    }
                });
            }
        }
    }

    fn revalidate(&self) -> Validation {
        let left_raw = self.left_entry.text();
        let right_raw = self.right_entry.text();
        let has_any = !left_raw.trim().is_empty() || !right_raw.trim().is_empty();
        self.swap_button.set_sensitive(has_any);
        self.sync_set_current_enabled();

        let result = validate_pair(self.kind.get(), left_raw.as_str(), right_raw.as_str());
        match &result {
            Validation::Invalid { left, right } => {
                set_invalid_class(&self.left_entry, *left);
                set_invalid_class(&self.right_entry, *right);
                self.compare_button.set_sensitive(false);
            }
            Validation::Ready(_, _) => {
                set_invalid_class(&self.left_entry, false);
                set_invalid_class(&self.right_entry, false);
                self.compare_button.set_sensitive(true);
            }
        }
        result
    }

    fn submit(&self) {
        if let Validation::Ready(left, right) = self.revalidate() {
            let kind = self.kind.get();
            self.dialog.close();
            (self.on_open)(kind, left, right);
        }
    }

    fn populate_from(&self, entry: &RecentComparison) {
        self.syncing_toggle.set(true);
        match entry.kind {
            CompareKind::File => self.files_toggle.set_active(true),
            CompareKind::Folder => self.folders_toggle.set_active(true),
        }
        self.syncing_toggle.set(false);
        self.kind.set(entry.kind);
        (self.on_kind_changed)(entry.kind);
        self.sync_mode_ui();
        self.left_entry.set_text(&entry.left.to_string_lossy());
        self.right_entry.set_text(&entry.right.to_string_lossy());
        self.revalidate();
        if self.compare_button.is_sensitive() {
            focus_visible(&self.compare_button);
        } else {
            focus_visible(&self.left_entry);
        }
    }

    fn open_recent(&self, entry: &RecentComparison) {
        let kind = entry.kind;
        let left = entry.left.clone();
        let right = entry.right.clone();
        self.dialog.close();
        (self.on_open)(kind, left, right);
    }

    fn first_recent_button(&self, prefer_folders: bool) -> Option<gtk::Button> {
        let (primary, secondary) = if prefer_folders {
            (&self.recent_folder_buttons, &self.recent_file_buttons)
        } else {
            (&self.recent_file_buttons, &self.recent_folder_buttons)
        };
        primary
            .borrow()
            .first()
            .map(|(main, _)| main.clone())
            .or_else(|| secondary.borrow().first().map(|(main, _)| main.clone()))
    }

    fn remove_recent_entry(
        self: &Rc<Self>,
        kind: CompareKind,
        left: &Path,
        right: &Path,
        index: usize,
        restore_focus: bool,
    ) {
        self.recent.remove(kind, left, right);
        self.rebuild_recent_list();
        if !restore_focus {
            return;
        }
        let target: gtk::Widget = {
            let (same, other) = match kind {
                CompareKind::Folder => (&self.recent_folder_buttons, &self.recent_file_buttons),
                CompareKind::File => (&self.recent_file_buttons, &self.recent_folder_buttons),
            };
            let same_ref = same.borrow();
            if !same_ref.is_empty() {
                same_ref[index.min(same_ref.len() - 1)].0.clone().upcast()
            } else {
                let other_ref = other.borrow();
                if !other_ref.is_empty() {
                    other_ref[index.min(other_ref.len() - 1)].0.clone().upcast()
                } else {
                    self.left_entry.clone().upcast()
                }
            }
        };
        let target_weak = target.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(widget) = target_weak.upgrade() {
                focus_visible(&widget);
            }
        });
    }

    fn rebuild_recent_list(self: &Rc<Self>) {
        while let Some(child) = self.recent_container.first_child() {
            self.recent_container.remove(&child);
        }
        self.recent_folder_buttons.borrow_mut().clear();
        self.recent_file_buttons.borrow_mut().clear();

        if !self.remember_recent {
            let note = gtk::Label::new(Some(
                "Recent comparisons are turned off in Manage App → Behavior.",
            ));
            note.set_xalign(0.0);
            note.set_wrap(true);
            note.add_css_class("dim-label");
            self.recent_container.append(&note);
            return;
        }

        let entries = self.recent.pruned_entries();
        if entries.is_empty() {
            let note = gtk::Label::new(Some("No recent comparisons yet."));
            note.set_xalign(0.0);
            note.add_css_class("dim-label");
            self.recent_container.append(&note);
            return;
        }

        let folders: Vec<RecentComparison> = entries
            .iter()
            .filter(|e| e.kind == CompareKind::Folder)
            .take(MAX_RECENT_COMPARISONS_PER_KIND)
            .cloned()
            .collect();
        let files: Vec<RecentComparison> = entries
            .iter()
            .filter(|e| e.kind == CompareKind::File)
            .take(MAX_RECENT_COMPARISONS_PER_KIND)
            .cloned()
            .collect();

        let home = glib::home_dir();
        let columns = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        columns.set_homogeneous(true);

        let (folder_col, folder_btns) = self.build_recent_column(
            "Folders",
            "No recent folders.",
            CompareKind::Folder,
            folders,
            &home,
        );
        let (file_col, file_btns) =
            self.build_recent_column("Files", "No recent files.", CompareKind::File, files, &home);

        *self.recent_folder_buttons.borrow_mut() = folder_btns;
        *self.recent_file_buttons.borrow_mut() = file_btns;

        columns.append(&folder_col);
        columns.append(&file_col);
        self.recent_container.append(&columns);
    }

    fn build_recent_column(
        self: &Rc<Self>,
        heading: &str,
        empty_text: &str,
        kind: CompareKind,
        entries: Vec<RecentComparison>,
        home: &Path,
    ) -> (gtk::Box, Vec<(gtk::Button, gtk::Button)>) {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        col.set_hexpand(true);

        let header = gtk::Label::new(Some(heading));
        header.set_xalign(0.0);
        header.add_css_class("caption-heading");
        header.add_css_class("dim-label");
        col.append(&header);

        if entries.is_empty() {
            let note = gtk::Label::new(Some(empty_text));
            note.set_xalign(0.0);
            note.add_css_class("dim-label");
            note.add_css_class("caption");
            col.append(&note);
            return (col, Vec::new());
        }

        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let mut buttons = Vec::with_capacity(entries.len());

        for (index, entry) in entries.into_iter().enumerate() {
            let row = gtk::Overlay::new();
            row.add_css_class("based-overlay-row");
            let main_btn = gtk::Button::new();
            main_btn.add_css_class("flat");
            main_btn.set_hexpand(true);

            let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            inner.set_margin_end(36);
            let icon_name = match entry.kind {
                CompareKind::File => "text-x-generic-symbolic",
                CompareKind::Folder => "folder-symbolic",
            };
            let icon = gtk::Image::from_icon_name(icon_name);
            icon.add_css_class("dim-label");

            let text_col = gtk::Box::new(gtk::Orientation::Vertical, 1);
            text_col.set_hexpand(true);
            let title_text = format!(
                "{}  ⇄  {}",
                short_name(&entry.left),
                short_name(&entry.right)
            );
            let title = gtk::Label::new(Some(&title_text));
            title.set_xalign(0.0);
            title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);

            let sub_text = format!(
                "{}  |  {}",
                display_path(&entry.left, home),
                display_path(&entry.right, home)
            );
            let sub = gtk::Label::new(Some(&sub_text));
            sub.set_xalign(0.0);
            sub.set_ellipsize(gtk::pango::EllipsizeMode::Start);
            sub.add_css_class("dim-label");
            sub.add_css_class("caption");

            text_col.append(&title);
            text_col.append(&sub);
            inner.append(&icon);
            inner.append(&text_col);
            main_btn.set_child(Some(&inner));

            // Left-click / Enter / Space: open immediately.
            {
                let st = Rc::downgrade(self);
                let entry_open = entry.clone();
                main_btn.connect_clicked(move |_| {
                    if let Some(st) = st.upgrade() {
                        st.open_recent(&entry_open);
                    }
                });
            }

            // Alt+Enter / Alt+Space / Menu / Shift+F10: populate; Delete:
            // remove; Up/Down: traverse column (Up from top returns to picker);
            // Left/Right: jump between Folders and Files columns.
            {
                let keys = gtk::EventControllerKey::new();
                keys.set_propagation_phase(gtk::PropagationPhase::Capture);
                let st = Rc::downgrade(self);
                let entry_key = entry.clone();
                keys.connect_key_pressed(move |_, key, _, mods| {
                    let Some(st) = st.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    let masked = unmodified_check(mods);
                    let is_activate =
                        matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space);
                    if (masked == gdk::ModifierType::ALT_MASK && is_activate)
                        || crate::ui::is_context_menu_key(key, mods)
                    {
                        st.populate_from(&entry_key);
                        return glib::Propagation::Stop;
                    }
                    if masked.is_empty() && key == gdk::Key::Delete {
                        st.remove_recent_entry(
                            entry_key.kind,
                            &entry_key.left,
                            &entry_key.right,
                            index,
                            true,
                        );
                        return glib::Propagation::Stop;
                    }
                    if masked.is_empty() && matches!(key, gdk::Key::Up | gdk::Key::Down) {
                        let buttons = match kind {
                            CompareKind::Folder => st.recent_folder_buttons.borrow(),
                            CompareKind::File => st.recent_file_buttons.borrow(),
                        };
                        if key == gdk::Key::Up {
                            if let Some(prev) = index.checked_sub(1).and_then(|i| buttons.get(i)) {
                                focus_visible(&prev.0);
                            } else {
                                let picker = match kind {
                                    CompareKind::Folder => &st.left_entry,
                                    CompareKind::File => &st.right_entry,
                                };
                                focus_visible(picker);
                            }
                            return glib::Propagation::Stop;
                        }
                        if let Some(next) = buttons.get(index + 1) {
                            focus_visible(&next.0);
                            return glib::Propagation::Stop;
                        }
                    }
                    if masked.is_empty()
                        && ((kind == CompareKind::Folder && key == gdk::Key::Right)
                            || (kind == CompareKind::File && key == gdk::Key::Left))
                    {
                        let other = match kind {
                            CompareKind::Folder => st.recent_file_buttons.borrow(),
                            CompareKind::File => st.recent_folder_buttons.borrow(),
                        };
                        if let Some(target) = other
                            .get(index.min(other.len().saturating_sub(1)))
                            .map(|(main, _)| main)
                        {
                            focus_visible(target);
                            return glib::Propagation::Stop;
                        }
                    }
                    glib::Propagation::Proceed
                });
                main_btn.add_controller(keys);
            }

            // Right-click immediately populates Left / Right fields.
            {
                let click = gtk::GestureClick::new();
                click.set_button(gdk::BUTTON_SECONDARY);
                let st = Rc::downgrade(self);
                let entry_pop = entry.clone();
                click.connect_pressed(move |gesture, _, _, _| {
                    let Some(st) = st.upgrade() else {
                        return;
                    };
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    st.populate_from(&entry_pop);
                });
                main_btn.add_controller(click);
            }

            let remove_btn = gtk::Button::from_icon_name("window-close-symbolic");
            remove_btn.add_css_class("flat");
            remove_btn.add_css_class("circular");
            remove_btn.set_halign(gtk::Align::End);
            remove_btn.set_valign(gtk::Align::Center);
            remove_btn.set_margin_end(4);
            remove_btn.set_focus_on_click(false);
            {
                let keys = gtk::EventControllerKey::new();
                keys.set_propagation_phase(gtk::PropagationPhase::Capture);
                let st = Rc::downgrade(self);
                let main_weak = main_btn.downgrade();
                keys.connect_key_pressed(move |_, key, _, mods| {
                    let Some(st) = st.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    if !unmodified_check(mods).is_empty() {
                        return glib::Propagation::Proceed;
                    }
                    match key {
                        gdk::Key::Left => {
                            if let Some(main) = main_weak.upgrade() {
                                focus_visible(&main);
                                return glib::Propagation::Stop;
                            }
                        }
                        gdk::Key::Right if kind == CompareKind::Folder => {
                            let other = st.recent_file_buttons.borrow();
                            if let Some(target) = other
                                .get(index.min(other.len().saturating_sub(1)))
                                .map(|(main, _)| main)
                            {
                                focus_visible(target);
                                return glib::Propagation::Stop;
                            }
                        }
                        gdk::Key::Up => {
                            let buttons = match kind {
                                CompareKind::Folder => st.recent_folder_buttons.borrow(),
                                CompareKind::File => st.recent_file_buttons.borrow(),
                            };
                            if let Some(prev) = index.checked_sub(1).and_then(|i| buttons.get(i)) {
                                focus_visible(&prev.1);
                            } else {
                                let picker = match kind {
                                    CompareKind::Folder => &st.left_entry,
                                    CompareKind::File => &st.right_entry,
                                };
                                focus_visible(picker);
                            }
                            return glib::Propagation::Stop;
                        }
                        gdk::Key::Down => {
                            let buttons = match kind {
                                CompareKind::Folder => st.recent_folder_buttons.borrow(),
                                CompareKind::File => st.recent_file_buttons.borrow(),
                            };
                            if let Some(next) = buttons.get(index + 1) {
                                focus_visible(&next.1);
                                return glib::Propagation::Stop;
                            }
                        }
                        _ => {}
                    }
                    glib::Propagation::Proceed
                });
                remove_btn.add_controller(keys);
            }
            {
                let st = Rc::downgrade(self);
                let entry_rm = entry.clone();
                let remove_weak = remove_btn.downgrade();
                let main_weak = main_btn.downgrade();
                remove_btn.connect_clicked(move |_| {
                    if let Some(st) = st.upgrade() {
                        let had_focus = remove_weak.upgrade().is_some_and(|w| w.is_focus())
                            || main_weak.upgrade().is_some_and(|w| w.is_focus());
                        st.remove_recent_entry(
                            entry_rm.kind,
                            &entry_rm.left,
                            &entry_rm.right,
                            index,
                            had_focus,
                        );
                    }
                });
            }

            row.set_child(Some(&main_btn));
            row.add_overlay(&remove_btn);
            list.append(&row);
            buttons.push((main_btn, remove_btn));
        }

        col.append(&list);
        (col, buttons)
    }
}

fn unmodified_check(mods: gdk::ModifierType) -> gdk::ModifierType {
    mods & (gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::SHIFT_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SUPER_MASK)
}

fn adjacent_sensitive(
    widgets: &[gtk::Widget],
    index: usize,
    going_left: bool,
) -> Option<&gtk::Widget> {
    if going_left {
        (0..index).rev().find_map(|i| {
            let w = &widgets[i];
            w.is_sensitive().then_some(w)
        })
    } else {
        (index + 1..widgets.len()).find_map(|i| {
            let w = &widgets[i];
            w.is_sensitive().then_some(w)
        })
    }
}

fn focus_visible(widget: &impl IsA<gtk::Widget>) {
    widget.grab_focus();
    if let Some(window) = widget.root().and_downcast::<gtk::Window>() {
        window.set_focus_visible(true);
    }
}

fn short_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn starting_folder_for(primary: &str, fallback: &str, default_dir: &Path) -> PathBuf {
    for raw in [primary, fallback] {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = Path::new(trimmed);
        if path.is_dir() {
            return path.to_path_buf();
        }
        if let Some(parent) = path.parent()
            && parent.is_dir()
        {
            return parent.to_path_buf();
        }
    }
    default_dir.to_path_buf()
}

fn set_invalid_class(entry: &gtk::Entry, invalid: bool) {
    if invalid {
        entry.add_css_class(INVALID_PATH_CLASS);
    } else {
        entry.remove_css_class(INVALID_PATH_CLASS);
    }
}

fn validate_side(kind: CompareKind, raw: &str) -> Result<Option<PathBuf>, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err(());
    }
    let canon = fs::canonicalize(path).map_err(|_| ())?;
    let matches_kind = match kind {
        CompareKind::File => canon.is_file(),
        CompareKind::Folder => canon.is_dir(),
    };
    if matches_kind {
        Ok(Some(canon))
    } else {
        Err(())
    }
}

fn validate_pair(kind: CompareKind, left_raw: &str, right_raw: &str) -> Validation {
    let left_res = validate_side(kind, left_raw);
    let right_res = validate_side(kind, right_raw);
    match (left_res, right_res) {
        (Ok(Some(left)), Ok(Some(right))) => {
            if left == right {
                Validation::Invalid {
                    left: true,
                    right: true,
                }
            } else {
                Validation::Ready(left, right)
            }
        }
        (left_ok, right_ok) => Validation::Invalid {
            left: left_ok.is_err(),
            right: right_ok.is_err(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "based-compare-dialog-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validate_pair_checks_kind_existence_and_identity() {
        let dir = temp_dir("validate");
        let f1 = dir.join("a.txt");
        let f2 = dir.join("b.txt");
        let d1 = dir.join("d1");
        let d2 = dir.join("d2");
        fs::write(&f1, "a").unwrap();
        fs::write(&f2, "b").unwrap();
        fs::create_dir(&d1).unwrap();
        fs::create_dir(&d2).unwrap();

        assert_eq!(
            validate_pair(CompareKind::File, "", &f1.to_string_lossy()),
            Validation::Invalid {
                left: false,
                right: false,
            }
        );
        assert_eq!(
            validate_pair(CompareKind::File, "relative.txt", &f1.to_string_lossy()),
            Validation::Invalid {
                left: true,
                right: false,
            }
        );
        assert_eq!(
            validate_pair(
                CompareKind::File,
                &f1.to_string_lossy(),
                &f1.to_string_lossy()
            ),
            Validation::Invalid {
                left: true,
                right: true,
            }
        );
        assert_eq!(
            validate_pair(
                CompareKind::File,
                &d1.to_string_lossy(),
                &f1.to_string_lossy()
            ),
            Validation::Invalid {
                left: true,
                right: false,
            }
        );
        assert!(matches!(
            validate_pair(
                CompareKind::File,
                &f1.to_string_lossy(),
                &f2.to_string_lossy()
            ),
            Validation::Ready(_, _)
        ));
        assert_eq!(
            validate_pair(
                CompareKind::Folder,
                &f1.to_string_lossy(),
                &d1.to_string_lossy()
            ),
            Validation::Invalid {
                left: true,
                right: false,
            }
        );
        assert_eq!(
            validate_pair(
                CompareKind::Folder,
                &d1.to_string_lossy(),
                &d1.to_string_lossy()
            ),
            Validation::Invalid {
                left: true,
                right: true,
            }
        );
        assert!(matches!(
            validate_pair(
                CompareKind::Folder,
                &d1.to_string_lossy(),
                &d2.to_string_lossy()
            ),
            Validation::Ready(_, _)
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
