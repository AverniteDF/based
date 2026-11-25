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

pub(crate) struct ExplorerPanel {
    pub(crate) root: gtk::Box,
    folder_label: gtk::Label,
    #[cfg(test)]
    hidden_toggle: gtk::ToggleButton,
    content_stack: gtk::Stack,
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

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        header.add_css_class("explorer-header");
        header.set_margin_start(8);
        header.set_margin_end(4);
        header.set_margin_top(4);
        header.set_margin_bottom(4);

        let folder_label = gtk::Label::new(Some("Explorer"));
        folder_label.set_xalign(0.0);
        folder_label.set_hexpand(true);
        folder_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        folder_label.add_css_class("heading");

        let open_btn = gtk::Button::from_icon_name("folder-open-symbolic");
        open_btn.add_css_class("flat");
        open_btn.set_tooltip_text(Some("Open Folder… (Ctrl+Shift+O)"));
        open_btn.set_action_name(Some("win.open-folder"));

        let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh_btn.add_css_class("flat");
        refresh_btn.set_tooltip_text(Some("Refresh"));
        refresh_btn.set_action_name(Some("win.refresh-explorer"));

        let hidden_toggle = gtk::ToggleButton::new();
        hidden_toggle.set_icon_name("view-reveal-symbolic");
        hidden_toggle.add_css_class("flat");
        hidden_toggle.set_tooltip_text(Some("Show Hidden Files"));

        let close_btn = gtk::Button::from_icon_name("window-close-symbolic");
        close_btn.add_css_class("flat");
        close_btn.set_tooltip_text(Some("Hide Explorer (Ctrl+B)"));
        close_btn.set_action_name(Some("win.toggle-explorer"));

        header.append(&folder_label);
        header.append(&open_btn);
        header.append(&refresh_btn);
        header.append(&hidden_toggle);
        header.append(&close_btn);

        let empty_btn = gtk::Button::with_label("Open Folder…");
        empty_btn.add_css_class("pill");
        empty_btn.add_css_class("suggested-action");
        empty_btn.set_halign(gtk::Align::Center);
        empty_btn.set_action_name(Some("win.open-folder"));

        let empty_page = adw::StatusPage::builder()
            .icon_name("folder-symbolic")
            .title("No Folder Open")
            .description("Open a folder to browse files.")
            .child(&empty_btn)
            .build();
        empty_page.add_css_class("compact");

        let factory = build_row_factory();
        let list_view = gtk::ListView::new(None::<gtk::SelectionModel>, Some(factory));
        list_view.set_single_click_activate(true);
        list_view.add_css_class("navigation-sidebar");

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_child(Some(&list_view));
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let content_stack = gtk::Stack::new();
        content_stack.add_named(&empty_page, Some("empty"));
        content_stack.add_named(&scroller, Some("tree"));
        content_stack.set_visible_child_name("empty");
        content_stack.set_vexpand(true);
        content_stack.set_hexpand(true);

        root.append(&header);
        root.append(&content_stack);

        let this = Rc::new(Self {
            root,
            folder_label,
            #[cfg(test)]
            hidden_toggle: hidden_toggle.clone(),
            content_stack,
            list_view: list_view.clone(),
            root_folder: RefCell::new(None),
            show_hidden: Cell::new(false),
            selection: RefCell::new(None),
            tree_model: RefCell::new(None),
            on_open_file: Rc::new(on_open_file),
        });

        {
            let weak = Rc::downgrade(&this);
            hidden_toggle.connect_toggled(move |toggle| {
                if let Some(this) = weak.upgrade() {
                    this.show_hidden.set(toggle.is_active());
                    this.refresh();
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

    pub(crate) fn contains_path(&self, path: &Path) -> bool {
        self.root_folder
            .borrow()
            .as_deref()
            .is_some_and(|root| path.starts_with(root))
    }

    pub(crate) fn set_folder(&self, dir: &Path) -> Result<(), String> {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let listing = explorer::list_directory(&canonical, self.show_hidden.get())?;

        let name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| canonical.display().to_string());
        self.folder_label.set_text(&name);
        self.folder_label
            .set_tooltip_text(Some(&canonical.display().to_string()));
        *self.root_folder.borrow_mut() = Some(canonical);

        self.install_tree_model(listing.entries);
        self.content_stack.set_visible_child_name("tree");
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
    pub(crate) fn set_show_hidden_for_test(&self, show: bool) {
        self.hidden_toggle.set_active(show);
    }

    #[cfg(test)]
    pub(crate) fn visible_page_name(&self) -> Option<String> {
        self.content_stack
            .visible_child_name()
            .map(|s| s.to_string())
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
