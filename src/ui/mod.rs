pub mod about_dialog;
pub mod app_dialog;
pub mod compare_dialog;
pub mod create_baselines_dialog;
pub mod dialogs;
pub mod diff_page;
mod diff_toolbar;
pub mod explorer;
pub mod file_chooser_dialog;
pub mod find_in_files_dialog;
pub mod folder_compare_page;
pub(crate) mod folder_compare_summary;
pub(crate) mod gutter_selection;
mod insert_symbol_dialog;
pub(crate) mod line_numbers;
pub mod markdown_page;
pub mod run_script_dialog;
pub(crate) mod spelling;
pub mod status_bar;
pub mod theme;
mod theme_catalog;
mod theme_palette;
pub mod toast;
pub mod window;

/// Install an embedded symbolic SVG icon under `$XDG_DATA_HOME/based/icons`
/// (only rewriting when content changes) and register that directory with the
/// default display's `gtk::IconTheme`.
pub(crate) fn ensure_symbolic_icon(name: &str, svg: &str) {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::path::PathBuf;

    thread_local! {
        static INSTALLED_ICONS: RefCell<HashSet<(PathBuf, String)>> =
            RefCell::new(HashSet::new());
    }

    let icons_dir = crate::core::fsutil::data_home().join("based").join("icons");
    let key = (icons_dir.clone(), name.to_string());
    let already_installed = INSTALLED_ICONS.with_borrow(|set| set.contains(&key));
    if already_installed {
        return;
    }

    let svg_path = icons_dir
        .join("hicolor")
        .join("scalable")
        .join("actions")
        .join(format!("{name}.svg"));
    if std::fs::read_to_string(&svg_path).ok().as_deref() != Some(svg)
        && let Some(parent) = svg_path.parent()
        && std::fs::create_dir_all(parent).is_ok()
    {
        let _ = std::fs::write(&svg_path, svg);
    }
    if let Some(display) = gtk::gdk::Display::default() {
        let theme = gtk::IconTheme::for_display(&display);
        if !theme.search_path().contains(&icons_dir) {
            theme.add_search_path(&icons_dir);
        }
        INSTALLED_ICONS.with_borrow_mut(|set| {
            set.insert(key);
        });
    }
}

/// Shorten paths under home for display without changing their identity.
fn display_path(path: &std::path::Path, home: &std::path::Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.to_string_lossy()),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

/// Format a local timestamp as `YYYY-MM-DD HH:MM`, returning `None` for
/// pre-epoch or unrepresentable times.
pub(crate) fn format_local_time(at: std::time::SystemTime) -> Option<String> {
    let secs = at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let secs = i64::try_from(secs).ok()?;
    let date = gtk::glib::DateTime::from_unix_local(secs).ok()?;
    date.format("%Y-%m-%d %H:%M")
        .ok()
        .map(|text| text.to_string())
}

/// Remove any scroll-wheel controllers attached to `widget` (such as the
/// built-in ones on `gtk::SpinButton` and `gtk::Scale`) so mouse-wheel events
/// bubble up to an enclosing `gtk::ScrolledWindow` instead of accidentally
/// changing the control's value.
pub(crate) fn disable_scroll_wheel(widget: &impl gtk::prelude::IsA<gtk::Widget>) {
    use gtk::prelude::{Cast, ListModelExt, WidgetExt};

    let controllers = widget.observe_controllers();
    let to_remove: Vec<gtk::EventController> = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i))
        .filter_map(|obj| obj.downcast::<gtk::EventControllerScroll>().ok())
        .map(Cast::upcast)
        .collect();
    for controller in to_remove {
        widget.remove_controller(&controller);
    }
}

/// Which path representation was chosen in a right-click copy-path menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyPathKind {
    FileName,
    FolderName,
    FullPath,
}

impl CopyPathKind {
    pub(crate) fn toast_message(self) -> &'static str {
        match self {
            Self::FileName => "Copied file name",
            Self::FolderName => "Copied folder name",
            Self::FullPath => "Copied full path",
        }
    }
}

/// Collect every widget in `root`'s subtree that currently has a tooltip
/// enabled (`tooltip_text` or `query-tooltip`), disable them so a context
/// popover is never occluded, and return the saved state for restoration.
fn suppress_subtree_tooltips(
    root: &gtk::Widget,
) -> Vec<(gtk::glib::WeakRef<gtk::Widget>, Option<gtk::glib::GString>)> {
    use gtk::prelude::*;

    let mut saved = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if widget.is::<gtk::Popover>() {
            continue;
        }
        if widget.has_tooltip() {
            let text = widget.tooltip_text();
            widget.set_has_tooltip(false);
            saved.push((widget.downgrade(), text));
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            stack.push(c);
        }
    }
    saved
}

fn popover_layout_parent(widget: &gtk::Widget) -> gtk::Widget {
    use gtk::prelude::*;

    let mut current = Some(widget.clone());
    loop {
        match current {
            Some(candidate) if candidate.layout_manager().is_some() => break candidate,
            Some(candidate) => current = candidate.parent(),
            None => break widget.clone(),
        }
    }
}

/// Return a layout-manager-backed parent for a popover anchored to `widget`
/// and translate `(x, y)` from `widget` coordinates into that parent's space.
pub(crate) fn popover_parent_and_point(
    widget: &gtk::Widget,
    x: f64,
    y: f64,
) -> (gtk::Widget, i32, i32) {
    use gtk::prelude::*;

    let parent = popover_layout_parent(widget);
    if parent == *widget {
        return (parent, x as i32, y as i32);
    }
    let (px, py) = widget
        .compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32))
        .map(|p| (p.x().round() as i32, p.y().round() as i32))
        .unwrap_or((x as i32, y as i32));
    (parent, px, py)
}

/// Return a layout-manager-backed parent for a popover anchored to `widget`
/// and translate `rect` from `widget` coordinates into that parent's space.
pub(crate) fn popover_parent_and_rect(
    widget: &gtk::Widget,
    rect: gtk::gdk::Rectangle,
) -> (gtk::Widget, gtk::gdk::Rectangle) {
    use gtk::prelude::*;

    let parent = popover_layout_parent(widget);
    if parent == *widget {
        return (parent, rect);
    }
    let translated = widget
        .compute_point(
            &parent,
            &gtk::graphene::Point::new(rect.x() as f32, rect.y() as f32),
        )
        .and_then(|top_left| {
            widget
                .compute_point(
                    &parent,
                    &gtk::graphene::Point::new(
                        (rect.x() + rect.width()) as f32,
                        (rect.y() + rect.height()) as f32,
                    ),
                )
                .map(|bottom_right| {
                    let x = top_left.x().round() as i32;
                    let y = top_left.y().round() as i32;
                    let width = (bottom_right.x() - top_left.x()).round().max(1.0) as i32;
                    let height = (bottom_right.y() - top_left.y()).round().max(1.0) as i32;
                    gtk::gdk::Rectangle::new(x, y, width, height)
                })
        })
        .unwrap_or(rect);
    (parent, translated)
}

fn anchor_bounds_in_parent(anchor: &gtk::Widget, parent: &gtk::Widget) -> gtk::gdk::Rectangle {
    use gtk::prelude::*;

    anchor
        .compute_bounds(parent)
        .map(|bounds| {
            gtk::gdk::Rectangle::new(
                bounds.x().round() as i32,
                bounds.y().round() as i32,
                bounds.width().round().max(1.0) as i32,
                bounds.height().round().max(1.0) as i32,
            )
        })
        .unwrap_or_else(|| {
            gtk::gdk::Rectangle::new(0, 0, anchor.width().max(1), anchor.height().max(1))
        })
}

/// Refresh `popover`'s `pointing_to` rectangle to match `anchor`'s current
/// allocation when `popover` is parented to a layout-manager ancestor of
/// `anchor` rather than `anchor` itself.
pub(crate) fn sync_popover_pointing_to_anchor(
    anchor: &impl gtk::prelude::IsA<gtk::Widget>,
    popover: &impl gtk::prelude::IsA<gtk::Popover>,
) {
    use gtk::prelude::*;

    let anchor = anchor.as_ref();
    let popover = popover.as_ref();
    let Some(parent) = popover.parent() else {
        return;
    };
    if parent == *anchor {
        return;
    }
    let rect = anchor_bounds_in_parent(anchor, &parent);
    popover.set_pointing_to(Some(&rect));
}

/// Parent `popover` to a layout-manager-backed ancestor of `anchor` (or
/// `anchor` itself if it already has a `GtkLayoutManager`), unparenting it on
/// that parent's destroy signal. When an ancestor is chosen, `pointing_to` is
/// anchored to `anchor`'s bounds initially and refreshed on every `show` so
/// window resizes, sibling layout changes, or eager pre-layout construction
/// never leave the popover pointing at stale coordinates.
pub(crate) fn parent_popover_to_anchor(
    popover: &impl gtk::prelude::IsA<gtk::Popover>,
    anchor: &impl gtk::prelude::IsA<gtk::Widget>,
) -> gtk::Widget {
    use gtk::prelude::*;

    let popover = popover.as_ref();
    let anchor = anchor.as_ref();
    // Stop child `hexpand`/`vexpand` inside the popover from propagating up to
    // a `GtkBox` parent and expanding the anchor's container while open.
    popover.set_hexpand(false);
    popover.set_vexpand(false);
    let local = gtk::gdk::Rectangle::new(0, 0, anchor.width().max(1), anchor.height().max(1));
    let (parent, rect) = popover_parent_and_rect(anchor, local);
    popover.set_parent(&parent);
    if parent != *anchor {
        popover.set_pointing_to(Some(&rect));
        let anchor_weak = anchor.downgrade();
        popover.connect_show(move |pop| {
            if let Some(anchor) = anchor_weak.upgrade() {
                sync_popover_pointing_to_anchor(&anchor, pop);
            }
        });
    }
    let pop_weak = popover.downgrade();
    parent.connect_destroy(move |_| {
        if let Some(pop) = pop_weak.upgrade()
            && pop.parent().is_some()
        {
            pop.unparent();
        }
    });
    parent
}

/// Build a native right-click context menu (`Copy file name` / `Copy folder name`
/// and `Copy full path`) anchored at `(x, y)` inside `parent`. Copies the chosen
/// text to the display clipboard and calls `on_copied`. An optional action
/// appears in a separate section below the copy actions. Tooltips inside
/// `parent` are suppressed while the menu is open and restored when it closes.
pub(crate) fn build_copy_path_popover(
    parent: &impl gtk::prelude::IsA<gtk::Widget>,
    x: f64,
    y: f64,
    path: &std::path::Path,
    is_dir: bool,
    on_copied: impl Fn(CopyPathKind) + 'static,
    trailing_actions: Vec<(&str, gtk::gio::SimpleAction)>,
) -> gtk::PopoverMenu {
    use gtk::prelude::*;
    use gtk::{gio, glib};
    use std::rc::Rc;

    let name_kind = if is_dir {
        CopyPathKind::FolderName
    } else {
        CopyPathKind::FileName
    };
    let name_label = if is_dir {
        "Copy folder name"
    } else {
        "Copy file name"
    };
    let name_text = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let full_text = path.display().to_string();

    let parent_widget = parent.as_ref();
    let saved_tooltips = suppress_subtree_tooltips(parent_widget);
    let (popover_parent, px, py) = popover_parent_and_point(parent_widget, x, y);

    let menu = gio::Menu::new();
    let copy = gio::Menu::new();
    copy.append(Some(name_label), Some("path.copy-name"));
    copy.append(Some("Copy full path"), Some("path.copy-full-path"));
    menu.append_section(None, &copy);

    let actions = gio::SimpleActionGroup::new();
    let on_copied = Rc::new(on_copied);
    let display = parent_widget.display();

    {
        let copy_name = gio::SimpleAction::new("copy-name", None);
        let display = display.clone();
        let on_copied = on_copied.clone();
        copy_name.connect_activate(move |_, _| {
            display.clipboard().set_text(&name_text);
            on_copied(name_kind);
        });
        actions.add_action(&copy_name);
    }
    {
        let copy_full = gio::SimpleAction::new("copy-full-path", None);
        copy_full.connect_activate(move |_, _| {
            display.clipboard().set_text(&full_text);
            on_copied(CopyPathKind::FullPath);
        });
        actions.add_action(&copy_full);
    }
    if !trailing_actions.is_empty() {
        let section = gio::Menu::new();
        for (label, action) in trailing_actions {
            section.append(Some(label), Some(&format!("path.{}", action.name())));
            actions.add_action(&action);
        }
        menu.append_section(None, &section);
    }

    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.insert_action_group("path", Some(&actions));
    popover.set_parent(&popover_parent);
    popover.set_has_arrow(false);
    popover.set_autohide(true);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(px, py, 1, 1)));
    install_popover_menu_navigation(&popover, Some("based-copy-path-menu-keys"));

    popover.connect_closed(move |pop| {
        for (w_weak, prev_text) in &saved_tooltips {
            if let Some(w) = w_weak.upgrade() {
                if let Some(prev) = prev_text {
                    w.set_tooltip_text(Some(prev.as_str()));
                } else {
                    w.set_has_tooltip(true);
                }
            }
        }
        let pop_weak = pop.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(pop) = pop_weak.upgrade() {
                pop.unparent();
            }
        });
    });

    popover
}

/// Attach a right-click and keyboard (`Menu` / `Shift+F10`) `Copy file/folder name` + `Copy full path` menu to `widget`.
pub(crate) fn attach_copy_path_menu(
    widget: &impl gtk::prelude::IsA<gtk::Widget>,
    path: std::path::PathBuf,
    is_dir: bool,
    on_copied: impl Fn(CopyPathKind) + 'static,
) {
    use gtk::gdk;
    use gtk::glib;
    use gtk::prelude::*;
    use std::rc::Rc;

    let open_at = {
        let on_copied = Rc::new(on_copied);
        Rc::new(move |target: &gtk::Widget, x: f64, y: f64| {
            let cb = on_copied.clone();
            let popover = build_copy_path_popover(
                target,
                x,
                y,
                &path,
                is_dir,
                move |kind| cb(kind),
                Vec::new(),
            );
            popup_menu_popover(&popover, None);
        })
    };

    let right_click = gtk::GestureClick::new();
    right_click.set_button(gdk::BUTTON_SECONDARY);
    let widget_weak = widget.as_ref().downgrade();
    let open_click = open_at.clone();
    right_click.connect_pressed(move |gesture, _, x, y| {
        let Some(target) = widget_weak.upgrade() else {
            return;
        };
        gesture.set_state(gtk::EventSequenceState::Claimed);
        open_click(&target, x, y);
    });
    widget.add_controller(right_click);

    let keys = gtk::EventControllerKey::new();
    let widget_weak = widget.as_ref().downgrade();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if !is_context_menu_key(key, modifiers) {
            return glib::Propagation::Proceed;
        }
        let Some(target) = widget_weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        open_at(
            &target,
            f64::from(target.width().max(16) / 2),
            f64::from(target.height().max(16) / 2),
        );
        glib::Propagation::Stop
    });
    widget.add_controller(keys);
}

/// Attach a right-click and keyboard (`Menu` / `Shift+F10`) `Edit` + `Copy file/folder name` + `Copy full path` menu to `widget`.
pub(crate) fn attach_editable_copy_path_menu(
    widget: &impl gtk::prelude::IsA<gtk::Widget>,
    path: std::path::PathBuf,
    is_dir: bool,
    on_edit: impl Fn() + 'static,
    on_copied: impl Fn(CopyPathKind) + 'static,
) {
    use gtk::gdk;
    use gtk::prelude::*;
    use gtk::{gio, glib};
    use std::rc::Rc;

    let on_edit = Rc::new(on_edit);
    let on_copied = Rc::new(on_copied);
    let open_at = Rc::new(move |target: &gtk::Widget, x: f64, y: f64| {
        let name_kind = if is_dir {
            CopyPathKind::FolderName
        } else {
            CopyPathKind::FileName
        };
        let name_label = if is_dir {
            "Copy folder name"
        } else {
            "Copy file name"
        };
        let name_text = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let full_text = path.display().to_string();

        let saved_tooltips = suppress_subtree_tooltips(target);
        let (popover_parent, px, py) = popover_parent_and_point(target, x, y);

        let menu = gio::Menu::new();
        let edit_section = gio::Menu::new();
        edit_section.append(Some("Edit"), Some("path.edit"));
        menu.append_section(None, &edit_section);

        let copy = gio::Menu::new();
        copy.append(Some(name_label), Some("path.copy-name"));
        copy.append(Some("Copy full path"), Some("path.copy-full-path"));
        menu.append_section(None, &copy);

        let actions = gio::SimpleActionGroup::new();
        let display = target.display();
        {
            let edit_action = gio::SimpleAction::new("edit", None);
            let on_edit = on_edit.clone();
            edit_action.connect_activate(move |_, _| {
                let on_edit = on_edit.clone();
                glib::idle_add_local_once(move || {
                    on_edit();
                });
            });
            actions.add_action(&edit_action);
        }
        {
            let copy_name = gio::SimpleAction::new("copy-name", None);
            let display = display.clone();
            let on_copied = on_copied.clone();
            copy_name.connect_activate(move |_, _| {
                display.clipboard().set_text(&name_text);
                on_copied(name_kind);
            });
            actions.add_action(&copy_name);
        }
        {
            let copy_full = gio::SimpleAction::new("copy-full-path", None);
            let on_copied = on_copied.clone();
            copy_full.connect_activate(move |_, _| {
                display.clipboard().set_text(&full_text);
                on_copied(CopyPathKind::FullPath);
            });
            actions.add_action(&copy_full);
        }

        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.insert_action_group("path", Some(&actions));
        popover.set_parent(&popover_parent);
        popover.set_has_arrow(false);
        popover.set_autohide(true);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(px, py, 1, 1)));
        install_popover_menu_navigation(&popover, Some("based-copy-path-menu-keys"));
        popover.connect_closed(move |pop| {
            for (w_weak, prev_text) in &saved_tooltips {
                if let Some(w) = w_weak.upgrade() {
                    if let Some(prev) = prev_text {
                        w.set_tooltip_text(Some(prev.as_str()));
                    } else {
                        w.set_has_tooltip(true);
                    }
                }
            }
            let pop_weak = pop.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(pop) = pop_weak.upgrade() {
                    pop.unparent();
                }
            });
        });
        popup_menu_popover(&popover, None);
    });

    let right_click = gtk::GestureClick::new();
    right_click.set_button(gdk::BUTTON_SECONDARY);
    let widget_weak = widget.as_ref().downgrade();
    let open_click = open_at.clone();
    right_click.connect_pressed(move |gesture, _, x, y| {
        let Some(target) = widget_weak.upgrade() else {
            return;
        };
        gesture.set_state(gtk::EventSequenceState::Claimed);
        open_click(&target, x, y);
    });
    widget.add_controller(right_click);

    let keys = gtk::EventControllerKey::new();
    let widget_weak = widget.as_ref().downgrade();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if !is_context_menu_key(key, modifiers) {
            return glib::Propagation::Proceed;
        }
        let Some(target) = widget_weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        open_at(
            &target,
            f64::from(target.width().max(16) / 2),
            f64::from(target.height().max(16) / 2),
        );
        glib::Propagation::Stop
    });
    widget.add_controller(keys);
}

/// Attach a right-click and keyboard (`Menu` / `Shift+F10`) `Edit` + single-item copy menu (e.g. `Copy pattern`) to `widget`.
pub(crate) fn attach_copy_text_menu(
    widget: &impl gtk::prelude::IsA<gtk::Widget>,
    label: &'static str,
    text: String,
    on_edit: impl Fn() + 'static,
    on_copied: impl Fn() + 'static,
) {
    use gtk::gdk;
    use gtk::prelude::*;
    use gtk::{gio, glib};
    use std::rc::Rc;

    let on_edit = Rc::new(on_edit);
    let on_copied = Rc::new(on_copied);
    let open_at = Rc::new(move |target: &gtk::Widget, x: f64, y: f64| {
        let menu = gio::Menu::new();
        let edit_section = gio::Menu::new();
        edit_section.append(Some("Edit"), Some("item.edit"));
        menu.append_section(None, &edit_section);

        let copy_section = gio::Menu::new();
        copy_section.append(Some(label), Some("item.copy"));
        menu.append_section(None, &copy_section);

        let actions = gio::SimpleActionGroup::new();
        let display = target.display();
        {
            let edit_action = gio::SimpleAction::new("edit", None);
            let on_edit = on_edit.clone();
            edit_action.connect_activate(move |_, _| {
                let on_edit = on_edit.clone();
                glib::idle_add_local_once(move || {
                    on_edit();
                });
            });
            actions.add_action(&edit_action);
        }
        {
            let copy_action = gio::SimpleAction::new("copy", None);
            let text = text.clone();
            let on_copied = on_copied.clone();
            copy_action.connect_activate(move |_, _| {
                display.clipboard().set_text(&text);
                on_copied();
            });
            actions.add_action(&copy_action);
        }

        let (popover_parent, px, py) = popover_parent_and_point(target, x, y);
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.insert_action_group("item", Some(&actions));
        popover.set_parent(&popover_parent);
        popover.set_has_arrow(false);
        popover.set_autohide(true);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(px, py, 1, 1)));
        install_popover_menu_navigation(&popover, Some("based-copy-text-menu-keys"));
        popover.connect_closed(|pop| {
            let pop_weak = pop.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(pop) = pop_weak.upgrade() {
                    pop.unparent();
                }
            });
        });
        popup_menu_popover(&popover, None);
    });

    let right_click = gtk::GestureClick::new();
    right_click.set_button(gdk::BUTTON_SECONDARY);
    let widget_weak = widget.as_ref().downgrade();
    let open_click = open_at.clone();
    right_click.connect_pressed(move |gesture, _, x, y| {
        let Some(target) = widget_weak.upgrade() else {
            return;
        };
        gesture.set_state(gtk::EventSequenceState::Claimed);
        open_click(&target, x, y);
    });
    widget.add_controller(right_click);

    let keys = gtk::EventControllerKey::new();
    let widget_weak = widget.as_ref().downgrade();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if !is_context_menu_key(key, modifiers) {
            return glib::Propagation::Proceed;
        }
        let Some(target) = widget_weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        open_at(
            &target,
            f64::from(target.width().max(16) / 2),
            f64::from(target.height().max(16) / 2),
        );
        glib::Propagation::Stop
    });
    widget.add_controller(keys);
}

/// Attach a secondary-click gesture that immediately copies `path`'s full path
/// to the clipboard and invokes `on_copied`, without opening a nested popover.
pub(crate) fn attach_right_click_copy_full_path(
    widget: &impl gtk::prelude::IsA<gtk::Widget>,
    path: std::path::PathBuf,
    on_copied: impl Fn() + 'static,
) {
    use gtk::prelude::*;

    let right_click = gtk::GestureClick::new();
    right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
    let widget_weak = widget.as_ref().downgrade();
    let full_text = path.display().to_string();
    right_click.connect_pressed(move |gesture, _, _, _| {
        let Some(target) = widget_weak.upgrade() else {
            return;
        };
        gesture.set_state(gtk::EventSequenceState::Claimed);
        target.display().clipboard().set_text(&full_text);
        on_copied();
    });
    widget.add_controller(right_click);
}

/// Recursively clear `PRELIGHT` (`:hover`) on `root` and all descendants.
fn unset_subtree_prelight(root: &gtk::Widget) {
    use gtk::prelude::*;

    root.unset_state_flags(gtk::StateFlags::PRELIGHT);
    let mut child = root.first_child();
    while let Some(w) = child {
        unset_subtree_prelight(&w);
        child = w.next_sibling();
    }
}

fn guard_buttons_against_initial_prelight(
    widget: &gtk::Widget,
    moved: &std::rc::Rc<std::cell::Cell<bool>>,
) {
    use gtk::prelude::*;

    if widget.is::<gtk::Button>() {
        let moved = moved.clone();
        widget.connect_state_flags_changed(move |btn, _| {
            if !moved.get() && btn.state_flags().contains(gtk::StateFlags::PRELIGHT) {
                btn.unset_state_flags(gtk::StateFlags::PRELIGHT);
            }
        });
    }
    let mut child = widget.first_child();
    while let Some(w) = child {
        guard_buttons_against_initial_prelight(&w, moved);
        child = w.next_sibling();
    }
}

/// Build a left-aligned, non-interactive all-caps caption header label for a
/// list popover whose anchor does not name its contents while it is open
/// (for example an icon-only button whose tooltip is suppressed), matching
/// the standalone shortcut menus' headers. Callers append a separator below
/// it. The label is not focusable and is skipped by popover keyboard
/// navigation, which only collects buttons and model buttons. The label is
/// never ellipsized, so its minimum width is its full text width and the
/// popover always sizes wide enough to show the header in full, however
/// short the rows below it are.
pub(crate) fn popover_header_label(title: &str) -> gtk::Label {
    use gtk::prelude::*;
    let label = gtk::Label::new(Some(&title.to_uppercase()));
    label.set_xalign(0.0);
    label.set_justify(gtk::Justification::Left);
    label.set_halign(gtk::Align::Start);
    label.set_focusable(false);
    label.add_css_class("based-popover-header");
    label
}

/// The custom-child id for a headed `GtkPopoverMenu`'s header label. The
/// wrapped menu model (`wrap_menu_with_header`) and the popover's
/// `add_child` call must use the same id.
pub(crate) const POPOVER_MENU_HEADER_ID: &str = "popover-menu-header";

/// Wrap a menu's items in a second section below a custom caption header
/// section so `GtkPopoverMenu` renders a native full-width menu separator
/// between the header and the items.
pub(crate) fn wrap_menu_with_header(items: &gtk::gio::Menu) -> gtk::gio::Menu {
    use gtk::glib::variant::ToVariant;
    use gtk::prelude::MenuModelExt;

    let menu = gtk::gio::Menu::new();
    let header = gtk::gio::Menu::new();
    let item = gtk::gio::MenuItem::new(None, None);
    item.set_attribute_value("custom", Some(&POPOVER_MENU_HEADER_ID.to_variant()));
    header.append_item(&item);
    menu.append_section(None, &header);

    // If `items` already contains sections, append them at top level so GTK
    // renders separators between them (nested sections are flattened).
    let has_sections =
        (0..items.n_items()).any(|i| items.item_link(i, gtk::gio::MENU_LINK_SECTION).is_some());
    if has_sections {
        for i in 0..items.n_items() {
            if let Some(section) = items.item_link(i, gtk::gio::MENU_LINK_SECTION) {
                let label = items.item_attribute_value(i, gtk::gio::MENU_ATTRIBUTE_LABEL, None);
                menu.append_section(label.as_ref().and_then(|v| v.str()), &section);
            } else {
                menu.append_item(&gtk::gio::MenuItem::from_model(items, i));
            }
        }
    } else {
        menu.append_section(None, items);
    }
    menu
}

/// Build a `GtkPopoverMenu` for `items` with a non-focusable all-caps
/// caption header (`popover_header_label`) above a native separator,
/// matching headed list popovers such as the standalone shortcut menus and
/// the status-bar **EOL Conversion** menu. The header is
/// skipped by popover keyboard navigation, which only collects buttons and
/// model buttons.
pub(crate) fn headed_popover_menu(items: &gtk::gio::Menu, header_title: &str) -> gtk::PopoverMenu {
    use gtk::prelude::*;
    let popover = gtk::PopoverMenu::from_model(Some(&wrap_menu_with_header(items)));
    let header = popover_header_label(header_title);
    // Pin this popover's separator to the standard 6px menu margins in
    // based.css: anchored in the status bar, it would otherwise inherit
    // the status bar's own 2px separator margins.
    popover.add_css_class("based-status-headed-popover");
    popover.add_child(&header, POPOVER_MENU_HEADER_ID);
    popover
}

/// The custom-child id for the status-bar mode popover's **Read Only**
/// toggle row. The mode menu model (`build_mode_menu`) and the popover's
/// `add_child` call in the status bar must use the same id.
pub(crate) const MODE_READ_ONLY_ID: &str = "mode-read-only";

/// The custom-child id for the status-bar mode popover's **Markdown
/// Preview** toggle row. The mode menu model (`build_mode_menu`) and the
/// popover's `add_child` call in the status bar must use the same id.
pub(crate) const MODE_MARKDOWN_ID: &str = "mode-markdown-preview";

/// Build a flat menu toggle row: the label, a checkmark after it (shown by
/// opacity while `active`), and a dim accelerator hint right-aligned after
/// the checkmark, as in the main menu's **Word Wrap** row. Callers add the
/// row to a `GtkPopoverMenu` as a custom child under the id named by the
/// model's custom item, and sync the returned check image's opacity with
/// the toggle's state. The accelerator hint label is also returned so
/// callers can hide it while the row's shortcut does not apply.
pub(crate) fn build_menu_toggle_row(
    label_text: &str,
    accel_text: &str,
    active: bool,
) -> (gtk::Button, gtk::Image, gtk::Label) {
    use gtk::prelude::*;
    let label = gtk::Label::new(Some(label_text));
    label.set_xalign(0.0);

    let check = gtk::Image::from_icon_name("object-select-symbolic");
    check.set_opacity(if active { 1.0 } else { 0.0 });

    let accel = gtk::Label::new(Some(accel_text));
    accel.add_css_class("dim-label");
    accel.set_hexpand(true);
    accel.set_halign(gtk::Align::End);
    accel.set_margin_start(16);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.append(&label);
    content.append(&check);
    content.append(&accel);

    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.add_css_class("flat");
    button.add_css_class("based-tab-menu-check-row");
    (button, check, accel)
}

/// Guard a popover's content container against a synthetic initial `:hover`
/// (`PRELIGHT`) delivered when a popup maps while the pointer is still
/// stationary on its trigger button. Once real pointer motion occurs inside
/// `content`, normal hover highlighting applies.
pub(crate) fn clear_initial_popover_prelight(content: &impl gtk::prelude::IsA<gtk::Widget>) {
    use gtk::glib;
    use gtk::prelude::*;
    use std::cell::Cell;
    use std::rc::Rc;

    let root = content.as_ref();
    let moved = Rc::new(Cell::new(false));
    guard_buttons_against_initial_prelight(root, &moved);

    let initial_pos: Cell<Option<(f64, f64)>> = Cell::new(None);
    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let moved = moved.clone();
        let root_weak = root.downgrade();
        motion.connect_motion(move |_, x, y| {
            if moved.get() {
                return;
            }
            match initial_pos.get() {
                None => initial_pos.set(Some((x, y))),
                Some((ix, iy)) if (x - ix).abs() >= 0.5 || (y - iy).abs() >= 0.5 => {
                    moved.set(true);
                    if let Some(root) = root_weak.upgrade()
                        && let Some(picked) = root.pick(x, y, gtk::PickFlags::DEFAULT)
                    {
                        let button = if picked.is::<gtk::Button>() {
                            Some(picked)
                        } else {
                            picked.ancestor(gtk::Button::static_type())
                        };
                        if let Some(btn) = button {
                            btn.set_state_flags(gtk::StateFlags::PRELIGHT, false);
                        }
                    }
                }
                _ => {}
            }
        });
    }
    root.add_controller(motion);

    let root_weak = root.downgrade();
    glib::idle_add_local_once(move || {
        if !moved.get()
            && let Some(root) = root_weak.upgrade()
        {
            unset_subtree_prelight(&root);
        }
    });
}

/// Ratchet `widget`'s minimum width up to its current allocated width so a
/// popover never narrows while open (for example, as live filter results
/// shrink). Preserves any existing minimum height request. Pass a fresh `Cell`
/// per popover open so closing resets it.
pub(crate) fn ratchet_min_width(
    widget: &impl gtk::prelude::IsA<gtk::Widget>,
    max_width: &std::cell::Cell<i32>,
) {
    use gtk::prelude::*;

    let width = widget.width();
    if width > max_width.get() {
        max_width.set(width);
        let (_, cur_h) = widget.size_request();
        widget.set_size_request(width, cur_h);
    }
}

/// Ratchet `widget`'s minimum height up to its current allocated height so a
/// popover never shrinks vertically while open (for example, when live filter
/// results shrink or browsing into a smaller folder). Preserves any existing
/// minimum width request. Pass a fresh `Cell` per popover open so closing
/// resets it.
pub(crate) fn ratchet_min_height(
    widget: &impl gtk::prelude::IsA<gtk::Widget>,
    max_height: &std::cell::Cell<i32>,
) {
    use gtk::prelude::*;

    let height = widget.height();
    if height > max_height.get() {
        max_height.set(height);
        let (cur_w, _) = widget.size_request();
        widget.set_size_request(cur_w, height);
    }
}

/// Return whether `text` is a valid in-progress integer entry: empty, ASCII
/// digits, or (when `allow_negative`) an optional leading `-` followed by ASCII
/// digits.
pub(crate) fn is_valid_int_input(text: &str, allow_negative: bool) -> bool {
    if text.is_empty() {
        return true;
    }
    let digits = if allow_negative {
        text.strip_prefix('-').unwrap_or(text)
    } else {
        text
    };
    digits.bytes().all(|b| b.is_ascii_digit())
}

/// Restrict typed and pasted edits on an integer `gtk::Editable` (such as
/// `gtk::SpinButton` or `adw::SpinRow`) to ASCII digits, plus an optional
/// leading `-` when `allow_negative` is true.
pub(crate) fn restrict_int_input(editable: &impl gtk::prelude::EditableExt, allow_negative: bool) {
    use gtk::prelude::{EditableExt, EditableExtManual, ObjectExt};

    if let Some(delegate) = editable.delegate() {
        delegate.connect_insert_text(move |editable, new_text, position| {
            let existing = editable.text();
            let chars: Vec<char> = existing.chars().collect();
            let (del_start, del_end) = editable
                .selection_bounds()
                .map(|(a, b)| {
                    let a = (a.max(0) as usize).min(chars.len());
                    let b = (b.max(0) as usize).min(chars.len());
                    (a.min(b), a.max(b))
                })
                .unwrap_or_else(|| {
                    let pos = ((*position).max(0) as usize).min(chars.len());
                    (pos, pos)
                });
            let mut result = String::with_capacity(existing.len() + new_text.len());
            for &ch in &chars[..del_start] {
                result.push(ch);
            }
            result.push_str(new_text);
            for &ch in &chars[del_end..] {
                result.push(ch);
            }
            if !is_valid_int_input(&result, allow_negative) {
                editable.stop_signal_emission_by_name("insert-text");
            }
        });
    }
}

fn collect_popover_menu_items(widget: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
    use gtk::prelude::*;

    if !widget.is_visible() {
        return;
    }
    if widget.is::<gtk::Button>() || widget.css_name() == "modelbutton" {
        if widget.is_sensitive() && widget.is_focusable() {
            out.push(widget.clone());
        }
        return;
    }
    if let Some(stack) = widget.downcast_ref::<gtk::Stack>() {
        if let Some(visible) = stack.visible_child() {
            collect_popover_menu_items(&visible, out);
        }
        return;
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        child = next.next_sibling();
        collect_popover_menu_items(&next, out);
    }
}

/// Return all enabled, visible, focusable action items (`gtk::Button` and
/// `GtkModelButton`) inside `popover`'s currently visible content tree, in
/// visual traversal order.
pub(crate) fn enabled_popover_menu_items(
    popover: &impl gtk::prelude::IsA<gtk::Popover>,
) -> Vec<gtk::Widget> {
    use gtk::prelude::*;

    let mut items = Vec::new();
    if let Some(child) = popover.as_ref().child() {
        collect_popover_menu_items(&child, &mut items);
    }
    items
}

/// Focus `item` inside an open popover and make the enclosing window's focus
/// ring visible.
pub(crate) fn focus_popover_menu_item(item: &impl gtk::prelude::IsA<gtk::Widget>) {
    use gtk::prelude::*;

    let widget = item.as_ref();
    if widget.grab_focus()
        && let Some(window) = widget.root().and_downcast::<gtk::Window>()
    {
        window.set_focus_visible(true);
    }
}

/// Return whether `widget` (or a `gtk::Entry`'s inner text delegate) currently
/// holds keyboard focus.
pub(crate) fn widget_is_focused(widget: &gtk::Widget) -> bool {
    use gtk::prelude::*;

    if widget.is_focus() {
        return true;
    }
    widget
        .downcast_ref::<gtk::Entry>()
        .and_then(|e| e.delegate())
        .is_some_and(|d| d.is_focus())
}

/// Handle unmodified `Up`/`Down`/`Left`/`Right`/`Home`/`End` navigation across
/// a 2D list of focusable rows in a popover or dialog.
///
/// - `Up`/`Down` step between rows (wrapping top/bottom), landing on the first
///   item of the target row.
/// - `Left`/`Right` step horizontally within a row, wrapping into the
///   previous/next row at the edges.
/// - `Home`/`End` jump to the first/last row (skipped inside a `gtk::Entry`).
/// - Inside a `gtk::Entry`, `Left` leaves only at caret position 0 with no
///   selection, and `Right` leaves only at the end of text with no selection.
pub(crate) fn handle_row_grid_navigation(
    rows: &[Vec<gtk::Widget>],
    key: gtk::gdk::Key,
    modifiers: gtk::gdk::ModifierType,
) -> gtk::glib::Propagation {
    use gtk::prelude::*;

    if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) || rows.is_empty() {
        return gtk::glib::Propagation::Proceed;
    }

    enum Nav {
        Up,
        Down,
        Left,
        Right,
        Home,
        End,
    }
    let nav = match key {
        gtk::gdk::Key::Up | gtk::gdk::Key::KP_Up => Nav::Up,
        gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down => Nav::Down,
        gtk::gdk::Key::Left | gtk::gdk::Key::KP_Left => Nav::Left,
        gtk::gdk::Key::Right | gtk::gdk::Key::KP_Right => Nav::Right,
        gtk::gdk::Key::Home | gtk::gdk::Key::KP_Home => Nav::Home,
        gtk::gdk::Key::End | gtk::gdk::Key::KP_End => Nav::End,
        _ => return gtk::glib::Propagation::Proceed,
    };

    let current = rows
        .iter()
        .enumerate()
        .find_map(|(r, row)| row.iter().position(widget_is_focused).map(|c| (r, c)));

    if let Some((r, c)) = current
        && let Some(entry) = rows[r][c].downcast_ref::<gtk::Entry>()
    {
        match nav {
            Nav::Home | Nav::End => return gtk::glib::Propagation::Proceed,
            Nav::Left => {
                if entry.selection_bounds().is_some() || entry.position() > 0 {
                    return gtk::glib::Propagation::Proceed;
                }
            }
            Nav::Right => {
                let len = entry.text().chars().count() as i32;
                if entry.selection_bounds().is_some() || entry.position() < len {
                    return gtk::glib::Propagation::Proceed;
                }
            }
            Nav::Up | Nav::Down => {}
        }
    }

    let (target, enter_from_right) = match nav {
        Nav::Home => (&rows[0][0], false),
        Nav::End => (&rows[rows.len() - 1][0], true),
        Nav::Up => {
            let prev = match current {
                Some((0, _)) | None => rows.len() - 1,
                Some((r, _)) => r - 1,
            };
            (&rows[prev][0], true)
        }
        Nav::Down => {
            let next = match current {
                Some((r, _)) => (r + 1) % rows.len(),
                None => 0,
            };
            (&rows[next][0], false)
        }
        Nav::Left => match current {
            Some((r, c)) if c > 0 => (&rows[r][c - 1], true),
            Some((0, _)) | None => {
                let last = &rows[rows.len() - 1];
                (&last[last.len() - 1], true)
            }
            Some((r, _)) => {
                let prev = &rows[r - 1];
                (&prev[prev.len() - 1], true)
            }
        },
        Nav::Right => match current {
            Some((r, c)) if c + 1 < rows[r].len() => (&rows[r][c + 1], false),
            Some((r, _)) => (&rows[(r + 1) % rows.len()][0], false),
            None => (&rows[0][0], false),
        },
    };

    focus_popover_menu_item(target);
    if let Some(entry) = target.downcast_ref::<gtk::Entry>() {
        entry.set_position(if enter_from_right { -1 } else { 0 });
    }
    gtk::glib::Propagation::Stop
}

fn find_popover_stack(widget: &gtk::Widget) -> Option<gtk::Stack> {
    use gtk::prelude::*;

    if let Ok(stack) = widget.clone().downcast::<gtk::Stack>() {
        return Some(stack);
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        child = next.next_sibling();
        if let Some(stack) = find_popover_stack(&next) {
            return Some(stack);
        }
    }
    None
}

fn modelbutton_menu_name(widget: &gtk::Widget) -> Option<String> {
    use gtk::prelude::*;

    if widget.css_name() != "modelbutton" || widget.find_property("menu-name").is_none() {
        return None;
    }
    let name: Option<String> = widget.property("menu-name");
    name.filter(|s| !s.is_empty())
}

fn is_submenu_back_row(popover: &gtk::Popover, index: usize, widget: &gtk::Widget) -> bool {
    use gtk::prelude::*;

    if index != 0 || modelbutton_menu_name(widget).is_none() {
        return false;
    }
    popover
        .child()
        .and_then(|child| find_popover_stack(&child))
        .and_then(|stack| stack.visible_child_name())
        .is_some_and(|name| name != "main")
}

fn is_submenu_trigger(popover: &gtk::Popover, index: usize, widget: &gtk::Widget) -> bool {
    modelbutton_menu_name(widget).is_some() && !is_submenu_back_row(popover, index, widget)
}

/// Install standard keyboard navigation (`Up` / `Down` and `Left` / `Right`
/// with wraparound, `Home` / `End`) on an action-menu `gtk::Popover` or
/// `gtk::PopoverMenu`.
///
/// On a submenu trigger row, `Right` opens the submenu instead of stepping down;
/// on a submenu's topmost back row, `Left` closes the submenu instead of
/// wrapping up. `Enter`, `Space`, and `Esc` are left to GTK's native widget
/// and popover handling.
pub(crate) fn install_popover_menu_navigation(
    popover: &impl gtk::prelude::IsA<gtk::Popover>,
    controller_name: Option<&str>,
) {
    use gtk::gdk;
    use gtk::glib;
    use gtk::prelude::*;

    popover.as_ref().add_css_class("based-menu-popover");
    install_popover_menu_key_dismiss(popover);
    let keys = gtk::EventControllerKey::new();
    if let Some(name) = controller_name {
        keys.set_name(Some(name));
    }
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |controller, key, _, modifiers| {
        if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) {
            return glib::Propagation::Proceed;
        }
        enum Nav {
            Prev,
            Next,
            Left,
            Right,
            First,
            Last,
        }
        let nav = match key {
            gdk::Key::Up | gdk::Key::KP_Up => Nav::Prev,
            gdk::Key::Down | gdk::Key::KP_Down => Nav::Next,
            gdk::Key::Left | gdk::Key::KP_Left => Nav::Left,
            gdk::Key::Right | gdk::Key::KP_Right => Nav::Right,
            gdk::Key::Home | gdk::Key::KP_Home => Nav::First,
            gdk::Key::End | gdk::Key::KP_End => Nav::Last,
            _ => return glib::Propagation::Proceed,
        };
        let Some(popover) = controller.widget().and_downcast::<gtk::Popover>() else {
            return glib::Propagation::Proceed;
        };
        let items = enabled_popover_menu_items(&popover);
        if items.is_empty() {
            return glib::Propagation::Stop;
        }
        let current = items.iter().position(|item| item.is_focus());

        if matches!(nav, Nav::Right)
            && let Some(index) = current
            && is_submenu_trigger(&popover, index, &items[index])
        {
            let _ = items[index].activate();
            disable_modelbutton_hover_focus(&popover);
            let next_items = enabled_popover_menu_items(&popover);
            if let Some(target) = next_items
                .iter()
                .find(|item| item.is_focus())
                .or_else(|| next_items.first())
            {
                focus_popover_menu_item(target);
            }
            return glib::Propagation::Stop;
        }

        if matches!(nav, Nav::Left)
            && let Some(index) = current
            && is_submenu_back_row(&popover, index, &items[index])
        {
            let closed_name = popover
                .child()
                .and_then(|child| find_popover_stack(&child))
                .and_then(|stack| stack.visible_child_name())
                .map(|name| name.to_string());
            let _ = items[index].activate();
            disable_modelbutton_hover_focus(&popover);
            let parent_items = enabled_popover_menu_items(&popover);
            let target = closed_name
                .as_deref()
                .and_then(|name| {
                    parent_items
                        .iter()
                        .find(|item| modelbutton_menu_name(item).as_deref() == Some(name))
                })
                .or_else(|| parent_items.iter().find(|item| item.is_focus()))
                .or_else(|| parent_items.first());
            if let Some(target) = target {
                focus_popover_menu_item(target);
            }
            return glib::Propagation::Stop;
        }

        let target = match nav {
            Nav::First => &items[0],
            Nav::Last => &items[items.len() - 1],
            Nav::Next | Nav::Right => match current {
                Some(index) => &items[(index + 1) % items.len()],
                None => &items[0],
            },
            Nav::Prev | Nav::Left => match current {
                Some(0) | None => &items[items.len() - 1],
                Some(index) => &items[index - 1],
            },
        };
        focus_popover_menu_item(target);
        // GtkPopoverMenu keeps `SELECTED` on its last-focused `GtkModelButton`
        // when focus moves to a custom `gtk::Button` child; clear it so no
        // hover-style highlight lingers across mixed-widget sections.
        for item in &items {
            if item != target && item.css_name() == "modelbutton" {
                item.unset_state_flags(gtk::StateFlags::SELECTED);
            }
        }
        glib::Propagation::Stop
    });
    popover.as_ref().add_controller(keys);

    // Clear lingering `ACTIVE` highlights on menu rows and buttons if a press
    // is dragged outside the popover before release.
    let clear_active = gtk::GestureClick::new();
    clear_active.set_button(0);
    clear_active.set_propagation_phase(gtk::PropagationPhase::Capture);
    let schedule_clear = {
        let weak = popover.as_ref().downgrade();
        move || {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(popover) = weak.upgrade()
                    && let Some(child) = popover.child()
                {
                    clear_popover_item_active(&child);
                }
            });
        }
    };
    {
        let schedule_clear = schedule_clear.clone();
        clear_active.connect_end(move |_, _| schedule_clear());
    }
    {
        let schedule_clear = schedule_clear.clone();
        clear_active.connect_unpaired_release(move |_, _, _, _, _| schedule_clear());
    }
    popover.as_ref().add_controller(clear_active);
    popover.as_ref().connect_closed(move |popover| {
        if let Some(child) = popover.child() {
            clear_popover_item_active(&child);
        }
    });
}

fn clear_popover_item_active(widget: &gtk::Widget) {
    use gtk::prelude::*;

    if widget.css_name() == "modelbutton" || widget.is::<gtk::Button>() {
        widget.unset_state_flags(gtk::StateFlags::ACTIVE);
        return;
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        child = next.next_sibling();
        clear_popover_item_active(&next);
    }
}

fn strip_modelbutton_hover_focus(widget: &gtk::Widget) {
    use gtk::prelude::*;

    if widget.css_name() == "modelbutton" {
        let controllers = widget.observe_controllers();
        let to_remove: Vec<gtk::EventController> = (0..controllers.n_items())
            .filter_map(|i| controllers.item(i))
            .filter_map(|obj| obj.downcast::<gtk::EventControllerMotion>().ok())
            .map(Cast::upcast)
            .collect();
        for controller in to_remove {
            widget.remove_controller(&controller);
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            if next.css_name() == "accelerator"
                && let Some(label) = next.downcast_ref::<gtk::Label>()
            {
                let text = label.text();
                if text.contains("Delete") {
                    label.set_text(&text.replace("Delete", "Del"));
                }
            }
        }
        return;
    }
    let mut child = widget.first_child();
    while let Some(next) = child {
        child = next.next_sibling();
        strip_modelbutton_hover_focus(&next);
    }
}

/// Remove GTK's built-in hover-grabs-focus motion controller from
/// `GtkModelButton` items inside `popover` (including submenu stack pages) so
/// pointer hover and keyboard focus operate independently, matching plain
/// `gtk::Button` menus.
fn disable_modelbutton_hover_focus(popover: &gtk::Popover) {
    use gtk::prelude::*;

    if let Some(child) = popover.child() {
        strip_modelbutton_hover_focus(&child);
    }
}

/// Return whether `key` + `modifiers` is the standard context-menu trigger
/// (`Menu` with no modifiers, or `Shift+F10`).
pub(crate) fn is_context_menu_key(key: gtk::gdk::Key, modifiers: gtk::gdk::ModifierType) -> bool {
    let mods = modifiers & gtk::accelerator_get_default_mod_mask();
    (key == gtk::gdk::Key::Menu && mods.is_empty())
        || (key == gtk::gdk::Key::F10 && mods == gtk::gdk::ModifierType::SHIFT_MASK)
}

/// Dismiss `popover` when `Menu`, `Alt+Menu`, or `Shift+F10` is pressed while
/// focus is inside it.
///
/// Must be attached directly to the `gtk::Popover` (not an ancestor window or
/// dialog) because `gtk::Popover` is a `gtk::Native` whose popup surface stops
/// key-event propagation at the popover boundary. Running in capture phase
/// intercepts `Menu` / `Alt+Menu` / `Shift+F10` before any embedded
/// `gtk::Entry` can open GTK's default text context menu on top of the
/// popover. Safe to call more than once on the same popover.
pub(crate) fn install_popover_menu_key_dismiss(popover: &impl gtk::prelude::IsA<gtk::Popover>) {
    use gtk::glib;
    use gtk::prelude::*;

    const CONTROLLER_NAME: &str = "based-popover-menu-key-dismiss";

    let popover = popover.as_ref();
    let controllers = popover.observe_controllers();
    for idx in 0..controllers.n_items() {
        if let Some(ctrl) = controllers
            .item(idx)
            .and_downcast::<gtk::EventControllerKey>()
            && ctrl.name().as_deref() == Some(CONTROLLER_NAME)
        {
            return;
        }
    }

    let keys = gtk::EventControllerKey::new();
    keys.set_name(Some(CONTROLLER_NAME));
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pop_weak = popover.downgrade();
    keys.connect_key_pressed(move |_, key, _, state| {
        let mods = state & gtk::accelerator_get_default_mod_mask();
        let is_alt_menu = key == gtk::gdk::Key::Menu && mods == gtk::gdk::ModifierType::ALT_MASK;
        if !is_context_menu_key(key, state) && !is_alt_menu {
            return glib::Propagation::Proceed;
        }
        if let Some(popover) = pop_weak.upgrade()
            && popover.is_visible()
        {
            popover.popdown();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    popover.add_controller(keys);
}

/// Wire a `gtk::MenuButton`'s popover (created via `set_menu_model` or
/// `set_popover`) with standard keyboard navigation, independent hover/focus,
/// and immediate visible focus on its first enabled item whenever it opens.
pub(crate) fn install_menu_button_popover_navigation(
    button: &gtk::MenuButton,
    controller_name: Option<&str>,
) {
    use gtk::glib;
    use gtk::prelude::*;

    let Some(popover) = button.popover() else {
        return;
    };
    install_popover_menu_navigation(&popover, controller_name);
    popover.connect_show(|pop| {
        disable_modelbutton_hover_focus(pop);
        let pop_weak = pop.downgrade();
        glib::idle_add_local_once(move || {
            let Some(pop) = pop_weak.upgrade() else {
                return;
            };
            if !pop.is_visible() {
                return;
            }
            disable_modelbutton_hover_focus(&pop);
            if let Some(first) = enabled_popover_menu_items(&pop).into_iter().next() {
                focus_popover_menu_item(&first);
            }
        });
    });
}

/// Suppress a widget's tooltip while `popover` is visible so it cannot appear
/// over or obscure the open popover, restoring it once the popover closes.
///
/// Works for both static and dynamically updated `tooltip_text` values:
/// `tooltip_text` is preserved while `has_tooltip` is temporarily cleared, and
/// any `tooltip_text` update while `popover` is visible keeps `has_tooltip`
/// cleared until `popover` closes.
pub(crate) fn suppress_tooltip_while_popover_open(
    target: &impl gtk::prelude::IsA<gtk::Widget>,
    popover: &impl gtk::prelude::IsA<gtk::Popover>,
) {
    use gtk::prelude::*;

    let target = target.as_ref();
    let popover = popover.as_ref();

    let target_weak = target.downgrade();
    popover.connect_show(move |_| {
        if let Some(target) = target_weak.upgrade() {
            target.set_has_tooltip(false);
        }
    });

    let target_weak = target.downgrade();
    popover.connect_closed(move |_| {
        if let Some(target) = target_weak.upgrade() {
            target.set_has_tooltip(target.tooltip_text().is_some());
        }
    });

    let popover_weak = popover.downgrade();
    target.connect_tooltip_text_notify(move |target| {
        if popover_weak
            .upgrade()
            .is_some_and(|popover| popover.is_visible())
        {
            target.set_has_tooltip(false);
        }
    });
}

/// Suppress a widget whose tooltip is produced dynamically by a
/// `query-tooltip` handler, restoring tooltip eligibility when the popover
/// closes.
pub(crate) fn suppress_query_tooltip_while_popover_open(
    target: &impl gtk::prelude::IsA<gtk::Widget>,
    popover: &impl gtk::prelude::IsA<gtk::Popover>,
) {
    use gtk::prelude::*;

    let target = target.as_ref();
    let popover = popover.as_ref();

    let target_weak = target.downgrade();
    popover.connect_show(move |_| {
        if let Some(target) = target_weak.upgrade() {
            target.set_has_tooltip(false);
        }
    });

    let target_weak = target.downgrade();
    popover.connect_closed(move |_| {
        if let Some(target) = target_weak.upgrade() {
            target.set_has_tooltip(true);
        }
    });
}

/// The full text to show as a tooltip for a label only while it is actually
/// ellipsized (and has been allocated a positive width).
pub(crate) fn ellipsized_tooltip_text(label: &gtk::Label) -> Option<gtk::glib::GString> {
    use gtk::prelude::*;

    (label.width() > 0 && label.layout().is_ellipsized()).then(|| label.text())
}

/// Full path tooltip text for a pane-header label when its displayed text has
/// been shortened (for example, `~/` replacing the home directory) or is
/// currently ellipsized.
pub(crate) fn path_header_tooltip_text(label: &gtk::Label, full_path: &str) -> Option<String> {
    use gtk::prelude::*;

    let shortened = label.text().as_str() != full_path;
    let ellipsized = label.width() > 0 && label.layout().is_ellipsized();
    (shortened || ellipsized).then(|| full_path.to_string())
}

/// Attach a dynamic full-path tooltip to a pane-header label backed by
/// `full_path`. The tooltip appears when the displayed path is shortened (e.g.
/// with `~`) or ellipsized.
pub(crate) fn attach_path_header_tooltip(
    label: &gtk::Label,
    full_path: std::rc::Rc<std::cell::RefCell<Option<std::path::PathBuf>>>,
) {
    use gtk::prelude::*;

    label.set_has_tooltip(true);
    label.connect_query_tooltip(move |label, _, _, _, tooltip| {
        let Some(path) = full_path
            .borrow()
            .as_deref()
            .map(|p| p.display().to_string())
        else {
            return false;
        };
        let Some(text) = path_header_tooltip_text(label, &path) else {
            return false;
        };
        tooltip.set_text(Some(&text));
        true
    });
}

const POPOVER_FALLBACK_DISPLAY_HEIGHT: i32 = 720;
const POPOVER_MIN_LIST_HEIGHT: i32 = 120;

fn popover_max_list_height_from_metrics(
    monitor_metrics: Option<(i32, i32, i32)>,
    window_height: Option<i32>,
    reserved_chrome: i32,
) -> i32 {
    let monitor_height = monitor_metrics.and_then(|(raw_h, monitor_scale, surface_scale)| {
        if raw_h <= 0 {
            return None;
        }
        // Some Wayland compositors (notably ChromeOS/Sommelier) report
        // `wl_output` geometry in physical pixels with `monitor.scale_factor == 1`
        // while the window surface uses a higher integer `scale_factor` (e.g. 2).
        // Normalize back to logical window coordinates when the surface scale
        // exceeds the monitor scale.
        let logical_h = if monitor_scale > 0 && surface_scale > monitor_scale {
            raw_h * monitor_scale / surface_scale
        } else {
            raw_h
        };
        (logical_h > 0).then_some(logical_h)
    });
    let available = monitor_height
        .or_else(|| window_height.filter(|&h| h > 0))
        .unwrap_or(POPOVER_FALLBACK_DISPLAY_HEIGHT);
    (available * 2 / 3 - reserved_chrome).max(POPOVER_MIN_LIST_HEIGHT)
}

/// Compute the maximum content height for a scrollable list inside a popover,
/// capping total popover height at two-thirds of the display height while
/// accounting for the popover's own fixed `reserved_chrome` (headers,
/// separators, footers, margins).
pub(crate) fn popover_max_list_height(
    anchor: &impl gtk::prelude::IsA<gtk::Widget>,
    reserved_chrome: i32,
) -> i32 {
    use gtk::prelude::*;

    let root = if anchor.is::<gtk::Popover>() {
        anchor.parent().and_then(|p| p.root())
    } else {
        anchor.root()
    };
    let monitor_metrics = root.as_ref().and_then(|r| r.surface()).and_then(|surface| {
        let monitor = surface.display().monitor_at_surface(&surface)?;
        Some((
            monitor.geometry().height(),
            monitor.scale_factor(),
            surface.scale_factor(),
        ))
    });
    let window_height = root
        .and_then(|r| r.downcast::<gtk::Window>().ok())
        .map(|w| w.height());
    popover_max_list_height_from_metrics(monitor_metrics, window_height, reserved_chrome)
}

/// Open an action-menu popover and visibly focus `initial_item` (or the first
/// enabled menu item) regardless of whether it was opened by pointer or
/// keyboard.
pub(crate) fn popup_menu_popover(
    popover: &impl gtk::prelude::IsA<gtk::Popover>,
    initial_item: Option<&gtk::Widget>,
) {
    use gtk::prelude::*;

    let popover = popover.as_ref();
    install_popover_menu_key_dismiss(popover);
    disable_modelbutton_hover_focus(popover);
    popover.popup();
    disable_modelbutton_hover_focus(popover);
    let target = initial_item
        .filter(|w| w.is_visible() && w.is_sensitive() && w.is_focusable())
        .cloned()
        .or_else(|| enabled_popover_menu_items(popover).into_iter().next());
    if let Some(target) = target {
        focus_popover_menu_item(&target);
    }
}

/// Replace `GtkTextView`/`GtkSourceView`'s default right-click menu on a
/// read-only `sourceview5::View` (such as Review Changes panes and Markdown
/// Preview) with a minimal **Copy** / **Select All** popover that removes
/// GtkSourceView's built-in **Change Case** submenu and follows Based's
/// standard popover keyboard navigation and focus conventions.
/// Build a minimal read-only context menu (**Copy**, **Select All**, and an
/// optional second section with one extra action such as **Clear**, with an
/// optional accelerator hint).
pub(crate) fn build_readonly_context_menu(
    extra: Option<(&str, &str, Option<&str>)>,
) -> gtk::gio::Menu {
    use gtk::prelude::ToVariant;

    let menu = gtk::gio::Menu::new();
    let main = gtk::gio::Menu::new();
    let copy_item = gtk::gio::MenuItem::new(Some("Copy"), Some("ctx.copy"));
    copy_item.set_attribute_value("accel", Some(&"<Control>c".to_variant()));
    main.append_item(&copy_item);
    let select_all_item = gtk::gio::MenuItem::new(Some("Select All"), Some("ctx.select-all"));
    select_all_item.set_attribute_value("accel", Some(&"<Control>a".to_variant()));
    main.append_item(&select_all_item);
    menu.append_section(None, &main);

    if let Some((label, action, accel)) = extra {
        let extra_section = gtk::gio::Menu::new();
        let item = gtk::gio::MenuItem::new(Some(label), Some(action));
        if let Some(accel) = accel {
            item.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        extra_section.append_item(&item);
        menu.append_section(None, &extra_section);
    }

    menu
}

/// Install a minimal read-only context menu (**Copy**, **Select All**) on a
/// read-only `sourceview5::View`, replacing GTK's default menu.
pub(crate) fn install_readonly_view_context_menu(
    view: &sourceview5::View,
    parent: &impl gtk::prelude::IsA<gtk::Widget>,
) -> gtk::PopoverMenu {
    let (base, _) = install_readonly_view_context_menu_inner(view, parent, None);
    base
}

/// Install a minimal read-only context menu (**Copy**, **Select All**) plus a
/// separate static 3-item popover containing a conditional **Clear** row shown
/// only while `is_clear_visible()` returns true (and enabled while the buffer
/// is non-empty). Using two prebuilt popovers avoids GTK4's menu-model swap
/// measurement glitch on first popup. When `clear_ctrl_delete` is true,
/// `Ctrl+Delete` triggers `on_clear` directly while `is_clear_visible()` is
/// true and the buffer is non-empty.
pub(crate) fn install_readonly_view_context_menu_with_clear(
    view: &sourceview5::View,
    parent: &impl gtk::prelude::IsA<gtk::Widget>,
    clear_label: &'static str,
    clear_ctrl_delete: bool,
    is_clear_visible: impl Fn() -> bool + 'static,
    on_clear: impl Fn() + 'static,
) -> [gtk::PopoverMenu; 2] {
    let (base, clear) = install_readonly_view_context_menu_inner(
        view,
        parent,
        Some(ReadonlyClearSpec {
            label: clear_label,
            ctrl_delete: clear_ctrl_delete,
            is_visible: Box::new(is_clear_visible),
            on_clear: Box::new(on_clear),
        }),
    );
    [base, clear.expect("clear popover built")]
}

struct ReadonlyClearSpec {
    label: &'static str,
    ctrl_delete: bool,
    is_visible: Box<dyn Fn() -> bool>,
    on_clear: Box<dyn Fn()>,
}

fn install_readonly_view_context_menu_inner(
    view: &sourceview5::View,
    parent: &impl gtk::prelude::IsA<gtk::Widget>,
    clear: Option<ReadonlyClearSpec>,
) -> (gtk::PopoverMenu, Option<gtk::PopoverMenu>) {
    use gtk::prelude::*;
    use gtk::{gdk, gio, glib};
    use std::rc::Rc;

    debug_assert!(
        parent.as_ref().layout_manager().is_some(),
        "readonly context menu parent must have a GtkLayoutManager"
    );

    // Drop GtkSourceView's built-in "Change Case" extra menu.
    view.set_extra_menu(None::<&gio::MenuModel>);

    let actions = gio::SimpleActionGroup::new();
    for (name, target) in [
        ("copy", "clipboard.copy"),
        ("select-all", "selection.select-all"),
    ] {
        let action = gio::SimpleAction::new(name, None);
        let weak_view = view.downgrade();
        action.connect_activate(move |_, _| {
            if let Some(view) = weak_view.upgrade() {
                let _ = view.activate_action(target, None);
            }
        });
        actions.add_action(&action);
    }

    let make_popover = |menu: &gio::Menu| {
        let popover = gtk::PopoverMenu::from_model(Some(menu));
        popover.insert_action_group("ctx", Some(&actions));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_parent(parent.as_ref());
        install_popover_menu_navigation(&popover, Some("based-readonly-menu-keys"));
        let pop = popover.clone();
        parent.as_ref().connect_destroy(move |_| {
            if pop.parent().is_some() {
                pop.unparent();
            }
        });
        popover
    };

    let base_popover = make_popover(&build_readonly_context_menu(None));

    let clear_state = clear.map(|spec| {
        let on_clear = Rc::new(spec.on_clear);
        let action = gio::SimpleAction::new("clear", None);
        {
            let on_clear = on_clear.clone();
            action.connect_activate(move |_, _| on_clear());
        }
        actions.add_action(&action);
        let accel = spec.ctrl_delete.then_some("<Control>Delete");
        let clear_popover = make_popover(&build_readonly_context_menu(Some((
            spec.label,
            "ctx.clear",
            accel,
        ))));
        (
            clear_popover,
            Rc::new(spec.is_visible),
            on_clear,
            spec.ctrl_delete,
        )
    });

    let clear_popover_out = clear_state.as_ref().map(|(pop, _, _, _)| pop.clone());

    let sync_and_pick = {
        let actions = actions.clone();
        let base_popover = base_popover.clone();
        let clear_picker = clear_state
            .as_ref()
            .map(|(pop, is_visible, _, _)| (pop.clone(), is_visible.clone()));
        move |view: &sourceview5::View| -> gtk::PopoverMenu {
            let buffer = view.buffer();
            let has_selection = buffer.has_selection();
            let all_selected = buffer
                .selection_bounds()
                .is_some_and(|(start, end)| start.is_start() && end.is_end());
            let can_select_all = buffer.char_count() > 0 && !all_selected;
            for (name, enabled) in [("copy", has_selection), ("select-all", can_select_all)] {
                if let Some(action) = actions
                    .lookup_action(name)
                    .and_then(|a| a.downcast::<gio::SimpleAction>().ok())
                {
                    action.set_enabled(enabled);
                }
            }
            if let Some((clear_pop, is_visible)) = &clear_picker {
                let show_clear = is_visible();
                if let Some(action) = actions
                    .lookup_action("clear")
                    .and_then(|a| a.downcast::<gio::SimpleAction>().ok())
                {
                    action.set_enabled(show_clear && buffer.char_count() > 0);
                }
                if show_clear {
                    return clear_pop.clone();
                }
            }
            base_popover.clone()
        }
    };

    {
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        right_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_view = view.downgrade();
        let weak_parent = parent.as_ref().downgrade();
        let sync = sync_and_pick.clone();
        right_click.connect_pressed(move |gesture, _, x, y| {
            let mods = gesture.current_event_state() & gtk::accelerator_get_default_mod_mask();
            if mods.contains(gdk::ModifierType::ALT_MASK) {
                return;
            }
            let (Some(view), Some(parent)) = (weak_view.upgrade(), weak_parent.upgrade()) else {
                return;
            };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            view.grab_focus();
            let pop = sync(&view);
            let (px, py) = view
                .compute_point(&parent, &gtk::graphene::Point::new(x as f32, y as f32))
                .map(|p| (p.x().round() as i32, p.y().round() as i32))
                .unwrap_or((x as i32, y as i32));
            let rect = gdk::Rectangle::new(px, py, 1, 1);
            pop.set_pointing_to(Some(&rect));
            popup_menu_popover(&pop, None);
        });
        view.add_controller(right_click);
    }

    {
        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-readonly-menu-shortcut"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_view = view.downgrade();
        let weak_parent = parent.as_ref().downgrade();
        let sync = sync_and_pick;
        let ctrl_del = clear_state.and_then(|(_, is_visible, on_clear, enabled)| {
            enabled.then_some((is_visible, on_clear))
        });
        keys.connect_key_pressed(move |_, key, _, state| {
            let mods = state & gtk::accelerator_get_default_mod_mask();
            if mods == gdk::ModifierType::CONTROL_MASK
                && matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete)
                && let Some((is_visible, on_clear)) = &ctrl_del
            {
                if is_visible()
                    && weak_view
                        .upgrade()
                        .is_some_and(|view| view.buffer().char_count() > 0)
                {
                    on_clear();
                }
                return glib::Propagation::Stop;
            }
            if !is_context_menu_key(key, state) {
                return glib::Propagation::Proceed;
            }
            let (Some(view), Some(parent)) = (weak_view.upgrade(), weak_parent.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            let pop = sync(&view);
            let buffer = view.buffer();
            let iter = buffer.iter_at_mark(&buffer.get_insert());
            let loc = view.iter_location(&iter);
            let (wx, wy) = view.buffer_to_window_coords(
                gtk::TextWindowType::Widget,
                loc.x(),
                loc.y() + loc.height(),
            );
            let visible = view.visible_rect();
            let (min_x, min_y) =
                view.buffer_to_window_coords(gtk::TextWindowType::Widget, visible.x(), visible.y());
            let (max_x, max_y) = view.buffer_to_window_coords(
                gtk::TextWindowType::Widget,
                visible.x() + visible.width(),
                visible.y() + visible.height(),
            );
            let cx = wx.clamp(min_x, max_x.max(min_x));
            let cy = wy.clamp(min_y, max_y.max(min_y));
            let (px, py) = view
                .compute_point(&parent, &gtk::graphene::Point::new(cx as f32, cy as f32))
                .map(|p| (p.x().round() as i32, p.y().round() as i32))
                .unwrap_or((cx, cy));
            let rect = gdk::Rectangle::new(px, py, 1, 1);
            pop.set_pointing_to(Some(&rect));
            popup_menu_popover(&pop, None);
            glib::Propagation::Stop
        });
        view.add_controller(keys);
    }

    (base_popover, clear_popover_out)
}

pub fn initialize(app: &adw::Application) {
    theme::install();
    spelling::initialize();
    window::initialize(app);
    theme::apply_appearance(crate::core::appearance::Appearance::load_from(
        &crate::core::appearance::Appearance::default_path(),
    ));
    theme::install_css();
}

#[cfg(test)]
mod tests {
    use super::{is_valid_int_input, popover_max_list_height_from_metrics};

    #[test]
    fn is_valid_int_input_respects_sign_and_digits() {
        assert!(is_valid_int_input("", false));
        assert!(is_valid_int_input("1500", false));
        assert!(!is_valid_int_input("-1", false));
        assert!(!is_valid_int_input("+1", false));
        assert!(!is_valid_int_input("12a", false));
        assert!(!is_valid_int_input("1.5", false));

        assert!(is_valid_int_input("", true));
        assert!(is_valid_int_input("-", true));
        assert!(is_valid_int_input("-42", true));
        assert!(!is_valid_int_input("--42", true));
        assert!(!is_valid_int_input("4-2", true));
        assert!(!is_valid_int_input("+42", true));
    }

    #[test]
    fn popover_max_list_height_normalizes_hidpi_monitor_scale_and_falls_back() {
        // Standard 1080p display at 1x or 2x where monitor and surface scales match.
        assert_eq!(
            popover_max_list_height_from_metrics(Some((1080, 1, 1)), Some(600), 160),
            560
        );
        assert_eq!(
            popover_max_list_height_from_metrics(Some((1080, 2, 2)), Some(600), 160),
            560
        );
        // ChromeOS/Sommelier: physical 1440px reported at monitor_scale=1 with surface_scale=2
        // -> logical 720px -> 2/3 is 480px -> 480 - 160 = 320px.
        assert_eq!(
            popover_max_list_height_from_metrics(Some((1440, 1, 2)), Some(672), 160),
            320
        );
        // Falls back to window height, then default 720px, and floors at 120px.
        assert_eq!(
            popover_max_list_height_from_metrics(None, Some(900), 150),
            450
        );
        assert_eq!(popover_max_list_height_from_metrics(None, None, 160), 320);
        assert_eq!(
            popover_max_list_height_from_metrics(Some((300, 1, 1)), None, 160),
            120
        );
    }
}
