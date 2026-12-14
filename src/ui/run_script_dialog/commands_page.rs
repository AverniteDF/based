//! Commands page of the unified **Run Command or Script** dialog.
//!
//! Manages persistent shell commands (`$XDG_DATA_HOME/based/commands`),
//! status-bar pinning, sandbox selection, and launching/stopping live
//! streaming process tabs.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::core::command_state::{
    CommandConfig, CommandOutput, CommandState, CommandStateStore, validate_command_name,
};
use crate::core::scripts::{self, SandboxDefault};
use crate::ui::display_path;
use crate::ui::toast::{self, ToastKind};

const SANDBOX_RO: u32 = 0;
const SANDBOX_WRITABLE: u32 = 1;
const SANDBOX_NONE: u32 = 2;

const OUTPUT_DOCUMENT_TAB: u32 = 0;
const OUTPUT_NONE: u32 = 1;

pub(crate) struct CommandCallbacks {
    pub(crate) is_running: Rc<dyn Fn(&str) -> bool>,
    pub(crate) on_run: Rc<dyn Fn(CommandConfig, Option<PathBuf>, bool)>,
    pub(crate) on_stop: Rc<dyn Fn(&str)>,
    pub(crate) on_pins_changed: Rc<dyn Fn()>,
}

pub(super) struct CommandsPage {
    pub(super) root: gtk::Box,
    pub(super) new_button: gtk::Button,
    state: Rc<CommandsPageState>,
}

struct CommandsPageState {
    dialog: adw::Dialog,
    toasts: adw::ToastOverlay,
    sidebar_list: gtk::ListBox,
    sidebar_labels: RefCell<Vec<(String, gtk::Label)>>,
    name_entry: gtk::Entry,
    command_view: gtk::TextView,
    command_buffer: gtk::TextBuffer,
    workdir_entry: gtk::Entry,
    workdir_browse: gtk::Button,
    workdir_clear: gtk::Button,
    output_dropdown: gtk::DropDown,
    sandbox_dropdown: gtk::DropDown,
    writable_dir_button: gtk::Button,
    save_button: gtk::Button,
    delete_button: gtk::Button,
    run_button: gtk::Button,
    bwrap_ok: bool,
    sidebar_root: Option<PathBuf>,
    current_dir: Option<PathBuf>,
    store: CommandStateStore,
    saved: RefCell<CommandState>,
    /// Currently loaded saved command name (`None` when drafting a new command).
    loaded_name: RefCell<Option<String>>,
    /// Draft writable folder for the current form.
    draft_writable_dir: RefCell<Option<PathBuf>>,
    /// Two-click delete arming state for the footer Delete button.
    delete_armed: Cell<bool>,
    rebuilding: Cell<bool>,
    callbacks: CommandCallbacks,
}

impl CommandsPage {
    pub(super) fn new(
        dialog: &adw::Dialog,
        toasts: &adw::ToastOverlay,
        current_dir: Option<PathBuf>,
        sidebar_root: Option<PathBuf>,
        initial_command: Option<String>,
        callbacks: CommandCallbacks,
    ) -> Self {
        Self::new_with_store(
            dialog,
            toasts,
            CommandStateStore::default(),
            current_dir,
            sidebar_root,
            initial_command,
            callbacks,
        )
    }

    pub(super) fn new_with_store(
        dialog: &adw::Dialog,
        toasts: &adw::ToastOverlay,
        store: CommandStateStore,
        current_dir: Option<PathBuf>,
        sidebar_root: Option<PathBuf>,
        initial_command: Option<String>,
        callbacks: CommandCallbacks,
    ) -> Self {
        let saved = store.load();
        let bwrap_ok = scripts::bwrap_available();

        let new_button = gtk::Button::with_label("New");
        new_button.add_css_class("based-browse-button");

        let sidebar_list = gtk::ListBox::new();
        sidebar_list.set_selection_mode(gtk::SelectionMode::Single);
        sidebar_list.add_css_class("navigation-sidebar");
        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .width_request(230)
            .child(&sidebar_list)
            .build();

        let left_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        left_pane.set_width_request(230);
        left_pane.set_hexpand(false);
        left_pane.set_vexpand(true);
        left_pane.append(&sidebar_scroll);

        // Right pane form
        let form_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
        form_box.set_margin_top(16);
        form_box.set_margin_bottom(16);
        form_box.set_margin_start(18);
        form_box.set_margin_end(18);
        form_box.set_hexpand(true);

        let name_col = gtk::Box::new(gtk::Orientation::Vertical, 12);
        name_col.set_hexpand(true);
        let name_label = field_label("Name");
        let name_entry = gtk::Entry::new();
        name_entry.set_placeholder_text(Some("e.g. Dev Server"));
        name_entry.set_hexpand(true);
        name_col.append(&name_label);
        name_col.append(&name_entry);

        let output_col = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let output_label = field_label("Output");
        let output_dropdown = gtk::DropDown::from_strings(&["Document Tab", "None"]);
        let output_factory = gtk::SignalListItemFactory::new();
        output_factory.connect_setup(|_, obj| {
            if let Some(item) = obj.downcast_ref::<gtk::ListItem>() {
                let label = gtk::Label::new(None);
                label.set_xalign(0.0);
                label.set_width_chars(12);
                item.set_child(Some(&label));
            }
        });
        output_factory.connect_bind(|_, obj| {
            if let Some(item) = obj.downcast_ref::<gtk::ListItem>()
                && let Some(string_obj) = item.item().and_downcast::<gtk::StringObject>()
                && let Some(label) = item.child().and_downcast::<gtk::Label>()
            {
                label.set_text(&string_obj.string());
            }
        });
        output_dropdown.set_factory(Some(&output_factory));
        crate::ui::disable_scroll_wheel(&output_dropdown);
        output_col.append(&output_label);
        output_col.append(&output_dropdown);

        let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top_row.append(&name_col);
        top_row.append(&output_col);
        form_box.append(&top_row);

        let cmd_label = field_label("Command");
        let command_buffer = gtk::TextBuffer::new(None);
        let command_view = gtk::TextView::with_buffer(&command_buffer);
        command_view.set_monospace(true);
        command_view.set_wrap_mode(gtk::WrapMode::WordChar);
        command_view.set_top_margin(8);
        command_view.set_bottom_margin(8);
        command_view.set_left_margin(8);
        command_view.set_right_margin(8);
        let cmd_scroll = gtk::ScrolledWindow::builder()
            .min_content_height(140)
            .vexpand(true)
            .hexpand(true)
            .child(&command_view)
            .build();
        cmd_scroll.add_css_class("frame");
        form_box.append(&cmd_label);
        form_box.append(&cmd_scroll);

        let workdir_label = field_label("Working Directory");
        let workdir_entry = gtk::Entry::new();
        workdir_entry.set_placeholder_text(Some("Active folder (default)"));
        workdir_entry.set_hexpand(true);
        let workdir_browse = gtk::Button::with_label("Browse…");
        let workdir_clear = gtk::Button::with_label("Clear");
        workdir_clear.add_css_class("flat");
        workdir_clear.set_visible(false);
        let workdir_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        workdir_row.append(&workdir_entry);
        workdir_row.append(&workdir_clear);
        workdir_row.append(&workdir_browse);
        form_box.append(&workdir_label);
        form_box.append(&workdir_row);

        let form_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .child(&form_box)
            .build();

        let split = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        split.set_vexpand(true);
        split.append(&left_pane);
        split.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        split.append(&form_scroll);

        // Footer
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        footer.add_css_class("script-footer");

        let save_button = gtk::Button::with_label("Save");
        let delete_button = gtk::Button::with_label("Delete");
        delete_button.add_css_class("flat");
        delete_button.set_visible(false);
        footer.append(&save_button);
        footer.append(&delete_button);

        if !bwrap_ok {
            let bwrap_hint = gtk::Label::new(Some("Bubblewrap sandboxing is unavailable"));
            bwrap_hint.add_css_class("caption");
            bwrap_hint.add_css_class("dim-label");
            footer.append(&bwrap_hint);
        }

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        footer.append(&spacer);

        let sandbox_dropdown = gtk::DropDown::from_strings(&[
            "Read-Only Sandbox",
            "Allow Writing to Folder…",
            "No Sandbox",
        ]);
        if !bwrap_ok {
            sandbox_dropdown.set_selected(SANDBOX_NONE);
            sandbox_dropdown.set_sensitive(false);
        }

        let writable_dir_button = gtk::Button::with_label("Choose folder…");
        writable_dir_button.set_visible(false);

        let run_button = gtk::Button::with_label("Run");
        run_button.add_css_class("suggested-action");

        footer.append(&sandbox_dropdown);
        footer.append(&writable_dir_button);
        footer.append(&run_button);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_vexpand(true);
        root.append(&split);
        root.append(&footer);

        let initial_writable = saved.writable_dir.clone();
        let state = Rc::new(CommandsPageState {
            dialog: dialog.clone(),
            toasts: toasts.clone(),
            sidebar_list,
            sidebar_labels: RefCell::new(Vec::new()),
            name_entry,
            command_view,
            command_buffer,
            workdir_entry,
            workdir_browse,
            workdir_clear,
            output_dropdown,
            sandbox_dropdown,
            writable_dir_button,
            save_button,
            delete_button,
            run_button,
            bwrap_ok,
            sidebar_root,
            current_dir,
            store,
            saved: RefCell::new(saved),
            loaded_name: RefCell::new(None),
            draft_writable_dir: RefCell::new(initial_writable),
            delete_armed: Cell::new(false),
            rebuilding: Cell::new(false),
            callbacks,
        });

        state.wire_signals(&new_button);
        state.rebuild_sidebar();

        let target = initial_command
            .or_else(|| state.saved.borrow().selected_command.clone())
            .filter(|name| state.saved.borrow().commands.contains_key(name))
            .or_else(|| state.saved.borrow().commands.keys().next().cloned());
        if let Some(name) = target {
            state.select_command(&name);
        } else {
            state.start_new_command();
        }

        Self {
            root,
            new_button,
            state,
        }
    }

    pub(super) fn focus_initial(&self) {
        if self.state.loaded_name.borrow().is_none() {
            self.state.name_entry.grab_focus();
        } else {
            self.state.command_view.grab_focus();
        }
        if let Some(win) = self.root.root().and_downcast::<gtk::Window>() {
            win.set_focus_visible(true);
        }
    }

    pub(super) fn select_command(&self, name: &str) {
        self.state.select_command(name);
    }

    pub(super) fn handle_ctrl_s(&self) -> bool {
        self.state.save_current();
        true
    }

    pub(super) fn refresh_running_state(&self) {
        self.state.refresh_running_state();
    }

    #[cfg(test)]
    pub(super) fn sidebar_label_for_test(&self, name: &str) -> Option<String> {
        self.state
            .sidebar_labels
            .borrow()
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, label)| label.text().to_string())
    }

    #[cfg(test)]
    pub(super) fn run_button_for_test(&self) -> gtk::Button {
        self.state.run_button.clone()
    }
}

impl CommandsPageState {
    fn wire_signals(self: &Rc<Self>, new_button: &gtk::Button) {
        {
            let this = Rc::downgrade(self);
            new_button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.start_new_command();
                    this.name_entry.grab_focus();
                    if let Some(win) = this.name_entry.root().and_downcast::<gtk::Window>() {
                        win.set_focus_visible(true);
                    }
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.output_dropdown.connect_selected_notify(move |_| {
                if let Some(this) = this.upgrade() {
                    this.sync_buttons();
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.sidebar_list.connect_row_selected(move |_, row| {
                let Some(this) = this.upgrade() else {
                    return;
                };
                if this.rebuilding.get() {
                    return;
                }
                if let Some(row) = row {
                    let name = row.widget_name().to_string();
                    if !name.is_empty() {
                        this.load_command_into_form(&name);
                    }
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.name_entry.connect_changed(move |_| {
                if let Some(this) = this.upgrade() {
                    this.disarm_delete();
                    this.sync_buttons();
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.command_buffer.connect_changed(move |_| {
                if let Some(this) = this.upgrade() {
                    this.disarm_delete();
                    this.sync_buttons();
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.workdir_entry.connect_changed(move |entry| {
                if let Some(this) = this.upgrade() {
                    this.workdir_clear.set_visible(!entry.text().is_empty());
                    this.disarm_delete();
                    this.sync_buttons();
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.workdir_clear.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.workdir_entry.set_text("");
                    this.workdir_entry.grab_focus();
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.workdir_browse.connect_clicked(move |_| {
                let Some(this) = this.upgrade() else {
                    return;
                };
                let initial = this
                    .form_working_dir()
                    .or_else(|| this.sidebar_root.clone())
                    .or_else(|| this.current_dir.clone());
                let req = crate::ui::file_chooser_dialog::ChooserRequest::select_folder(
                    "Choose Working Directory",
                )
                .initial_folder(initial);
                let weak = Rc::downgrade(&this);
                crate::ui::file_chooser_dialog::choose_folder(&this.dialog, req, move |folder| {
                    if let (Some(this), Some(folder)) = (weak.upgrade(), folder) {
                        this.workdir_entry.set_text(&folder.display().to_string());
                    }
                });
            });
        }
        {
            let this = Rc::downgrade(self);
            self.sandbox_dropdown.connect_selected_notify(move |_| {
                if let Some(this) = this.upgrade() {
                    this.disarm_delete();
                    this.sync_sandbox_controls();
                    this.sync_buttons();
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.writable_dir_button.connect_clicked(move |_| {
                let Some(this) = this.upgrade() else {
                    return;
                };
                let initial = this
                    .draft_writable_dir
                    .borrow()
                    .clone()
                    .or_else(|| this.sidebar_root.clone())
                    .or_else(|| this.current_dir.clone());
                let req = crate::ui::file_chooser_dialog::ChooserRequest::select_folder(
                    "Allow Writing to Folder",
                )
                .initial_folder(initial);
                let weak = Rc::downgrade(&this);
                crate::ui::file_chooser_dialog::choose_folder(&this.dialog, req, move |folder| {
                    if let (Some(this), Some(folder)) = (weak.upgrade(), folder) {
                        *this.draft_writable_dir.borrow_mut() = Some(folder.clone());
                        this.saved.borrow_mut().writable_dir = Some(folder);
                        let _ = this.store.save(&this.saved.borrow());
                        this.sync_sandbox_controls();
                        this.sync_buttons();
                    }
                });
            });
        }
        {
            let this = Rc::downgrade(self);
            self.save_button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.save_current();
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.delete_button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.click_delete();
                }
            });
        }
        {
            let this = Rc::downgrade(self);
            self.run_button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.click_run_or_stop();
                }
            });
        }

        // Ctrl+Return inside Command view launches immediately; Up/Down at the
        // first/last visual line escapes to adjacent controls.
        {
            let this = Rc::downgrade(self);
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            keys.connect_key_pressed(move |_, key, _, state| {
                let Some(this) = this.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if state.contains(gdk::ModifierType::CONTROL_MASK)
                    && matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                {
                    this.click_run_or_stop();
                    return glib::Propagation::Stop;
                }
                if !state.intersects(
                    gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SHIFT_MASK,
                ) && matches!(key, gdk::Key::Up | gdk::Key::Down)
                    && !this.command_buffer.has_selection()
                {
                    let iter = this
                        .command_buffer
                        .iter_at_mark(&this.command_buffer.get_insert());
                    let at_edge = if key == gdk::Key::Up {
                        iter.line() == 0
                    } else {
                        iter.line() + 1 >= this.command_buffer.line_count()
                    };
                    if at_edge {
                        let target: &gtk::Widget = if key == gdk::Key::Up {
                            this.name_entry.upcast_ref()
                        } else {
                            this.workdir_entry.upcast_ref()
                        };
                        target.grab_focus();
                        if let Some(win) = target.root().and_downcast::<gtk::Window>() {
                            win.set_focus_visible(true);
                        }
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            self.command_view.add_controller(keys);
        }
    }

    fn rebuild_sidebar(self: &Rc<Self>) {
        self.rebuilding.set(true);
        self.sidebar_labels.borrow_mut().clear();
        while let Some(child) = self.sidebar_list.first_child() {
            self.sidebar_list.remove(&child);
        }

        let state = self.saved.borrow();
        let names: Vec<String> = state.commands.keys().cloned().collect();
        let pinned_flags: Vec<bool> = names.iter().map(|n| state.is_pinned(n)).collect();
        drop(state);

        let selected_name = self.loaded_name.borrow().clone();
        for (name, pinned) in names.into_iter().zip(pinned_flags) {
            let running = (self.callbacks.is_running)(&name);
            let row = gtk::ListBoxRow::new();
            row.set_widget_name(&name);

            let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            hbox.set_margin_top(4);
            hbox.set_margin_bottom(4);
            hbox.set_margin_start(6);
            hbox.set_margin_end(4);

            let title = if running {
                format!("▶ {name}")
            } else {
                name.clone()
            };
            let label = gtk::Label::new(Some(&title));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            hbox.append(&label);
            self.sidebar_labels.borrow_mut().push((name.clone(), label));

            let pin_btn = gtk::Button::from_icon_name("view-pin-symbolic");
            pin_btn.add_css_class("flat");
            pin_btn.add_css_class("circular");
            pin_btn.set_valign(gtk::Align::Center);
            if pinned {
                pin_btn.add_css_class("accent");
            } else {
                pin_btn.set_opacity(0.45);
            }
            {
                let weak = Rc::downgrade(self);
                let cmd_name = name.clone();
                pin_btn.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        let next_pin = {
                            let mut saved = this.saved.borrow_mut();
                            let next = !saved.is_pinned(&cmd_name);
                            saved.set_pinned(&cmd_name, next);
                            let _ = this.store.save(&saved);
                            next
                        };
                        (this.callbacks.on_pins_changed)();
                        this.rebuild_sidebar();
                        let msg = if next_pin {
                            format!("Pinned “{cmd_name}” to status bar")
                        } else {
                            format!("Unpinned “{cmd_name}”")
                        };
                        this.toasts.add_toast(toast::new(ToastKind::Info, &msg));
                    }
                });
            }
            hbox.append(&pin_btn);
            row.set_child(Some(&hbox));
            self.sidebar_list.append(&row);

            if selected_name.as_deref() == Some(name.as_str()) {
                self.sidebar_list.select_row(Some(&row));
            }
        }
        self.rebuilding.set(false);
    }

    fn select_command(self: &Rc<Self>, name: &str) {
        self.load_command_into_form(name);
        self.rebuilding.set(true);
        let mut child = self.sidebar_list.first_child();
        while let Some(widget) = child {
            if let Ok(row) = widget.clone().downcast::<gtk::ListBoxRow>()
                && row.widget_name() == name
            {
                self.sidebar_list.select_row(Some(&row));
                break;
            }
            child = widget.next_sibling();
        }
        self.rebuilding.set(false);
    }

    fn start_new_command(&self) {
        self.rebuilding.set(true);
        self.sidebar_list.unselect_all();
        self.rebuilding.set(false);
        *self.loaded_name.borrow_mut() = None;
        self.name_entry.set_text("");
        self.command_buffer.set_text("");
        self.workdir_entry.set_text("");
        self.workdir_clear.set_visible(false);
        self.set_output_dropdown(CommandOutput::DocumentTab);
        let fallback_writable = self.saved.borrow().writable_dir.clone();
        *self.draft_writable_dir.borrow_mut() = fallback_writable;
        self.set_sandbox_dropdown(if self.bwrap_ok {
            SandboxDefault::ReadOnly
        } else {
            SandboxDefault::None
        });
        self.disarm_delete();
        self.sync_sandbox_controls();
        self.sync_buttons();
    }

    fn load_command_into_form(&self, name: &str) {
        let cfg = self.saved.borrow().commands.get(name).cloned();
        let Some(cfg) = cfg else {
            return;
        };
        *self.loaded_name.borrow_mut() = Some(cfg.name.clone());
        {
            let mut saved = self.saved.borrow_mut();
            saved.selected_command = Some(cfg.name.clone());
            let _ = self.store.save(&saved);
        }
        self.name_entry.set_text(&cfg.name);
        self.command_buffer.set_text(&cfg.command);
        let workdir = cfg
            .working_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.workdir_entry.set_text(&workdir);
        self.workdir_clear.set_visible(!workdir.is_empty());
        self.set_output_dropdown(cfg.output);
        let fallback_writable = self.saved.borrow().writable_dir.clone();
        *self.draft_writable_dir.borrow_mut() = cfg.writable_dir.or(fallback_writable);
        self.set_sandbox_dropdown(if self.bwrap_ok {
            cfg.sandbox
        } else {
            SandboxDefault::None
        });
        self.disarm_delete();
        self.sync_sandbox_controls();
        self.sync_buttons();
    }

    fn set_output_dropdown(&self, output: CommandOutput) {
        let idx = match output {
            CommandOutput::DocumentTab => OUTPUT_DOCUMENT_TAB,
            CommandOutput::None => OUTPUT_NONE,
        };
        self.output_dropdown.set_selected(idx);
    }

    fn current_output(&self) -> CommandOutput {
        match self.output_dropdown.selected() {
            OUTPUT_NONE => CommandOutput::None,
            _ => CommandOutput::DocumentTab,
        }
    }

    fn set_sandbox_dropdown(&self, mode: SandboxDefault) {
        let idx = match mode {
            SandboxDefault::ReadOnly => SANDBOX_RO,
            SandboxDefault::WritableDir => SANDBOX_WRITABLE,
            SandboxDefault::None => SANDBOX_NONE,
        };
        self.sandbox_dropdown.set_selected(idx);
    }

    fn current_sandbox(&self) -> SandboxDefault {
        if !self.bwrap_ok {
            return SandboxDefault::None;
        }
        match self.sandbox_dropdown.selected() {
            SANDBOX_RO => SandboxDefault::ReadOnly,
            SANDBOX_WRITABLE => SandboxDefault::WritableDir,
            _ => SandboxDefault::None,
        }
    }

    fn sync_sandbox_controls(&self) {
        let show_writable = self.bwrap_ok && self.current_sandbox() == SandboxDefault::WritableDir;
        self.writable_dir_button.set_visible(show_writable);
        let home = glib::home_dir();
        let label = self
            .draft_writable_dir
            .borrow()
            .as_deref()
            .map(|dir| display_path(dir, &home))
            .unwrap_or_else(|| "Choose folder…".to_string());
        self.writable_dir_button.set_label(&label);
    }

    fn form_command_text(&self) -> String {
        let start = self.command_buffer.start_iter();
        let end = self.command_buffer.end_iter();
        self.command_buffer.text(&start, &end, true).to_string()
    }

    fn form_working_dir(&self) -> Option<PathBuf> {
        let raw = self.workdir_entry.text();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed == "~" {
            return Some(glib::home_dir());
        }
        if let Some(rest) = trimmed.strip_prefix("~/") {
            return Some(glib::home_dir().join(rest));
        }
        Some(PathBuf::from(trimmed))
    }

    fn build_form_config(&self) -> CommandConfig {
        let name = self.name_entry.text().trim().to_string();
        let sandbox = self.current_sandbox();
        let writable_dir = (sandbox == SandboxDefault::WritableDir)
            .then(|| self.draft_writable_dir.borrow().clone())
            .flatten();
        let mut cfg = CommandConfig {
            name,
            command: self.form_command_text(),
            working_dir: self.form_working_dir(),
            sandbox,
            writable_dir,
            output: self.current_output(),
            trusted: false,
            trusted_hash: None,
        };
        // Preserve trust only if this matches the currently saved trusted definition.
        if let Some(loaded) = self.loaded_name.borrow().as_deref()
            && let Some(existing) = self.saved.borrow().commands.get(loaded)
            && existing.is_trusted_unsandboxed()
        {
            cfg.trusted = existing.trusted;
            cfg.trusted_hash = existing.trusted_hash.clone();
            if !cfg.is_trusted_unsandboxed() {
                cfg.clear_trust();
            }
        }
        cfg
    }

    fn form_matches_saved(&self) -> bool {
        let Some(loaded) = self.loaded_name.borrow().clone() else {
            return false;
        };
        let saved = self.saved.borrow();
        let Some(existing) = saved.commands.get(&loaded) else {
            return false;
        };
        let draft = self.build_form_config();
        existing.name == draft.name
            && existing.command == draft.command
            && existing.working_dir == draft.working_dir
            && existing.sandbox == draft.sandbox
            && existing.writable_dir == draft.writable_dir
            && existing.output == draft.output
    }

    fn refresh_running_state(&self) {
        for (name, label) in self.sidebar_labels.borrow().iter() {
            let running = (self.callbacks.is_running)(name);
            let title = if running {
                format!("▶ {name}")
            } else {
                name.clone()
            };
            if label.text().as_str() != title {
                label.set_text(&title);
            }
        }
        self.sync_buttons();
    }

    fn sync_buttons(&self) {
        let loaded = self.loaded_name.borrow().clone();
        let has_cmd = !self.form_command_text().trim().is_empty();
        let has_name = !self.name_entry.text().trim().is_empty();
        let running = loaded
            .as_deref()
            .is_some_and(|name| (self.callbacks.is_running)(name));

        self.delete_button.set_visible(loaded.is_some());
        self.save_button
            .set_sensitive(has_name && has_cmd && !self.form_matches_saved());

        if running {
            self.run_button.set_label("Stop");
            self.run_button.remove_css_class("suggested-action");
            self.run_button.add_css_class("destructive-action");
            self.run_button.set_sensitive(true);
        } else {
            self.run_button.set_label("Run");
            self.run_button.remove_css_class("destructive-action");
            self.run_button.add_css_class("suggested-action");
            self.run_button.set_sensitive(has_cmd);
        }
    }

    fn disarm_delete(&self) {
        if self.delete_armed.replace(false) {
            self.delete_button.set_label("Delete");
            self.delete_button.remove_css_class("destructive-action");
            self.delete_button.add_css_class("flat");
        }
    }

    fn click_delete(self: &Rc<Self>) {
        let Some(name) = self.loaded_name.borrow().clone() else {
            return;
        };
        if !self.delete_armed.get() {
            self.delete_armed.set(true);
            self.delete_button.set_label("Confirm Delete");
            self.delete_button.remove_css_class("flat");
            self.delete_button.add_css_class("destructive-action");
            return;
        }
        self.disarm_delete();
        {
            let mut saved = self.saved.borrow_mut();
            saved.delete(&name);
            let _ = self.store.save(&saved);
        }
        (self.callbacks.on_pins_changed)();
        self.rebuild_sidebar();
        let next = self.saved.borrow().commands.keys().next().cloned();
        if let Some(next_name) = next {
            self.select_command(&next_name);
        } else {
            self.start_new_command();
        }
        self.toasts
            .add_toast(toast::new(ToastKind::Info, &format!("Deleted “{name}”")));
    }

    fn save_current(self: &Rc<Self>) -> bool {
        let name = match validate_command_name(&self.name_entry.text()) {
            Ok(name) => name,
            Err(msg) => {
                self.toasts.add_toast(toast::new(ToastKind::Warning, msg));
                return false;
            }
        };
        let cmd_text = self.form_command_text();
        if cmd_text.trim().is_empty() {
            self.toasts
                .add_toast(toast::new(ToastKind::Warning, "Enter a shell command."));
            return false;
        }
        let mut cfg = self.build_form_config();
        cfg.name = name.clone();

        let previous = self.loaded_name.borrow().clone();
        {
            let mut saved = self.saved.borrow_mut();
            if let Some(ref old) = previous
                && old != &name
                && let Err(msg) = saved.rename(old, &name)
            {
                self.toasts.add_toast(toast::new(ToastKind::Warning, msg));
                return false;
            }
            if let Err(msg) = saved.upsert(cfg) {
                self.toasts.add_toast(toast::new(ToastKind::Warning, msg));
                return false;
            }
            saved.selected_command = Some(name.clone());
            if let Err(err) = self.store.save(&saved) {
                self.toasts.add_toast(toast::new(
                    ToastKind::Warning,
                    &format!("Could not save command: {err}"),
                ));
                return false;
            }
        }
        *self.loaded_name.borrow_mut() = Some(name.clone());
        (self.callbacks.on_pins_changed)();
        self.rebuild_sidebar();
        self.sync_buttons();
        self.toasts
            .add_toast(toast::new(ToastKind::Success, &format!("Saved “{name}”")));
        true
    }

    fn click_run_or_stop(self: &Rc<Self>) {
        if let Some(loaded) = self.loaded_name.borrow().clone()
            && (self.callbacks.is_running)(&loaded)
        {
            (self.callbacks.on_stop)(&loaded);
            self.refresh_running_state();
            return;
        }

        let cfg = self.build_form_config();
        if cfg.command.trim().is_empty() {
            self.toasts
                .add_toast(toast::new(ToastKind::Warning, "Enter a shell command."));
            return;
        }
        let is_saved = self.loaded_name.borrow().is_some() && self.form_matches_saved();
        let fallback_writable = self.saved.borrow().writable_dir.clone();
        self.dialog.close();
        (self.callbacks.on_run)(cfg, fallback_writable, is_saved);
    }
}

fn field_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("heading");
    label
}
