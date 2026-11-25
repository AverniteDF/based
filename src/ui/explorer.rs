//! Optional, collapsible folder-scoped File Explorer sidebar.
//!
//! Backed by `gtk::ListView` + `gtk::SingleSelection` + `gtk::TreeListModel`,
//! loading subdirectories lazily only when a folder row is expanded.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::explorer::{self, ExplorerEntry};

const HIDDEN_SHOWN_ICON: &str = "view-reveal-symbolic";
const HIDDEN_CONCEALED_ICON: &str = "view-conceal-symbolic";
const AUTO_REFRESH_INTERVAL_SECS: u32 = 3;
const POPOVER_MIN_WIDTH: i32 = 240;
const POPOVER_MAX_WIDTH: i32 = 560;
const POPOVER_SCROLL_SUBDIR_THRESHOLD: usize = 24;
const DIFFS_POPOVER_SCROLL_THRESHOLD: usize = 12;

type ListDiffsCallback = Rc<dyn Fn(&Path) -> Vec<PathBuf>>;

pub(crate) struct ExplorerPanel {
    pub(crate) root: gtk::Box,
    pub(crate) top_bar: gtk::Box,
    pub(crate) folder_popover: gtk::Popover,
    pub(crate) diffs_popover: gtk::Popover,
    #[cfg(test)]
    pub(crate) folder_button: gtk::Button,
    #[cfg(test)]
    pub(crate) collapse_button: gtk::Button,
    pub(crate) diffs_button: gtk::Button,
    diffs_symbol: gtk::Label,
    diffs_count_label: gtk::Label,
    folder_label: gtk::Label,
    pub(crate) hidden_toggle_button: gtk::Button,
    list_view: gtk::ListView,
    root_folder: RefCell<Option<PathBuf>>,
    show_hidden: Cell<bool>,
    selection: RefCell<Option<gtk::SingleSelection>>,
    tree_model: RefCell<Option<gtk::TreeListModel>>,
    last_snapshot: RefCell<Vec<(PathBuf, Vec<ExplorerEntry>)>>,
    last_highlighted_path: RefCell<Option<PathBuf>>,
    diffed_files: RefCell<Vec<PathBuf>>,
    auto_refresh_timer: RefCell<Option<glib::SourceId>>,
    on_open_file: Rc<dyn Fn(&Path)>,
    on_select_folder: Rc<dyn Fn(&Path)>,
    on_list_diffs: ListDiffsCallback,
}

impl ExplorerPanel {
    pub(crate) fn new(
        on_open_file: impl Fn(&Path) + 'static,
        on_select_folder: impl Fn(&Path) + 'static,
        on_list_diffs: impl Fn(&Path) -> Vec<PathBuf> + 'static,
    ) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("explorer-panel");
        root.set_size_request(180, -1);
        root.set_visible(false);

        let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        top_bar.add_css_class("explorer-top-bar");

        let folder_label = gtk::Label::new(None);
        folder_label.set_xalign(0.0);
        folder_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let folder_button = gtk::Button::new();
        folder_button.set_child(Some(&folder_label));
        folder_button.add_css_class("flat");
        folder_button.set_focus_on_click(false);
        folder_button.set_valign(gtk::Align::Center);
        folder_button.set_hexpand(true);
        folder_button.set_halign(gtk::Align::Start);
        top_bar.append(&folder_button);

        let folder_popover = gtk::Popover::new();
        folder_popover.add_css_class("explorer-folder-popover");
        folder_popover.set_parent(&folder_button);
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

        let collapse_button = gtk::Button::from_icon_name("go-previous-symbolic");
        collapse_button.add_css_class("flat");
        collapse_button.set_focus_on_click(false);
        collapse_button.set_valign(gtk::Align::Center);
        collapse_button.set_tooltip_text(Some("Hide Folder Sidebar"));
        collapse_button.set_action_name(Some("win.close-explorer"));
        top_bar.append(&collapse_button);

        let factory = build_row_factory();
        let list_view = gtk::ListView::new(None::<gtk::SelectionModel>, Some(factory));
        list_view.set_single_click_activate(true);
        list_view.add_css_class("navigation-sidebar");
        list_view.add_css_class("explorer-tree");

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("explorer-tree-scroller");
        scroller.set_child(Some(&list_view));
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        status_bar.add_css_class("status-bar");

        let diffs_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let diffs_symbol = gtk::Label::new(Some("▲"));
        diffs_symbol.add_css_class("caption");
        diffs_symbol.add_css_class("diffs-delta");
        diffs_symbol.add_css_class("diffs-clean");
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
        diffs_button.set_tooltip_text(Some("Baselines synced"));
        status_bar.append(&diffs_button);

        let diffs_popover = gtk::Popover::new();
        diffs_popover.add_css_class("explorer-diffs-popover");
        diffs_popover.set_parent(&diffs_button);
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

        let hidden_toggle_button = gtk::Button::from_icon_name(HIDDEN_CONCEALED_ICON);
        hidden_toggle_button.add_css_class("flat");
        hidden_toggle_button.add_css_class("status-bar-button");
        hidden_toggle_button.set_focus_on_click(false);
        hidden_toggle_button.set_valign(gtk::Align::Center);
        hidden_toggle_button.set_cursor_from_name(Some("pointer"));
        hidden_toggle_button.set_tooltip_text(Some("Show Hidden Files"));
        hidden_toggle_button.set_action_name(Some("win.explorer-show-hidden"));
        status_bar.append(&hidden_toggle_button);

        root.append(&top_bar);
        root.append(&scroller);
        root.append(&status_bar);

        let this = Rc::new(Self {
            root: root.clone(),
            top_bar,
            folder_popover,
            diffs_popover,
            #[cfg(test)]
            folder_button: folder_button.clone(),
            #[cfg(test)]
            collapse_button,
            diffs_button: diffs_button.clone(),
            diffs_symbol,
            diffs_count_label,
            folder_label,
            hidden_toggle_button,
            list_view: list_view.clone(),
            root_folder: RefCell::new(None),
            show_hidden: Cell::new(false),
            selection: RefCell::new(None),
            tree_model: RefCell::new(None),
            last_snapshot: RefCell::new(Vec::new()),
            last_highlighted_path: RefCell::new(None),
            diffed_files: RefCell::new(Vec::new()),
            auto_refresh_timer: RefCell::new(None),
            on_open_file: Rc::new(on_open_file),
            on_select_folder: Rc::new(on_select_folder),
            on_list_diffs: Rc::new(on_list_diffs),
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
        }

        {
            let weak = Rc::downgrade(&this);
            diffs_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_diffs_popover();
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

        this
    }

    pub(crate) fn root_folder(&self) -> Option<PathBuf> {
        self.root_folder.borrow().clone()
    }

    pub(crate) fn has_folder(&self) -> bool {
        self.root_folder.borrow().is_some()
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
        if self.show_hidden.replace(show) != show {
            self.refresh();
        }
    }

    pub(crate) fn set_folder(&self, dir: &Path) -> Result<(), String> {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let listing = explorer::list_directory(&canonical, self.show_hidden.get())?;

        self.folder_label
            .set_text(&explorer::folder_display_name(&canonical));
        *self.root_folder.borrow_mut() = Some(canonical.clone());

        self.install_tree_model(listing.entries.clone());
        *self.last_snapshot.borrow_mut() = vec![(canonical, listing.entries)];
        self.refresh_diffs();
        Ok(())
    }

    pub(crate) fn refresh_diffs(&self) {
        let files = self
            .root_folder
            .borrow()
            .as_deref()
            .map(|root| (self.on_list_diffs)(root))
            .unwrap_or_default();
        let count = files.len();
        if count == 0 {
            self.diffs_symbol.add_css_class("diffs-clean");
            self.diffs_symbol.remove_css_class("diffs-dirty");
            self.diffs_button.add_css_class("diffs-clean-button");
            self.diffs_button.set_cursor_from_name(None);
            self.diffs_count_label.set_visible(false);
            self.diffs_count_label.set_text("");
            self.diffs_button.set_tooltip_text(Some("Baselines synced"));
        } else {
            self.diffs_symbol.remove_css_class("diffs-clean");
            self.diffs_symbol.add_css_class("diffs-dirty");
            self.diffs_button.remove_css_class("diffs-clean-button");
            self.diffs_button.set_cursor_from_name(Some("pointer"));
            self.diffs_count_label.set_text(&format!("× {count}"));
            self.diffs_count_label.set_visible(true);
            self.diffs_button
                .set_tooltip_text(Some("Unsynced baselines"));
        }
        *self.diffed_files.borrow_mut() = files;
    }

    fn open_diffs_popover(&self) {
        self.refresh_diffs();
        let Some(root) = self.root_folder.borrow().clone() else {
            return;
        };
        let files = self.diffed_files.borrow().clone();
        if files.is_empty() {
            return;
        }

        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        list.set_margin_top(6);
        list.set_margin_bottom(6);
        list.set_margin_start(6);
        list.set_margin_end(6);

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
            let popover = self.diffs_popover.clone();
            let on_open = self.on_open_file.clone();
            let target = path.clone();
            button.connect_clicked(move |_| {
                popover.popdown();
                on_open(&target);
            });
            list.append(&button);
        }

        let child: gtk::Widget = if files.len() > DIFFS_POPOVER_SCROLL_THRESHOLD {
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_child(Some(&list));
            scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scroller.set_propagate_natural_width(true);
            scroller.set_max_content_width(POPOVER_MAX_WIDTH);
            scroller.set_propagate_natural_height(true);
            scroller.set_max_content_height(260);
            scroller.upcast()
        } else {
            let clamp = adw::Clamp::new();
            clamp.set_maximum_size(POPOVER_MAX_WIDTH);
            clamp.set_tightening_threshold(POPOVER_MAX_WIDTH);
            clamp.set_child(Some(&list));
            clamp.upcast()
        };

        self.diffs_popover.set_child(Some(&child));
        self.diffs_popover.popup();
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
        if let Some(source_id) = self.auto_refresh_timer.borrow_mut().take() {
            source_id.remove();
        }
    }

    fn open_folder_popover(self: &Rc<Self>) {
        if self.rebuild_folder_popover() {
            self.folder_popover.popup();
        }
    }

    fn rebuild_folder_popover(self: &Rc<Self>) -> bool {
        let Some(root) = self.root_folder.borrow().clone() else {
            return false;
        };
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_size_request(POPOVER_MIN_WIDTH, -1);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        let breadcrumbs_box = adw::WrapBox::new();
        breadcrumbs_box.set_child_spacing(2);
        breadcrumbs_box.set_line_spacing(2);

        let segments = explorer::path_breadcrumbs(&root);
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
                let popover = self.folder_popover.clone();
                let on_select = self.on_select_folder.clone();
                let target = segment.path.clone();
                button.connect_clicked(move |_| {
                    popover.popdown();
                    on_select(&target);
                });
                breadcrumbs_box.append(&button);
            } else {
                let current = gtk::Label::new(Some(&segment.label));
                current.add_css_class("explorer-breadcrumb-current");
                breadcrumbs_box.append(&current);
            }
        }
        content.append(&breadcrumbs_box);

        let subdirs: Vec<ExplorerEntry> = explorer::list_directory(&root, self.show_hidden.get())
            .map(|listing| listing.entries.into_iter().filter(|e| e.is_dir).collect())
            .unwrap_or_default();
        if !subdirs.is_empty() {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

            let subdir_count = subdirs.len();
            let subdirs_box = adw::WrapBox::new();
            subdirs_box.set_child_spacing(4);
            subdirs_box.set_line_spacing(4);

            for entry in subdirs {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                row.append(&gtk::Image::from_icon_name("folder-symbolic"));
                row.append(&gtk::Label::new(Some(&entry.name)));
                let button = gtk::Button::new();
                button.set_child(Some(&row));
                button.add_css_class("flat");
                button.add_css_class("explorer-subdir-button");
                button.set_focus_on_click(false);
                let popover = self.folder_popover.clone();
                let on_select = self.on_select_folder.clone();
                let target = entry.path;
                button.connect_clicked(move |_| {
                    popover.popdown();
                    on_select(&target);
                });
                subdirs_box.append(&button);
            }

            if subdir_count > POPOVER_SCROLL_SUBDIR_THRESHOLD {
                let scroller = gtk::ScrolledWindow::new();
                scroller.set_child(Some(&subdirs_box));
                scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
                scroller.set_propagate_natural_width(true);
                scroller.set_max_content_width(POPOVER_MAX_WIDTH - 12);
                scroller.set_propagate_natural_height(true);
                scroller.set_max_content_height(180);
                content.append(&scroller);
            } else {
                content.append(&subdirs_box);
            }
        }

        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let browse_row = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        let browse_label = gtk::Label::new(Some("Browse…"));
        browse_label.set_xalign(0.0);
        browse_label.set_hexpand(true);
        browse_row.append(&browse_label);
        let browse_accel = gtk::Label::new(Some("Shift+Ctrl+O"));
        browse_accel.add_css_class("dim-label");
        browse_accel.add_css_class("caption");
        browse_accel.set_halign(gtk::Align::End);
        browse_row.append(&browse_accel);

        let browse_button = gtk::Button::new();
        browse_button.set_child(Some(&browse_row));
        browse_button.add_css_class("flat");
        browse_button.add_css_class("explorer-other-folder-button");
        browse_button.set_focus_on_click(false);
        browse_button.set_halign(gtk::Align::Fill);
        browse_button.set_hexpand(true);
        {
            let popover = self.folder_popover.clone();
            browse_button.connect_clicked(move |button| {
                popover.popdown();
                let _ = button.activate_action("win.open-folder", None);
            });
        }
        content.append(&browse_button);

        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(POPOVER_MAX_WIDTH);
        clamp.set_tightening_threshold(POPOVER_MAX_WIDTH);
        clamp.set_child(Some(&content));
        self.folder_popover.set_child(Some(&clamp));
        true
    }

    pub(crate) fn refresh(&self) {
        let Some(root) = self.root_folder.borrow().clone() else {
            return;
        };
        let expanded = self.expanded_directories();
        let show_hidden = self.show_hidden.get();
        if let Ok(listing) = explorer::list_directory(&root, show_hidden) {
            self.install_tree_model(listing.entries);
            self.restore_expanded_directories(&expanded);
            let snapshot = self.capture_snapshot(&root, &self.expanded_directories());
            *self.last_snapshot.borrow_mut() = snapshot;
            let highlighted = self.last_highlighted_path.borrow().clone();
            if let Some(path) = highlighted {
                self.highlight_path(&path);
            }
        }
        self.refresh_diffs();
    }

    fn poll_changes(&self) {
        let Some(root) = self.root_folder.borrow().clone() else {
            return;
        };
        let expanded = self.expanded_directories();
        let current = self.capture_snapshot(&root, &expanded);
        if current != *self.last_snapshot.borrow()
            && let Some((_, root_entries)) = current.first()
        {
            self.install_tree_model(root_entries.clone());
            self.restore_expanded_directories(&expanded);
            let updated = self.capture_snapshot(&root, &self.expanded_directories());
            *self.last_snapshot.borrow_mut() = updated;
            let highlighted = self.last_highlighted_path.borrow().clone();
            if let Some(path) = highlighted {
                self.highlight_path(&path);
            }
        }
        self.refresh_diffs();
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

    fn capture_snapshot(
        &self,
        root: &Path,
        expanded: &[PathBuf],
    ) -> Vec<(PathBuf, Vec<ExplorerEntry>)> {
        let show_hidden = self.show_hidden.get();
        let mut snapshot = Vec::with_capacity(1 + expanded.len());
        if let Ok(listing) = explorer::list_directory(root, show_hidden) {
            snapshot.push((root.to_path_buf(), listing.entries));
        }
        for dir in expanded {
            if let Ok(listing) = explorer::list_directory(dir, show_hidden) {
                snapshot.push((dir.clone(), listing.entries));
            }
        }
        snapshot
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
        let selection = gtk::SingleSelection::new(Some(tree_model.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);

        self.list_view.set_model(Some(&selection));
        *self.tree_model.borrow_mut() = Some(tree_model);
        *self.selection.borrow_mut() = Some(selection);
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
            row.set_expanded(!row.is_expanded());
        } else {
            (self.on_open_file)(&path);
        }
    }

    /// Highlight the row matching `path` if it is already visible in the tree
    /// (without expanding collapsed folders or stealing keyboard focus).
    pub(crate) fn highlight_path(&self, path: &Path) {
        *self.last_highlighted_path.borrow_mut() = Some(path.to_path_buf());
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
            let Some(item) = row.item() else {
                continue;
            };
            let Ok(boxed) = item.downcast::<glib::BoxedAnyObject>() else {
                continue;
            };
            let entry_path = boxed.borrow::<ExplorerEntry>().path.clone();
            let entry_canon = entry_path.canonicalize().unwrap_or(entry_path);
            if entry_canon == target {
                selection.set_selected(pos);
                return;
            }
        }
        selection.set_selected(gtk::INVALID_LIST_POSITION);
    }

    #[cfg(test)]
    pub(crate) fn tree_model(&self) -> Option<gtk::TreeListModel> {
        self.tree_model.borrow().clone()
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

fn store_from_entries(entries: Vec<ExplorerEntry>) -> gio::ListStore {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    for entry in entries {
        store.append(&glib::BoxedAnyObject::new(entry));
    }
    store
}

fn build_row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let expander = gtk::TreeExpander::new();
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let icon = gtk::Image::new();
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        row_box.append(&icon);
        row_box.append(&label);
        expander.set_child(Some(&row_box));
        list_item.set_child(Some(&expander));
    });
    factory.connect_bind(|_, list_item| {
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
            icon.set_icon_name(Some(if entry.is_dir {
                "folder-symbolic"
            } else {
                "text-x-generic-symbolic"
            }));
            label.set_text(&entry.name);
        }
    });
    factory.connect_unbind(|_, list_item| {
        if let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>()
            && let Some(expander) = list_item
                .child()
                .and_then(|w| w.downcast::<gtk::TreeExpander>().ok())
        {
            expander.set_list_row(None);
        }
    });
    factory
}
