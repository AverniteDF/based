//! Optional, collapsible folder-scoped File Explorer sidebar.
//!
//! Backed by `gtk::ListView` + `gtk::SingleSelection` + `gtk::TreeListModel`,
//! loading subdirectories lazily only when a folder row is expanded.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::core::explorer::{self, ExplorerEntry};
use crate::ui::display_path;

pub(crate) struct ExplorerPanel {
    pub(crate) root: gtk::Box,
    pub(crate) top_bar: gtk::Box,
    #[cfg(test)]
    pub(crate) open_folder_button: gtk::Button,
    #[cfg(test)]
    pub(crate) collapse_button: gtk::Button,
    path_label: gtk::Label,
    list_view: gtk::ListView,
    root_folder: RefCell<Option<PathBuf>>,
    show_hidden: Cell<bool>,
    selection: RefCell<Option<gtk::SingleSelection>>,
    tree_model: RefCell<Option<gtk::TreeListModel>>,
    on_open_file: Rc<dyn Fn(&Path)>,
}

impl ExplorerPanel {
    pub(crate) fn new(on_open_file: impl Fn(&Path) + 'static) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("explorer-panel");
        root.set_size_request(180, -1);
        root.set_visible(false);

        let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        top_bar.add_css_class("explorer-top-bar");

        let open_folder_button = gtk::Button::with_label("Open Folder…");
        open_folder_button.add_css_class("flat");
        open_folder_button.set_focus_on_click(false);
        open_folder_button.set_valign(gtk::Align::Center);
        open_folder_button.set_hexpand(true);
        open_folder_button.set_halign(gtk::Align::Start);
        open_folder_button.set_action_name(Some("win.open-folder"));
        top_bar.append(&open_folder_button);

        let collapse_button = gtk::Button::from_icon_name("go-previous-symbolic");
        collapse_button.add_css_class("flat");
        collapse_button.set_focus_on_click(false);
        collapse_button.set_valign(gtk::Align::Center);
        collapse_button.set_tooltip_text(Some("Hide Explorer"));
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

        let path_label = gtk::Label::new(None);
        path_label.set_xalign(0.0);
        path_label.set_hexpand(true);
        path_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        path_label.add_css_class("caption");
        status_bar.append(&path_label);

        root.append(&top_bar);
        root.append(&scroller);
        root.append(&status_bar);

        let this = Rc::new(Self {
            root,
            top_bar,
            #[cfg(test)]
            open_folder_button,
            #[cfg(test)]
            collapse_button,
            path_label,
            list_view: list_view.clone(),
            root_folder: RefCell::new(None),
            show_hidden: Cell::new(false),
            selection: RefCell::new(None),
            tree_model: RefCell::new(None),
            on_open_file: Rc::new(on_open_file),
        });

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
        if self.show_hidden.replace(show) != show {
            self.refresh();
        }
    }

    pub(crate) fn set_folder(&self, dir: &Path) -> Result<(), String> {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let listing = explorer::list_directory(&canonical, self.show_hidden.get())?;

        let home = glib::home_dir();
        let shown = display_path(&canonical, &home);
        self.path_label.set_text(&shown);
        self.path_label
            .set_tooltip_text(Some(&canonical.display().to_string()));
        *self.root_folder.borrow_mut() = Some(canonical);

        self.install_tree_model(listing.entries);
        Ok(())
    }

    pub(crate) fn refresh(&self) {
        let Some(root) = self.root_folder.borrow().clone() else {
            return;
        };
        if let Ok(listing) = explorer::list_directory(&root, self.show_hidden.get()) {
            self.install_tree_model(listing.entries);
        }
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
    pub(crate) fn displayed_path(&self) -> String {
        self.path_label.text().to_string()
    }

    #[cfg(test)]
    pub(crate) fn path_tooltip(&self) -> Option<String> {
        self.path_label.tooltip_text().map(|s| s.to_string())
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
