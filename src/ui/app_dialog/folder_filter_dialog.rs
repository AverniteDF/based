//! **Filter by Folder** dialog for the Baselines tab.
//!
//! Browses the virtual folders described by the live paths of orphaned
//! baselines (see `core::orphan_folders`); those folders usually no longer
//! exist on disk. Choosing a folder limits the orphan list to it.

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use super::cleanup_dialog::note_label;
use crate::core::orphan_folders::{FolderId, FolderTree};

/// Expand every folder when the tree is at most this large.
const AUTO_EXPAND_ALL_THRESHOLD: usize = 200;
/// Item string of the "All Folders" row.
const ALL_ITEM: &str = "all";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Item {
    All,
    Folder(FolderId),
}

fn parse_item(item: &glib::Object) -> Option<Item> {
    let text = item.downcast_ref::<gtk::StringObject>()?.string();
    if text == ALL_ITEM {
        return Some(Item::All);
    }
    text.parse::<usize>()
        .ok()
        .map(|id| Item::Folder(FolderId(id)))
}

fn store_for(items: impl IntoIterator<Item = Item>) -> gio::ListStore {
    let store = gio::ListStore::new::<gtk::StringObject>();
    for item in items {
        let text = match item {
            Item::All => ALL_ITEM.to_string(),
            Item::Folder(id) => id.0.to_string(),
        };
        store.append(&gtk::StringObject::new(&text));
    }
    store
}

pub(super) struct FolderFilterDialog {
    pub(super) dialog: adw::Dialog,
    list_view: gtk::ListView,
    scroller: gtk::ScrolledWindow,
    selection: gtk::SingleSelection,
    show_all_button: gtk::Button,
    cancel_button: gtk::Button,
    apply_button: gtk::Button,
    tree: Rc<FolderTree>,
    on_apply: Box<dyn Fn(Option<PathBuf>)>,
}

/// Present the dialog over `parent`, preselecting `current`. `on_apply`
/// receives the chosen folder, or `None` for all folders.
pub(super) fn present(
    parent: &impl IsA<gtk::Widget>,
    tree: Rc<FolderTree>,
    current: Option<PathBuf>,
    on_apply: impl Fn(Option<PathBuf>) + 'static,
) -> Rc<FolderFilterDialog> {
    let state = FolderFilterDialog::new(tree, current, Box::new(on_apply));
    state.dialog.present(Some(parent));
    state.focus_list();
    state
}

impl FolderFilterDialog {
    fn new(
        tree: Rc<FolderTree>,
        current: Option<PathBuf>,
        on_apply: Box<dyn Fn(Option<PathBuf>)>,
    ) -> Rc<Self> {
        let dialog = adw::Dialog::builder()
            .title("Filter by Folder")
            .content_width(560)
            .content_height(520)
            .build();

        let list_view =
            gtk::ListView::new(None::<gtk::SelectionModel>, None::<gtk::ListItemFactory>);
        list_view.add_css_class("explorer-tree");
        list_view.set_single_click_activate(false);

        let scroller = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&list_view)
            .build();
        scroller.add_css_class("explorer-tree-scroller");
        scroller.add_css_class("card");

        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        body.set_margin_top(12);
        body.set_margin_bottom(8);
        body.set_margin_start(12);
        body.set_margin_end(12);
        body.append(&note_label(
            "Folders of the orphaned baselines' former files. They may no longer exist on disk.",
        ));
        body.append(&scroller);

        let show_all_button = gtk::Button::with_label("Show All");
        show_all_button.set_sensitive(current.is_some());
        let cancel_button = gtk::Button::with_label("Cancel");
        let apply_button = gtk::Button::with_label("Apply");
        apply_button.add_css_class("suggested-action");

        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        footer.set_margin_top(8);
        footer.set_margin_bottom(12);
        footer.set_margin_start(12);
        footer.set_margin_end(12);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        footer.append(&show_all_button);
        footer.append(&spacer);
        footer.append(&cancel_button);
        footer.append(&apply_button);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&body);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&footer);

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&adw::HeaderBar::new());
        toolbar_view.set_content(Some(&content));
        dialog.set_child(Some(&toolbar_view));

        let children_tree = tree.clone();
        let tree_model =
            gtk::TreeListModel::new(store_for([Item::All]), false, false, move |item| {
                let children: Vec<Item> = match parse_item(item)? {
                    Item::All => children_tree
                        .roots()
                        .iter()
                        .copied()
                        .map(Item::Folder)
                        .collect(),
                    Item::Folder(id) => children_tree
                        .node(id)
                        .children
                        .iter()
                        .copied()
                        .map(Item::Folder)
                        .collect(),
                };
                (!children.is_empty()).then(|| store_for(children).upcast())
            });
        let selection = gtk::SingleSelection::new(Some(tree_model.clone()));
        selection.set_autoselect(true);
        selection.set_can_unselect(false);

        let state = Rc::new(Self {
            dialog,
            list_view,
            scroller,
            selection,
            show_all_button,
            cancel_button,
            apply_button,
            tree,
            on_apply,
        });
        state
            .list_view
            .set_factory(Some(&build_factory(state.tree.clone())));
        state.list_view.set_model(Some(&state.selection));
        state.expand_initial(&tree_model);
        state.select_current(&tree_model, current);
        state.wire_signals();
        state
    }

    fn expand_initial(&self, model: &gtk::TreeListModel) {
        let expand_all = self.tree.len() <= AUTO_EXPAND_ALL_THRESHOLD;
        let mut idx = 0;
        while idx < model.n_items() {
            if let Some(row) = model.row(idx)
                && (expand_all || row.depth() == 0)
            {
                row.set_expanded(true);
            }
            idx += 1;
        }
    }

    fn select_current(&self, model: &gtk::TreeListModel, current: Option<PathBuf>) {
        let mut position = 0;
        if let Some(folder) = current {
            let chain = self.tree.path_to(&folder);
            for (depth, id) in chain.iter().enumerate() {
                let found = (position..model.n_items()).find(|&idx| {
                    model.row(idx).is_some_and(|row| {
                        row.item().and_then(|item| parse_item(&item)) == Some(Item::Folder(*id))
                    })
                });
                let Some(found) = found else {
                    break;
                };
                position = found;
                if depth + 1 < chain.len()
                    && let Some(row) = model.row(found)
                {
                    row.set_expanded(true);
                }
            }
        }
        self.selection.set_selected(position);
    }

    fn wire_signals(self: &Rc<Self>) {
        {
            let weak = Rc::downgrade(self);
            self.show_all_button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.apply_folder(None);
                }
            });
        }
        {
            let weak = self.dialog.downgrade();
            self.cancel_button.connect_clicked(move |_| {
                if let Some(dialog) = weak.upgrade() {
                    dialog.close();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.apply_button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.apply();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.list_view.connect_activate(move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.apply();
                }
            });
        }
        // Keep the state alive until the dialog closes.
        {
            let keep_alive = std::cell::RefCell::new(Some(Rc::clone(self)));
            self.dialog.connect_closed(move |_| {
                keep_alive.borrow_mut().take();
            });
        }
        // Dialog-level keys: Ctrl+Up/Down scroll the tree; Left/Right move
        // between the footer buttons.
        {
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, mods| {
                let Some(state) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let mods = mods
                    & (gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK);
                if mods == gdk::ModifierType::CONTROL_MASK {
                    let scroll = match key {
                        gdk::Key::Up | gdk::Key::KP_Up => Some(gtk::ScrollType::StepBackward),
                        gdk::Key::Down | gdk::Key::KP_Down => Some(gtk::ScrollType::StepForward),
                        _ => None,
                    };
                    if let Some(scroll) = scroll {
                        state.scroller.emit_scroll_child(scroll, false);
                        return glib::Propagation::Stop;
                    }
                }
                if mods.is_empty()
                    && matches!(
                        key,
                        gdk::Key::Left | gdk::Key::Right | gdk::Key::KP_Left | gdk::Key::KP_Right
                    )
                {
                    let buttons: Vec<&gtk::Button> = [
                        &state.show_all_button,
                        &state.cancel_button,
                        &state.apply_button,
                    ]
                    .into_iter()
                    .filter(|b| b.is_visible() && b.is_sensitive())
                    .collect();
                    if let Some(idx) = buttons.iter().position(|b| b.has_focus())
                        && buttons.len() > 1
                    {
                        let next = if matches!(key, gdk::Key::Left | gdk::Key::KP_Left) {
                            (idx + buttons.len() - 1) % buttons.len()
                        } else {
                            (idx + 1) % buttons.len()
                        };
                        state.focus(buttons[next]);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            self.dialog.add_controller(keys);
        }
        // Tree keys: Right expands, Left collapses or moves to the parent.
        {
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, mods| {
                if mods.intersects(
                    gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK,
                ) {
                    return glib::Propagation::Proceed;
                }
                let Some(state) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let Some(row) = state.selected_row() else {
                    return glib::Propagation::Proceed;
                };
                match key {
                    gdk::Key::Right | gdk::Key::KP_Right => {
                        if row.is_expandable() && !row.is_expanded() {
                            row.set_expanded(true);
                        }
                        state.set_focus_visible();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Left | gdk::Key::KP_Left => {
                        if row.is_expandable() && row.is_expanded() {
                            row.set_expanded(false);
                        } else if let Some(parent) = row.parent() {
                            let pos = parent.position();
                            state.selection.set_selected(pos);
                            state
                                .list_view
                                .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
                        }
                        state.set_focus_visible();
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
            self.list_view.add_controller(keys);
        }
    }

    fn selected_row(&self) -> Option<gtk::TreeListRow> {
        self.selection
            .selected_item()?
            .downcast::<gtk::TreeListRow>()
            .ok()
    }

    /// The folder the selected row stands for; `None` for all folders.
    fn selected_folder(&self) -> Option<PathBuf> {
        match self
            .selected_row()?
            .item()
            .and_then(|item| parse_item(&item))?
        {
            Item::All => None,
            Item::Folder(id) => Some(self.tree.node(id).path.clone()),
        }
    }

    fn apply(&self) {
        self.apply_folder(self.selected_folder());
    }

    fn apply_folder(&self, folder: Option<PathBuf>) {
        self.dialog.close();
        (self.on_apply)(folder);
    }

    fn focus_list(&self) {
        let pos = self.selection.selected();
        if pos != gtk::INVALID_LIST_POSITION {
            self.list_view
                .scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
        }
        self.list_view.grab_focus();
        self.set_focus_visible();
    }

    fn focus(&self, widget: &impl IsA<gtk::Widget>) {
        widget.grab_focus();
        self.set_focus_visible();
    }

    fn set_focus_visible(&self) {
        if let Some(window) = self
            .dialog
            .root()
            .and_then(|root| root.downcast::<gtk::Window>().ok())
        {
            window.set_focus_visible(true);
        }
    }

    /// Labels of the rows currently shown, indented two spaces per level.
    #[cfg(test)]
    pub(super) fn outline_for_test(&self) -> Vec<String> {
        (0..self.selection.n_items())
            .filter_map(|idx| {
                let row = self
                    .selection
                    .item(idx)?
                    .downcast::<gtk::TreeListRow>()
                    .ok()?;
                let (label, count) = row_text(&self.tree, parse_item(&row.item()?)?);
                Some(format!(
                    "{}{label} ({count})",
                    "  ".repeat(row.depth() as usize)
                ))
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn selected_folder_for_test(&self) -> Option<PathBuf> {
        self.selected_folder()
    }

    #[cfg(test)]
    pub(super) fn select_for_test(&self, position: u32) {
        self.selection.set_selected(position);
    }

    #[cfg(test)]
    pub(super) fn apply_for_test(&self) {
        self.apply_button.emit_clicked();
    }
}

fn row_text(tree: &FolderTree, item: Item) -> (String, usize) {
    match item {
        Item::All => ("All Folders".to_string(), tree.total()),
        Item::Folder(id) => {
            let node = tree.node(id);
            (node.label.clone(), node.count)
        }
    }
}

fn build_factory(tree: Rc<FolderTree>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let expander = gtk::TreeExpander::new();
        expander.set_indent_for_icon(true);
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let icon = gtk::Image::from_icon_name("folder-symbolic");
        icon.set_valign(gtk::Align::Center);
        let name = gtk::Label::new(None);
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let count = gtk::Label::new(None);
        count.add_css_class("dim-label");
        count.add_css_class("numeric");
        count.set_margin_end(6);
        row_box.append(&icon);
        row_box.append(&name);
        row_box.append(&count);
        expander.set_child(Some(&row_box));
        list_item.set_child(Some(&expander));
    });
    factory.connect_bind(move |_, list_item| {
        let Some(list_item) = list_item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(row) = list_item
            .item()
            .and_then(|object| object.downcast::<gtk::TreeListRow>().ok())
        else {
            return;
        };
        let Some(expander) = list_item
            .child()
            .and_then(|widget| widget.downcast::<gtk::TreeExpander>().ok())
        else {
            return;
        };
        expander.set_list_row(Some(&row));
        let Some(item) = row.item().and_then(|item| parse_item(&item)) else {
            return;
        };
        let Some(row_box) = expander.child() else {
            return;
        };
        let icon = row_box.first_child();
        let name = icon.as_ref().and_then(|w| w.next_sibling());
        let count = name.as_ref().and_then(|w| w.next_sibling());
        let (Some(name), Some(count)) = (
            name.and_then(|w| w.downcast::<gtk::Label>().ok()),
            count.and_then(|w| w.downcast::<gtk::Label>().ok()),
        ) else {
            return;
        };
        let (label, total) = row_text(&tree, item);
        name.set_text(&label);
        count.set_text(&total.to_string());
    });
    factory.connect_unbind(|_, list_item| {
        if let Some(expander) = list_item
            .downcast_ref::<gtk::ListItem>()
            .and_then(gtk::ListItem::child)
            .and_then(|widget| widget.downcast::<gtk::TreeExpander>().ok())
        {
            expander.set_list_row(None);
        }
    });
    factory
}
