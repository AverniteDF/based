//! Restore in-window editing focus after transient UI closes. This never
//! presents or activates a toplevel window; desktop activation remains the
//! compositor's responsibility.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::ui::status_bar::READ_ONLY_WARNING_CLASS;

use super::AppWindow;
use super::tab::DocumentTab;

impl AppWindow {
    pub(super) fn connect_transient_focus(
        this: &Rc<Self>,
        popovers: impl IntoIterator<Item = gtk::Popover>,
    ) {
        // A menu closing because an action was chosen must not override that
        // action's focus (a new dialog, a file chooser, etc.). Find/Replace
        // are restored explicitly if GTK hands focus back to the menu button.
        // Check on idle because closure can precede action activation.
        let action_chosen = this.focus_action_chosen.clone();
        // These actions do not claim focus. Choosing one must still restore the
        // editor. The submenu actions only control their headings' sensitivity.
        const FOCUS_NEUTRAL_ACTIONS: [&str; 43] = [
            "copy-tab-file-name",
            "copy-tab-full-path",
            "close-other-saved-tabs",
            "insert-menu",
            "format-menu",
            "trim-whitespace-menu",
            "change-case-menu",
            "change-case-upper",
            "change-case-lower",
            "change-case-toggle",
            "change-case-title",
            "wrap-lines-menu",
            "unwrap-lines",
            "sort-menu",
            "sort-ascending",
            "sort-descending",
            "sort-case-sensitive-ascending",
            "sort-case-sensitive-descending",
            "sort-natural-ascending",
            "sort-natural-descending",
            "sort-reverse",
            "sort-remove-duplicates",
            "indent-add-space",
            "indent-remove-space",
            "indent-increase-include-empty",
            "indent-decrease-no-flattening",
            "indent-double",
            "indent-halve",
            "trim-leading-whitespace",
            "trim-trailing-whitespace",
            "trim-blank-lines-strip",
            "trim-blank-lines-remove",
            "convert-eol-lf",
            "convert-eol-crlf",
            "save",
            "reload",
            "refresh-explorer",
            "close-explorer",
            "parent-folder",
            "next-misspelled-word",
            "previous-misspelled-word",
            "spelling-add",
            "spelling-suggestion",
        ];
        for name in this.window.list_actions() {
            if FOCUS_NEUTRAL_ACTIONS.contains(&name.as_str()) {
                continue;
            }
            if let Some(action) = this
                .window
                .lookup_action(&name)
                // Adding an activate handler to a stateful SimpleAction
                // disables its default toggle behavior. Stateful menu items
                // here are display toggles, not dialog-opening actions.
                .filter(|action| action.state().is_none())
                .and_then(|action| action.downcast::<gtk::gio::SimpleAction>().ok())
            {
                let chosen = action_chosen.clone();
                action.connect_activate(move |_, _| chosen.set(true));
            }
        }
        for popover in popovers {
            Self::connect_popover_focus(this, &popover, action_chosen.clone());
        }

        // Remember the most recent real work-area focus widget (Folder Sidebar
        // tree or active tab editor/Find/Diff) so closing any transient popover
        // returns keyboard focus to where the user actually was, without being
        // clobbered by status-bar or header buttons taking temporary focus when
        // a popover unmaps.
        {
            let weak = Rc::downgrade(this);
            this.window.connect_focus_widget_notify(move |window| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                let Some(widget) = gtk::prelude::GtkWindowExt::focus(window) else {
                    return;
                };
                if this.is_work_area_widget(&widget) {
                    this.last_focus.set(Some(&widget));
                    if !this.explorer.is_tree_widget(&widget) {
                        // Defer clearing the sidebar selection until idle so
                        // transient focus hops (such as opening a file from the
                        // sidebar before focus returns to the tree) keep it.
                        let weak_idle = weak.clone();
                        glib::idle_add_local_once(move || {
                            let Some(this) = weak_idle.upgrade() else {
                                return;
                            };
                            if this.window.visible_dialog().is_some() {
                                return;
                            }
                            if let Some(focus) = gtk::prelude::GtkWindowExt::focus(&this.window)
                                && this.is_work_area_widget(&focus)
                                && !this.explorer.is_tree_widget(&focus)
                            {
                                this.explorer.clear_selection();
                            }
                        });
                    }
                }
            });
        }

        // Covers opening and closing of save prompts, Manage App, About,
        // Run Script, Find in Files, File Chooser and other Adwaita dialogs:
        // opening immediately reveals the focus outline on the dialog's
        // initial focus widget, and closing restores the previous work-area
        // focus (sidebar tree, Find bar, or Diff pane when the dialog was
        // opened from there, otherwise the active tab) after the dialog's
        // own close handlers have run.
        let weak = Rc::downgrade(this);
        this.window.connect_visible_dialog_notify(move |window| {
            if let Some(dialog) = window.visible_dialog() {
                window.set_focus_visible(true);
                let win_weak = window.downgrade();
                let dialog_weak = dialog.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(window) = win_weak.upgrade()
                        && window.visible_dialog().is_some()
                    {
                        window.set_focus_visible(true);
                    }
                    if let Some(dialog) = dialog_weak.upgrade()
                        && let Some(root) = dialog.root().and_downcast::<gtk::Window>()
                    {
                        root.set_focus_visible(true);
                    }
                });
                return;
            }
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(this) = weak.upgrade() {
                    this.restore_previous_focus_ignoring(None);
                }
            });
        });
    }

    fn connect_wrap_width_row(
        this: &Rc<Self>,
        row: &super::menus::WrapWidthRow,
        popover: &gtk::PopoverMenu,
    ) {
        const PRESSED_CLASS: &str = "based-wrap-width-pressed";
        let is_in_max_width_area = |root: &gtk::Box, value_button: &gtk::Button, x: f64, y: f64| {
            root.contains(x, y)
                && !root
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|target| {
                        target == *value_button || target.is_ancestor(value_button)
                    })
        };

        let weak = Rc::downgrade(this);
        let row_ref = row.clone();
        let popover_weak = popover.downgrade();
        let pressed = Rc::new(Cell::new(false));
        let click = gtk::GestureClick::new();
        click.set_button(gtk::gdk::BUTTON_PRIMARY);
        {
            let root = row.root.downgrade();
            let value_button = row.value_button.downgrade();
            let pressed = pressed.clone();
            click.connect_pressed(move |_, _, x, y| {
                let (Some(root), Some(value_button)) = (root.upgrade(), value_button.upgrade())
                else {
                    return;
                };
                if is_in_max_width_area(&root, &value_button, x, y) {
                    pressed.set(true);
                    root.add_css_class(PRESSED_CLASS);
                }
            });
        }
        {
            let root = row.root.downgrade();
            let pressed = pressed.clone();
            click.connect_end(move |_, _| {
                pressed.set(false);
                if let Some(root) = root.upgrade() {
                    root.remove_css_class(PRESSED_CLASS);
                }
            });
        }
        {
            let pressed = pressed.clone();
            let row_ref = row_ref.clone();
            let popover_weak = popover_weak.clone();
            click.connect_released(move |_, _, x, y| {
                let (Some(this), Some(popover)) = (weak.upgrade(), popover_weak.upgrade()) else {
                    return;
                };
                row_ref.root.remove_css_class(PRESSED_CLASS);
                if pressed.replace(false)
                    && is_in_max_width_area(&row_ref.root, &row_ref.value_button, x, y)
                {
                    this.apply_wrap_from_row(&row_ref, &popover);
                }
            });
        }
        row.root.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        {
            let root = row.root.downgrade();
            let value_button = row.value_button.downgrade();
            let pressed = pressed.clone();
            motion.connect_motion(move |_, x, y| {
                if !pressed.get() {
                    return;
                }
                let (Some(root), Some(value_button)) = (root.upgrade(), value_button.upgrade())
                else {
                    return;
                };
                if is_in_max_width_area(&root, &value_button, x, y) {
                    root.add_css_class(PRESSED_CLASS);
                } else {
                    root.remove_css_class(PRESSED_CLASS);
                }
            });
        }
        {
            let root = row.root.downgrade();
            let pressed = pressed.clone();
            motion.connect_leave(move |_| {
                if pressed.get()
                    && let Some(root) = root.upgrade()
                {
                    root.remove_css_class(PRESSED_CLASS);
                }
            });
        }
        row.root.add_controller(motion);

        {
            let root = row.root.downgrade();
            row.root.connect_unmap(move |_| {
                pressed.set(false);
                if let Some(root) = root.upgrade() {
                    root.remove_css_class(PRESSED_CLASS);
                }
            });
        }
        {
            let weak_btn = row.value_button.downgrade();
            row.value_button.connect_clicked(move |_| {
                if let Some(btn) = weak_btn.upgrade() {
                    crate::ui::focus_popover_menu_item(&btn);
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            let row_ref = row.clone();
            let popover_weak = popover.downgrade();
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            keys.connect_key_pressed(move |_, key, _, modifiers| {
                use gtk::gdk::{Key, ModifierType};
                if !modifiers.intersects(
                    ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK,
                ) && matches!(
                    key,
                    Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::space | Key::KP_Space
                ) {
                    if let (Some(this), Some(popover)) = (weak.upgrade(), popover_weak.upgrade()) {
                        this.apply_wrap_from_row(&row_ref, &popover);
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            row.value_button.add_controller(keys);
        }
    }

    /// Connect the editor's custom context menu and standalone Insert (`Alt+I`)
    /// / Format (`Alt+F`) menus for activation, dynamic action state updates,
    /// and focus restoration.
    pub(super) fn wire_editor_context_menu(
        this: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        menu: &super::tab::ContextMenuWidgets,
    ) {
        let weak = Rc::downgrade(this);
        let weak_tab = Rc::downgrade(tab);
        menu.popover.connect_show(move |popover| {
            if let Some(tab) = weak_tab.upgrade() {
                tab.sync_context_menu_actions();
                super::menus::decorate_context_submenu_headers(popover);
            }
            if let Some(this) = weak.upgrade() {
                this.update_context_menu_actions();
            }
        });
        Self::connect_wrap_width_row(this, &menu.wrap_width_row, &menu.popover);
        Self::connect_popover_focus(
            this,
            menu.popover.upcast_ref(),
            this.focus_action_chosen.clone(),
        );
    }

    pub(super) fn wire_editor_insert_menu(
        this: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        popover: &gtk::PopoverMenu,
    ) {
        let weak = Rc::downgrade(this);
        let weak_tab = Rc::downgrade(tab);
        popover.connect_show(move |_| {
            if let Some(tab) = weak_tab.upgrade() {
                tab.sync_context_menu_actions();
            }
            if let Some(this) = weak.upgrade() {
                this.update_context_menu_actions();
            }
        });
        Self::connect_popover_focus(this, popover.upcast_ref(), this.focus_action_chosen.clone());
    }

    pub(super) fn wire_editor_format_menu(
        this: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        menu: &super::tab::FormatMenuWidgets,
    ) {
        let weak = Rc::downgrade(this);
        let weak_tab = Rc::downgrade(tab);
        menu.popover.connect_show(move |popover| {
            if let Some(tab) = weak_tab.upgrade() {
                tab.sync_format_menu();
                super::menus::decorate_context_submenu_headers(popover);
            }
            if let Some(this) = weak.upgrade() {
                this.update_context_menu_actions();
            }
        });
        Self::connect_wrap_width_row(this, &menu.wrap_width_row, &menu.popover);
        Self::connect_popover_focus(
            this,
            menu.popover.upcast_ref(),
            this.focus_action_chosen.clone(),
        );
    }

    pub(super) fn wire_editor_submenu(
        this: &Rc<Self>,
        popover: &gtk::PopoverMenu,
        wrap_width_row: Option<&super::menus::WrapWidthRow>,
    ) {
        let weak = Rc::downgrade(this);
        popover.connect_show(move |_| {
            if let Some(this) = weak.upgrade() {
                this.update_context_menu_actions();
            }
        });
        Self::connect_popover_focus(this, popover.upcast_ref(), this.focus_action_chosen.clone());
        if let Some(row) = wrap_width_row {
            Self::connect_wrap_width_row(this, row, popover);
        }
    }

    pub(super) fn wire_editor_spelling_menu(
        this: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        popover: &gtk::PopoverMenu,
    ) {
        let weak = Rc::downgrade(this);
        popover.connect_visible_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.sync_editor_scrollbar();
            }
        });
        Self::connect_popover_focus(this, popover.upcast_ref(), this.focus_action_chosen.clone());
        Self::connect_spelling_menu_keys(this, tab, popover);
    }

    /// Connect the editor's right-click gesture and standalone submenu keyboard
    /// shortcuts. The popup menus themselves are built and wired on first use.
    pub(super) fn watch_editor_context_menu(this: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
        right_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_tab = Rc::downgrade(tab);
        right_click.connect_pressed(move |gesture, _, x, y| {
            let Some(tab) = weak_tab.upgrade() else {
                return;
            };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            tab.editor_view.grab_focus();
            tab.popup_context_menu(Some((x, y)));
        });
        tab.editor_view.add_controller(right_click);

        let submenu_shortcuts = gtk::EventControllerKey::new();
        submenu_shortcuts.set_name(Some("based-format-menu-shortcut"));
        submenu_shortcuts.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        let weak_tab = Rc::downgrade(tab);
        submenu_shortcuts.connect_key_pressed(move |_, key, _, state| {
            use gtk::gdk::{Key, ModifierType};
            let mods = state & gtk::accelerator_get_default_mod_mask();
            if mods == ModifierType::CONTROL_MASK && matches!(key, Key::Delete | Key::KP_Delete) {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                    && this.window.visible_dialog().is_none()
                    && tab.editor_view.is_focus()
                    && !tab.diff_active()
                    && !tab.markdown_active()
                    && tab.can_clear_process_output()
                {
                    if tab.editor_buffer.char_count() > 0 {
                        tab.set_editor_text("");
                        this.update_status_for(&tab);
                    }
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
            if mods != ModifierType::ALT_MASK {
                return glib::Propagation::Proceed;
            }
            if key == Key::BackSpace {
                let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                    return glib::Propagation::Proceed;
                };
                if this.window.visible_dialog().is_some()
                    || !tab.editor_view.is_focus()
                    || tab.diff_active()
                    || tab.markdown_active()
                    || tab.flags.read_only.get()
                {
                    return glib::Propagation::Proceed;
                }
                this.update_context_menu_actions();
                if !this
                    .lookup_simple_action("trim-trailing-whitespace")
                    .is_some_and(|a| a.is_enabled())
                {
                    return glib::Propagation::Proceed;
                }
                this.trim_trailing_whitespace();
                return glib::Propagation::Stop;
            }
            enum SubmenuTarget {
                Insert,
                Format,
                Trim,
                ChangeCase,
                Wrap,
                Sort,
            }
            let target = match key {
                Key::i | Key::I | Key::Insert | Key::KP_Insert => SubmenuTarget::Insert,
                Key::f | Key::F => SubmenuTarget::Format,
                Key::Delete | Key::KP_Delete => SubmenuTarget::Trim,
                Key::c | Key::C => SubmenuTarget::ChangeCase,
                Key::Return | Key::KP_Enter | Key::ISO_Enter => SubmenuTarget::Wrap,
                Key::s | Key::S => SubmenuTarget::Sort,
                _ => return glib::Propagation::Proceed,
            };
            let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            if this.window.visible_dialog().is_some()
                || !tab.editor_view.is_focus()
                || tab.diff_active()
                || tab.markdown_active()
                || tab.flags.read_only.get()
            {
                return glib::Propagation::Proceed;
            }
            match target {
                SubmenuTarget::Insert => {
                    this.clear_alt_held_ui();
                    tab.popup_insert_menu();
                }
                SubmenuTarget::Format => {
                    this.clear_alt_held_ui();
                    tab.popup_format_menu();
                }
                SubmenuTarget::Trim => {
                    this.update_context_menu_actions();
                    if !this
                        .lookup_simple_action("trim-whitespace-menu")
                        .is_some_and(|a| a.is_enabled())
                    {
                        return glib::Propagation::Proceed;
                    }
                    this.clear_alt_held_ui();
                    let popover = tab.ensure_trim_menu().clone();
                    tab.popup_editor_submenu(&popover);
                }
                SubmenuTarget::ChangeCase => {
                    this.update_context_menu_actions();
                    if !this
                        .lookup_simple_action("change-case-menu")
                        .is_some_and(|a| a.is_enabled())
                    {
                        return glib::Propagation::Proceed;
                    }
                    this.clear_alt_held_ui();
                    let popover = tab.ensure_change_case_menu().clone();
                    tab.popup_editor_submenu(&popover);
                }
                SubmenuTarget::Wrap => {
                    this.update_context_menu_actions();
                    if !this
                        .lookup_simple_action("wrap-lines-menu")
                        .is_some_and(|a| a.is_enabled())
                    {
                        return glib::Propagation::Proceed;
                    }
                    this.clear_alt_held_ui();
                    let popover = tab.ensure_wrap_menu().popover.clone();
                    tab.popup_editor_submenu(&popover);
                }
                SubmenuTarget::Sort => {
                    this.update_context_menu_actions();
                    if !this
                        .lookup_simple_action("sort-menu")
                        .is_some_and(|a| a.is_enabled())
                    {
                        return glib::Propagation::Proceed;
                    }
                    this.clear_alt_held_ui();
                    let popover = tab.ensure_sort_menu().clone();
                    tab.popup_editor_submenu(&popover);
                }
            }
            glib::Propagation::Stop
        });
        tab.editor_view.add_controller(submenu_shortcuts);
    }

    /// Restore previous (or active content) focus when `popover` closes,
    /// unless the action that closed it has its own focus target.
    pub(super) fn connect_popover_focus(
        this: &Rc<Self>,
        popover: &gtk::Popover,
        action_chosen: Rc<Cell<bool>>,
    ) {
        crate::ui::install_popover_menu_key_dismiss(popover);
        let shown = action_chosen.clone();
        popover.connect_show(move |_| shown.set(false));
        let weak = Rc::downgrade(this);
        let chosen = action_chosen;
        popover.connect_closed(move |popover| {
            let weak = weak.clone();
            let chosen = chosen.clone();
            let pop_weak = popover.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(this) = weak.upgrade()
                    && (!chosen.get() || this.active_tab().search_bar.is_search_mode())
                {
                    let closing = pop_weak.upgrade();
                    this.restore_previous_focus_ignoring(closing.as_ref());
                }
            });
        });
    }

    fn focus_restore_allowed(&self, ignoring: Option<&gtk::Popover>) -> bool {
        if !self.window.is_visible() || self.window.visible_dialog().is_some() {
            return false;
        }
        // Do not reach past a separate modal window (e.g. a file chooser).
        if gtk::Window::list_toplevels()
            .iter()
            .filter_map(|widget| widget.downcast_ref::<gtk::Window>())
            .any(|window| {
                window.is_visible()
                    && window.is_modal()
                    && window.transient_for().as_ref()
                        == Some(self.window.upcast_ref::<gtk::Window>())
            })
        {
            return false;
        }
        // A newly opened popover owns focus, even if its initial keyboard
        // placement has not run yet. Hidden/dismissed popovers do not block us.
        let ignoring_widget = ignoring.map(|p| p.upcast_ref::<gtk::Widget>());
        let mut widgets = vec![self.window.clone().upcast::<gtk::Widget>()];
        while let Some(widget) = widgets.pop() {
            if widget.is::<gtk::Popover>()
                && widget.is_visible()
                && !widget.has_css_class(READ_ONLY_WARNING_CLASS)
                && ignoring_widget != Some(&widget)
            {
                return false;
            }
            let mut child = widget.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                widgets.push(widget);
            }
        }
        true
    }

    /// Return focus to the last work area (Folder Sidebar tree or active
    /// Find/Replace field) if still mapped; otherwise fall back to the active
    /// tab's primary content widget (Diff pane, Find bar, or editor).
    fn restore_previous_focus_ignoring(&self, ignoring: Option<&gtk::Popover>) {
        if !self.focus_restore_allowed(ignoring) {
            return;
        }
        if let Some(widget) = self.last_focus.upgrade()
            && widget.is_visible()
            && widget.is_mapped()
            && widget.is_sensitive()
            && widget.is_focusable()
        {
            let in_sidebar_tree = self.explorer.root.is_visible()
                && self.explorer.root.is_mapped()
                && self.explorer.is_tree_widget(&widget);
            let in_active_search = self.try_active_tab().is_some_and(|tab| {
                !tab.diff_active()
                    && tab.search_bar.is_search_mode()
                    && (&widget == tab.search_bar.upcast_ref::<gtk::Widget>()
                        || widget.is_ancestor(&tab.search_bar))
            });
            let in_active_diff_view = self.try_active_tab().is_some_and(|tab| {
                let diff = if tab.diff_active() {
                    tab.diff_page()
                } else if tab.compare_review_active() {
                    tab.compare
                        .borrow()
                        .as_ref()
                        .and_then(|compare| compare.diff_page.borrow().clone())
                } else {
                    None
                };
                diff.is_some_and(|diff| {
                    diff.views()
                        .into_iter()
                        .any(|view| &widget == view.upcast_ref::<gtk::Widget>())
                })
            });
            if (in_sidebar_tree || in_active_search || in_active_diff_view) && widget.grab_focus() {
                return;
            }
        }
        self.restore_content_focus_ignoring(ignoring);
    }

    pub(super) fn restore_content_focus(&self) {
        self.restore_content_focus_ignoring(None);
    }

    fn restore_content_focus_ignoring(&self, ignoring: Option<&gtk::Popover>) {
        if !self.focus_restore_allowed(ignoring) {
            return;
        }
        let Some(tab) = self.try_active_tab() else {
            return;
        };
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window)
            .filter(|w| w.is_mapped() && w.ancestor(gtk::Popover::static_type()).is_none());
        let within = |widget: &gtk::Widget| {
            focus
                .as_ref()
                .is_some_and(|focus| focus == widget || focus.is_ancestor(widget))
        };
        if let Some(compare) = tab.compare.borrow().clone() {
            if compare.review_active() {
                if let Some(diff) = compare.diff_page.borrow().clone()
                    && !within(diff.root.upcast_ref())
                {
                    diff.focus_active_view();
                }
            } else if compare.summary_active() {
                if let Some(page) = compare.summary_page.borrow().clone()
                    && !within(page.root.upcast_ref())
                {
                    page.root.grab_focus();
                }
            } else if let Some(page) = compare.folder_page.borrow().clone()
                && !within(page.root.upcast_ref())
            {
                page.focus_list();
            }
        } else if tab.diff_active() {
            if let Some(diff) = tab.diff_page()
                && !within(diff.root.upcast_ref())
            {
                diff.focus_active_view();
            }
        } else if tab.markdown_active() {
            if let Some(md) = tab.markdown_page()
                && !within(md.root.upcast_ref())
            {
                if md.is_search_open() {
                    md.search_entry().grab_focus();
                } else {
                    md.view.grab_focus();
                }
            }
        } else if tab.process_log_active() {
            if let Some(log) = tab.process_log_view()
                && !within(log.scroller.upcast_ref())
            {
                log.view.grab_focus();
            }
        } else if tab.search_bar.is_search_mode() {
            if !within(tab.search_bar.upcast_ref()) {
                tab.search_entry.grab_focus();
            }
        } else {
            tab.editor_view.grab_focus();
        }
    }

    /// True when `widget` lives inside a primary keyboard work area (Folder
    /// Sidebar tree, active editor, Find/Replace bar, Diff Mode, Markdown
    /// Preview, or Folder Compare view) and not inside a popover.
    fn is_work_area_widget(&self, widget: &gtk::Widget) -> bool {
        let mut current = Some(widget.clone());
        while let Some(w) = current {
            if w.is::<gtk::Popover>() {
                return false;
            }
            current = w.parent();
        }
        if self.explorer.is_tree_widget(widget) {
            return true;
        }
        self.try_active_tab().is_some_and(|tab| {
            let within =
                |container: &gtk::Widget| widget == container || widget.is_ancestor(container);
            within(tab.editor_view.upcast_ref())
                || within(tab.search_bar.upcast_ref())
                || tab
                    .process_log_view()
                    .is_some_and(|log| within(log.scroller.upcast_ref()))
                || tab
                    .diff_page()
                    .is_some_and(|diff| within(diff.root.upcast_ref()))
                || tab.compare.borrow().as_ref().is_some_and(|compare| {
                    compare
                        .diff_page
                        .borrow()
                        .as_ref()
                        .is_some_and(|diff| within(diff.root.upcast_ref()))
                        || compare
                            .summary_page
                            .borrow()
                            .as_ref()
                            .is_some_and(|page| within(page.root.upcast_ref()))
                        || compare
                            .folder_page
                            .borrow()
                            .as_ref()
                            .is_some_and(|page| within(page.root.upcast_ref()))
                })
                || tab
                    .markdown_page()
                    .is_some_and(|md| within(md.root.upcast_ref()))
        })
    }
}
