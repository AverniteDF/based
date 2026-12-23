//! Menu models, shared menu actions and application-wide accelerators.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib::variant::ToVariant;
use gtk::{gio, glib};

use crate::ui::{about_dialog, app_dialog, display_path, find_in_files_dialog};

use super::scratchpad_actions::SAVE_COPY_LABEL;
use super::{AppWindow, add_action};

pub(super) fn build_main_menu_button() -> (gtk::MenuButton, gio::Menu) {
    let file = build_file_menu();
    let menu = build_main_menu(&file);
    let button = gtk::MenuButton::new();
    button.set_icon_name("open-menu-symbolic");
    button.set_menu_model(Some(&menu));
    crate::ui::install_menu_button_popover_navigation(&button, Some("based-main-menu-keys"));
    (button, file)
}

pub(super) fn build_menu_toggle_row(
    label_text: &str,
    accel_text: &str,
    active: bool,
) -> (gtk::Button, gtk::Image, gtk::Label) {
    crate::ui::build_menu_toggle_row(label_text, accel_text, active)
}

impl AppWindow {
    pub(super) fn connect_main_menu_toggles(this: &Rc<Self>, main_menu: &gtk::MenuButton) {
        let Some(popover) = main_menu
            .popover()
            .and_then(|p| p.downcast::<gtk::PopoverMenu>().ok())
        else {
            return;
        };

        let mut rows = Vec::new();
        for (custom_id, label_text, accel_text, action_name) in [
            (MAIN_WORD_WRAP_ID, "Word Wrap", "Alt+Z", "word-wrap"),
            (
                MAIN_FOLDER_SIDEBAR_ID,
                "Folder Sidebar",
                "Ctrl+B",
                "toggle-explorer",
            ),
        ] {
            let (button, check, _accel) = build_menu_toggle_row(label_text, accel_text, false);

            let weak = Rc::downgrade(this);
            let popover_weak = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = popover_weak.upgrade() {
                    popover.popdown();
                }
                if let Some(this) = weak.upgrade() {
                    gtk::prelude::ActionGroupExt::activate_action(&this.window, action_name, None);
                }
            });

            popover.add_child(&button, custom_id);
            rows.push((button, check, action_name));
        }

        let sync_rows = {
            let weak = Rc::downgrade(this);
            move || {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                for (button, check, action_name) in &rows {
                    let Some(action) = this.lookup_simple_action(action_name) else {
                        continue;
                    };
                    let active = action
                        .state()
                        .and_then(|v| v.get::<bool>())
                        .unwrap_or(false);
                    button.set_sensitive(action.is_enabled());
                    check.set_opacity(if active { 1.0 } else { 0.0 });
                }
            }
        };
        sync_rows();
        popover.connect_show(move |_| sync_rows());
    }

    pub(super) fn connect_menu_actions(this: &Rc<Self>) {
        let window = &this.window;
        add_action(window, this, "manage-app", |this| {
            let weak = Rc::downgrade(this);
            let behavior_window = weak.clone();
            let dict_window = weak.clone();
            app_dialog::present(
                &this.window,
                this.store.clone(),
                this.current_document(),
                this.persist_settings,
                this.behavior.borrow().clone(),
                this.manage_app_page.get(),
                move |settings| {
                    behavior_window
                        .upgrade()
                        .map_or(Ok(()), |window| window.apply_behavior(settings))
                },
                move |language| {
                    if let Some(window) = dict_window.upgrade() {
                        window.edit_personal_dictionary(&language);
                    }
                },
                move |page| {
                    if let Some(this) = weak.upgrade() {
                        this.manage_app_page.set(page);
                        this.invalidate_all_baseline_caches();
                        this.update_diff_button();
                    }
                },
            );
        });
        add_action(window, this, "find-in-files", |this| {
            let folder = this.default_folder();
            let query = this.short_editor_selection();
            let weak = Rc::downgrade(this);
            find_in_files_dialog::present(
                &this.window,
                folder,
                true,
                this.behavior.borrow().clone().remember_recent,
                query,
                super::dirty_open_buffers,
                move |path, jump| {
                    weak.upgrade()
                        .is_some_and(|this| this.open_search_match(path, jump))
                },
            );
        });
        add_action(window, this, "run-script", |this| {
            this.open_run_script_dialog(None);
        });
        add_action(window, this, "open-terminal", |this| {
            this.open_terminal_in(&this.default_folder());
        });
        add_action(window, this, "compare", |this| {
            this.open_compare_dialog();
        });
        add_action(window, this, "user-guide", |this| {
            this.open_reference_tab("User Guide.md", include_str!("../../../docs/guide.md"));
        });
        add_action(window, this, "about", |this| {
            about_dialog::present(&this.window)
        });
        add_action(window, this, "copy-tab-file-name", |this| {
            this.copy_tab_file_name()
        });
        add_action(window, this, "copy-tab-full-path", |this| {
            this.copy_tab_full_path()
        });
        add_action(window, this, "open-tab-folder-in-sidebar", |this| {
            this.open_tab_folder_in_sidebar()
        });
        add_action(window, this, "close-other-saved-tabs", |this| {
            this.close_other_saved_tabs()
        });
        let select_tab = gio::SimpleAction::new("select-open-tab", Some(glib::VariantTy::UINT64));
        select_tab.connect_activate(weak_handler!(this, |_, target| {
            if let Some(id) = target.and_then(glib::Variant::get::<u64>) {
                this.select_tab_from_menu(id);
            }
        }));
        window.add_action(&select_tab);
        add_action(window, this, "close-tab", |this| {
            this.request_close_active_tab()
        });
        add_action(window, this, "next-tab", |this| this.select_relative_tab(1));
        add_action(window, this, "previous-tab", |this| {
            this.select_relative_tab(-1)
        });
        let fullscreen = gio::SimpleAction::new_stateful("fullscreen", None, &false.to_variant());
        fullscreen.connect_change_state(weak_handler!(this, |action, value| {
            let Some(want) = value.and_then(glib::Variant::get::<bool>) else {
                return;
            };
            action.set_state(&want.to_variant());
            if want {
                this.window.fullscreen();
            } else {
                this.window.unfullscreen();
            }
        }));
        window.add_action(&fullscreen);
        {
            let weak = Rc::downgrade(this);
            window.connect_fullscreened_notify(move |win| {
                if let Some(this) = weak.upgrade()
                    && let Some(action) = this.lookup_simple_action("fullscreen")
                {
                    let is_fs = win.is_fullscreen();
                    if action.state().and_then(|v| v.get::<bool>()) != Some(is_fs) {
                        action.set_state(&is_fs.to_variant());
                    }
                }
            });
        }
        add_action(window, this, "quit", |this| this.request_close_window());
    }
}

fn build_file_menu() -> gio::Menu {
    let file = gio::Menu::new();
    file.append(Some("Save"), Some("win.save"));
    file.append(Some("Save As…"), Some("win.save-as"));
    file.append(Some("Rename or Move…"), Some("win.rename"));
    file.append(Some("Reload"), Some("win.reload"));
    file
}

pub(super) fn update_save_as_label(file: &gio::Menu, is_scratchpad: bool) {
    const SAVE_AS_INDEX: i32 = 1;
    let label = if is_scratchpad {
        SAVE_COPY_LABEL
    } else {
        "Save As…"
    };
    if file
        .item_attribute_value(SAVE_AS_INDEX, "label", Some(glib::VariantTy::STRING))
        .as_ref()
        .and_then(glib::Variant::str)
        != Some(label)
    {
        file.remove(SAVE_AS_INDEX);
        file.insert(SAVE_AS_INDEX, Some(label), Some("win.save-as"));
    }
}

fn build_main_menu(file: &gio::Menu) -> gio::Menu {
    let menu = gio::Menu::new();
    menu.append_section(None, file);

    let tools = gio::Menu::new();
    tools.append(Some("Find…"), Some("win.find"));
    tools.append(Some("Find in Files…"), Some("win.find-in-files"));
    tools.append(Some("Replace…"), Some("win.replace"));
    tools.append(Some("Go to Line…"), Some("win.goto-line"));
    let word_wrap = gio::MenuItem::new(Some("Word Wrap"), None);
    word_wrap.set_attribute_value("custom", Some(&MAIN_WORD_WRAP_ID.to_variant()));
    tools.append_item(&word_wrap);
    let folder_sidebar = gio::MenuItem::new(Some("Folder Sidebar"), None);
    folder_sidebar.set_attribute_value("custom", Some(&MAIN_FOLDER_SIDEBAR_ID.to_variant()));
    tools.append_item(&folder_sidebar);
    menu.append_section(None, &tools);

    let data = gio::Menu::new();
    data.append(Some("Manage App…"), Some("win.manage-app"));
    menu.append_section(None, &data);

    let scripts = gio::Menu::new();
    scripts.append(Some("Run Script…"), Some("win.run-script"));
    scripts.append(Some("Open Terminal"), Some("win.open-terminal"));
    scripts.append(Some("Compare…"), Some("win.compare"));
    menu.append_section(None, &scripts);

    let app = gio::Menu::new();
    app.append(Some("User Guide"), Some("win.user-guide"));
    app.append(Some("About Based"), Some("win.about"));
    menu.append_section(None, &app);

    menu
}

/// Context menu for a tab header in the tab bar (and the header title).
pub(super) fn build_tab_menu(
    has_path: bool,
    close_label: Option<&str>,
    show_open_folder: bool,
    show_switcher: bool,
) -> gio::Menu {
    let menu = gio::Menu::new();
    if has_path {
        let copy = gio::Menu::new();
        copy.append(Some("Copy file name"), Some("win.copy-tab-file-name"));
        copy.append(Some("Copy full path"), Some("win.copy-tab-full-path"));
        menu.append_section(None, &copy);
    }
    if let Some(label) = close_label {
        let close = gio::Menu::new();
        close.append(Some(label), Some("win.close-other-saved-tabs"));
        menu.append_section(None, &close);
    }
    if show_open_folder {
        let folder = gio::Menu::new();
        folder.append(
            Some("Open folder in sidebar"),
            Some("win.open-tab-folder-in-sidebar"),
        );
        menu.append_section(None, &folder);
    }
    if show_switcher {
        let tabs = gio::Menu::new();
        let item = gio::MenuItem::new(None, None);
        item.set_attribute_value("custom", Some(&TAB_SWITCHER_ID.to_variant()));
        tabs.append_item(&item);
        menu.append_section(None, &tabs);
    }
    menu
}

pub(super) const MAIN_WORD_WRAP_ID: &str = "main-word-wrap";
pub(super) const MAIN_FOLDER_SIDEBAR_ID: &str = "main-folder-sidebar";
pub(super) const MODE_READ_ONLY_ID: &str = crate::ui::MODE_READ_ONLY_ID;
pub(super) const MODE_MARKDOWN_ID: &str = crate::ui::MODE_MARKDOWN_ID;
pub(super) const STANDALONE_HEADER_ID: &str = crate::ui::POPOVER_MENU_HEADER_ID;
pub(super) const TAB_SWITCHER_ID: &str = "tab-switcher";
pub(super) const WRAP_MAX_WIDTH_ID: &str = "wrap-max-width";

/// The id used for the Open menu's path-entry row.
pub(super) const OPEN_LOCATION_ID: &str = "open-location";
pub(super) const SCRATCHPADS_ID: &str = "scratchpads";

/// The id used for a recent entry's custom two-line row.
pub(super) fn recent_row_id(index: usize) -> String {
    format!("recent-{index}")
}

/// The header Open button's menu: a path-entry row first, then recent paths
/// (custom two-line rows, newest first), with Scratchpads at the bottom.
pub(super) fn build_open_menu(recent: &[PathBuf]) -> gio::Menu {
    let menu = gio::Menu::new();
    let location = gio::MenuItem::new(Some("Open location"), None);
    location.set_attribute_value("custom", Some(&OPEN_LOCATION_ID.to_variant()));
    menu.append_item(&location);

    let files = gio::Menu::new();
    for (index, path) in recent.iter().enumerate() {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let target = path.to_string_lossy().into_owned();
        let item = gio::MenuItem::new(Some(name), None);
        item.set_action_and_target_value(Some("win.open-recent"), Some(&target.to_variant()));
        item.set_attribute_value("custom", Some(&recent_row_id(index).to_variant()));
        files.append_item(&item);
    }
    if !recent.is_empty() {
        menu.append_section(None, &files);
    }
    let footer = gio::Menu::new();
    let scratchpads = gio::MenuItem::new(None, None);
    scratchpads.set_attribute_value("custom", Some(&SCRATCHPADS_ID.to_variant()));
    footer.append_item(&scratchpads);
    menu.append_section(None, &footer);

    menu
}

/// The Open menu's inline path field and Browse button.
#[derive(Clone)]
pub(super) struct OpenLocationRow {
    pub root: gtk::Box,
    pub entry: gtk::Entry,
    pub browse: gtk::Button,
    error_flash: Rc<super::flash::FlashState>,
}

const OPEN_LOCATION_ERROR_CLASS: &str = "based-open-location-error";

impl OpenLocationRow {
    /// Flash the focus ring red for one second. The entry stays focused and
    /// the menu stays open so the user can correct the path in place.
    pub(super) fn flash_error(&self) {
        self.entry.add_css_class(OPEN_LOCATION_ERROR_CLASS);
        let generation = self.error_flash.begin();
        let entry = self.entry.downgrade();
        let error_flash = self.error_flash.clone();
        glib::timeout_add_local_once(Duration::from_secs(1), move || {
            if error_flash.end(generation)
                && let Some(entry) = entry.upgrade()
            {
                entry.remove_css_class(OPEN_LOCATION_ERROR_CLASS);
            }
        });
    }

    /// Drop a stale error ring when the menu is reopened.
    pub(super) fn clear_error(&self) {
        self.error_flash.cancel();
        self.entry.remove_css_class(OPEN_LOCATION_ERROR_CLASS);
    }
}

pub(super) fn build_open_location_row() -> OpenLocationRow {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);

    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some("Enter a path"));
    entry.set_width_chars(32);
    entry.set_hexpand(true);

    let browse = gtk::Button::with_label("Browse…");
    browse.add_css_class("flat");
    browse.add_css_class("based-browse-button");

    root.append(&entry);
    root.append(&browse);
    OpenLocationRow {
        root,
        entry,
        browse,
        error_flash: Rc::new(super::flash::FlashState::default()),
    }
}

/// The widgets of one custom recent entry: the clickable two-line open area
/// and its trailing hide/remove button.
#[derive(Clone)]
pub(super) struct RecentRow {
    pub root: gtk::Overlay,
    pub open: gtk::Button,
    pub trash: gtk::Button,
}

/// A custom two-line recent row: a bold file name and a smaller, dimmed
/// directory path. The directory is middle-ellipsized so a deep path cannot
/// widen the whole menu. The remove button fills the trailing edge.
pub(super) fn build_recent_row(path: &Path) -> RecentRow {
    let root = gtk::Overlay::new();
    root.add_css_class("based-overlay-row");
    root.set_hexpand(true);

    let open = gtk::Button::new();
    open.add_css_class("flat");
    open.set_halign(gtk::Align::Fill);
    open.set_hexpand(true);

    let home = glib::home_dir();
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let directory = path
        .parent()
        .map(|parent| display_directory(parent, &home))
        .unwrap_or_default();

    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.set_hexpand(true);
    // Reserve room for the overlaid circular hide button so text never runs
    // underneath it.
    content.set_margin_end(30);

    let name_label = gtk::Label::new(Some(&name));
    name_label.set_xalign(0.0);
    name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    name_label.set_max_width_chars(48);
    let attributes = gtk::pango::AttrList::new();
    attributes.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
    name_label.set_attributes(Some(&attributes));

    let directory_label = gtk::Label::new(Some(&directory));
    directory_label.set_xalign(0.0);
    directory_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    directory_label.set_max_width_chars(56);
    directory_label.add_css_class("caption");
    directory_label.add_css_class("dim-label");

    content.append(&name_label);
    content.append(&directory_label);
    open.set_child(Some(&content));
    open.set_has_tooltip(true);
    {
        let name_ref = name_label.clone();
        let dir_ref = directory_label.clone();
        let full_path = path.display().to_string();
        open.connect_query_tooltip(move |_, _, _, _, tooltip| {
            if name_ref.layout().is_ellipsized() || dir_ref.layout().is_ellipsized() {
                tooltip.set_text(Some(&full_path));
                true
            } else {
                false
            }
        });
    }

    let trash = gtk::Button::from_icon_name("window-close-symbolic");
    trash.add_css_class("flat");
    trash.add_css_class("circular");
    trash.set_halign(gtk::Align::End);
    trash.set_valign(gtk::Align::Center);
    trash.set_margin_end(4);
    trash.set_focus_on_click(false);

    root.set_child(Some(&open));
    root.add_overlay(&trash);
    RecentRow { root, open, trash }
}

/// A directory label always ends with `/`, without doubling the root separator.
pub(super) fn display_directory(path: &Path, home: &Path) -> String {
    let mut text = display_path(path, home);
    if !text.ends_with('/') {
        text.push('/');
    }
    text
}

/// The editor context menu's inline Max Width row: a non-focusable `Max Width`
/// label beside a focusable, non-selectable numeric button (`[ 80 ]`).
#[derive(Clone)]
pub(super) struct WrapWidthRow {
    pub root: gtk::Box,
    pub value_button: gtk::Button,
    value_label: gtk::Label,
    width: Rc<Cell<u32>>,
    typing_fresh: Rc<Cell<bool>>,
}

impl WrapWidthRow {
    pub(super) fn width(&self) -> u32 {
        self.width.get()
    }

    pub(super) fn set_width(&self, value: u32) {
        let clamped = value.clamp(
            crate::core::wrap::MIN_MAX_WIDTH,
            crate::core::wrap::MAX_MAX_WIDTH,
        );
        self.width.set(clamped);
        self.typing_fresh.set(true);
        self.value_label.set_text(&clamped.to_string());
    }

    pub(super) fn step(&self, delta: i32) {
        let next = (self.width.get() as i32).saturating_add(delta).clamp(
            crate::core::wrap::MIN_MAX_WIDTH as i32,
            crate::core::wrap::MAX_MAX_WIDTH as i32,
        ) as u32;
        self.set_width(next);
    }
}

pub(super) fn build_wrap_width_row(initial_width: u32) -> WrapWidthRow {
    let label = gtk::Label::new(Some("Max Width"));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_selectable(false);
    label.set_focusable(false);

    let value_label = gtk::Label::new(Some(&initial_width.to_string()));
    value_label.set_width_chars(4);
    value_label.set_xalign(1.0);
    value_label.set_selectable(false);
    value_label.set_focusable(false);

    let value_button = gtk::Button::new();
    value_button.set_child(Some(&value_label));
    value_button.set_valign(gtk::Align::Center);
    value_button.add_css_class("based-wrap-width-value");

    let root = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    root.add_css_class("based-wrap-width-row");
    root.append(&label);
    root.append(&value_button);

    let row = WrapWidthRow {
        root,
        value_button,
        value_label,
        width: Rc::new(Cell::new(initial_width)),
        typing_fresh: Rc::new(Cell::new(true)),
    };
    row.set_width(initial_width);

    {
        let typing_fresh = row.typing_fresh.clone();
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(move |_| typing_fresh.set(true));
        row.value_button.add_controller(focus);
    }
    {
        let row_ref = row.clone();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            use gtk::gdk::Key;
            if modifiers.intersects(
                gtk::gdk::ModifierType::CONTROL_MASK
                    | gtk::gdk::ModifierType::ALT_MASK
                    | gtk::gdk::ModifierType::SUPER_MASK,
            ) {
                return glib::Propagation::Proceed;
            }
            match key {
                Key::plus | Key::KP_Add | Key::equal => {
                    row_ref.step(1);
                    glib::Propagation::Stop
                }
                Key::minus | Key::KP_Subtract => {
                    row_ref.step(-1);
                    glib::Propagation::Stop
                }
                Key::BackSpace => {
                    let cur = row_ref.width();
                    let next = (cur / 10).max(crate::core::wrap::MIN_MAX_WIDTH);
                    row_ref.set_width(next);
                    row_ref.typing_fresh.set(false);
                    glib::Propagation::Stop
                }
                _ => {
                    if let Some(digit) = key.to_unicode().and_then(|c| c.to_digit(10)) {
                        let cur = row_ref.width();
                        let next = if row_ref.typing_fresh.get() {
                            if digit == 0 {
                                return glib::Propagation::Stop;
                            }
                            digit
                        } else {
                            cur.saturating_mul(10).saturating_add(digit)
                        };
                        if next <= crate::core::wrap::MAX_MAX_WIDTH {
                            row_ref.set_width(next);
                            row_ref.typing_fresh.set(false);
                        }
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
            }
        });
        row.value_button.add_controller(keys);
    }

    row
}

/// The EOL conversion choices for the status-bar popover.
pub(super) fn build_eol_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    menu.append(Some("Windows (CRLF)"), Some("win.convert-eol-crlf"));
    menu.append(Some("Unix (LF)"), Some("win.convert-eol-lf"));
    menu
}

/// Document controls in the status-bar mode popover: custom **Read Only**
/// and **Markdown Preview** toggle rows (trailing checkmarks with
/// `Alt+R` / `Alt+P` hints), added by the status bar as custom children.
/// The status bar shows or hides each row to match the tab's state.
pub(super) fn build_mode_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let read_only = gio::MenuItem::new(None, None);
    read_only.set_attribute_value("custom", Some(&MODE_READ_ONLY_ID.to_variant()));
    menu.append_item(&read_only);
    let markdown = gio::MenuItem::new(None, None);
    markdown.set_attribute_value("custom", Some(&MODE_MARKDOWN_ID.to_variant()));
    menu.append_item(&markdown);
    menu
}

/// Wrap a standalone shortcut-opened menu's items below a custom caption
/// header section (see `crate::ui::wrap_menu_with_header`).
pub(super) fn build_standalone_menu(items: &gio::Menu) -> gio::Menu {
    crate::ui::wrap_menu_with_header(items)
}

/// Build the left-aligned, non-interactive all-caps caption header label for a
/// standalone shortcut menu.
pub(super) fn build_standalone_header(title: &str) -> gtk::Label {
    crate::ui::popover_header_label(title)
}

/// Standalone **Spelling** menu header with an `F12` hint pill beside the title.
pub(super) fn build_standalone_spelling_header() -> gtk::Box {
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    header.add_css_class("based-standalone-spelling-header");
    header.set_halign(gtk::Align::Center);
    header.set_valign(gtk::Align::Center);
    let title = crate::ui::popover_header_label("Spelling");
    title.set_margin_start(0);
    title.set_margin_end(0);
    let pill = gtk::Label::new(Some("F12"));
    pill.add_css_class("based-submenu-hint-pill");
    pill.set_valign(gtk::Align::Center);
    header.append(&title);
    header.append(&pill);
    header
}

pub(super) const SPELLING_WORD_ID: &str = "spelling-word";

/// Row at the top of the standalone **Spelling** popover containing the
/// non-interactive, dimmed current word on the left and a compact undimmed
/// **`+`** button on the right to add it to the personal dictionary.
pub(super) fn build_spelling_word_row(word: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.add_css_class("based-spelling-word-row");
    row.set_hexpand(true);

    let label = gtk::Label::new(Some(word));
    label.add_css_class("based-spelling-current-word");
    label.set_halign(gtk::Align::Start);
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.set_can_focus(false);
    label.set_can_target(false);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(32);

    let add_button = gtk::Button::with_label("+");
    add_button.add_css_class("flat");
    add_button.add_css_class("based-spelling-add-button");
    add_button.set_action_name(Some("win.spelling-add"));
    add_button.set_valign(gtk::Align::Fill);
    add_button.set_halign(gtk::Align::End);

    row.append(&label);
    row.append(&add_button);
    row
}

/// Standalone **Spelling** menu with a native separator below the header and
/// the current-word / **`+`** row directly above the suggestions (if any).
pub(super) fn build_spelling_menu(suggestions: &[String]) -> gio::Menu {
    let menu = gio::Menu::new();

    let header = gio::Menu::new();
    let header_item = gio::MenuItem::new(None, None);
    header_item.set_attribute_value("custom", Some(&STANDALONE_HEADER_ID.to_variant()));
    header.append_item(&header_item);
    menu.append_section(None, &header);

    let body = gio::Menu::new();
    let word_item = gio::MenuItem::new(None, None);
    word_item.set_attribute_value("custom", Some(&SPELLING_WORD_ID.to_variant()));
    body.append_item(&word_item);
    for suggestion in suggestions {
        let item = gio::MenuItem::new(Some(suggestion), None);
        item.set_action_and_target_value(
            Some("win.spelling-suggestion"),
            Some(&suggestion.to_variant()),
        );
        body.append_item(&item);
    }
    menu.append_section(None, &body);

    menu
}

/// Standalone Trim Whitespace menu without a `< Trim Whitespace` back row
/// (opened via `Alt+Del`).
pub(super) fn build_trim_whitespace_menu() -> gio::Menu {
    let trim = gio::Menu::new();
    trim.append(Some("Leading"), Some("win.trim-leading-whitespace"));
    trim.append(Some("Trailing"), Some("win.trim-trailing-whitespace"));
    trim.append(
        Some("Blank Lines (strip)"),
        Some("win.trim-blank-lines-strip"),
    );
    trim.append(
        Some("Blank Lines (remove)"),
        Some("win.trim-blank-lines-remove"),
    );
    trim
}

/// Standalone Change Case menu without a `< Change Case` back row
/// (opened via `Alt+C`).
pub(super) fn build_change_case_menu() -> gio::Menu {
    let change_case = gio::Menu::new();
    change_case.append(Some("All Upper Case"), Some("win.change-case-upper"));
    change_case.append(Some("All Lower Case"), Some("win.change-case-lower"));
    change_case.append(Some("Invert Case"), Some("win.change-case-toggle"));
    change_case.append(Some("Title Case"), Some("win.change-case-title"));
    change_case
}

/// Standalone Wrap Lines menu without a `< Wrap Lines` back row
/// (opened via `Alt+Enter`).
pub(super) fn build_wrap_lines_menu() -> gio::Menu {
    let wrap_lines = gio::Menu::new();
    let max_width = gio::MenuItem::new(Some("Max Width"), None);
    max_width.set_attribute_value("custom", Some(&WRAP_MAX_WIDTH_ID.to_variant()));
    wrap_lines.append_item(&max_width);
    wrap_lines.append(Some("Unwrap"), Some("win.unwrap-lines"));
    wrap_lines
}

/// Standalone Sort menu without a `< Sort` back row (opened via `Alt+S`).
pub(super) fn build_sort_menu() -> gio::Menu {
    let ascending = gio::Menu::new();
    ascending.append(Some("Case-Insensitive"), Some("win.sort-ascending"));
    ascending.append(
        Some("Case-Sensitive"),
        Some("win.sort-case-sensitive-ascending"),
    );
    ascending.append(Some("Natural"), Some("win.sort-natural-ascending"));

    let descending = gio::Menu::new();
    descending.append(Some("Case-Insensitive"), Some("win.sort-descending"));
    descending.append(
        Some("Case-Sensitive"),
        Some("win.sort-case-sensitive-descending"),
    );
    descending.append(Some("Natural"), Some("win.sort-natural-descending"));

    let order = gio::Menu::new();
    order.append_submenu(Some("Ascending"), &ascending);
    order.append_submenu(Some("Descending"), &descending);

    let transform = gio::Menu::new();
    transform.append(Some("Reverse Order"), Some("win.sort-reverse"));
    transform.append(
        Some("Remove Duplicates"),
        Some("win.sort-remove-duplicates"),
    );

    let sort = gio::Menu::new();
    sort.append_section(None, &order);
    sort.append_section(None, &transform);
    sort
}

/// Standalone Format menu containing the five formatting submenus without a
/// top-level `< Format` back row (opened via `Alt+F`).
///
/// When `multiline_selection` is true, **Edit Indentation** also lists the
/// single-space and step-indent commands with their keyboard hints.
pub(super) fn build_format_menu(multiline_selection: bool) -> gio::Menu {
    let append_with_accel = |menu: &gio::Menu, label: &str, action: &str, accel: &str| {
        let item = gio::MenuItem::new(Some(label), Some(action));
        item.set_attribute_value("accel", Some(&accel.to_variant()));
        menu.append_item(&item);
    };

    let indentation = gio::Menu::new();
    if multiline_selection {
        append_with_accel(&indentation, "Add Space", "win.indent-add-space", "space");
        append_with_accel(
            &indentation,
            "Remove Space",
            "win.indent-remove-space",
            "<Shift>space",
        );
        append_with_accel(
            &indentation,
            "Increase",
            "win.indent-increase-include-empty",
            "Tab",
        );
        append_with_accel(
            &indentation,
            "Decrease",
            "win.indent-decrease-no-flattening",
            "<Shift>Tab",
        );
    }
    indentation.append(Some("Double"), Some("win.indent-double"));
    indentation.append(Some("Halve"), Some("win.indent-halve"));

    let trim = build_trim_whitespace_menu();
    let change_case = build_change_case_menu();
    let wrap_lines = build_wrap_lines_menu();
    let sort = build_sort_menu();

    let format = gio::Menu::new();
    format.append_submenu(Some("Edit Indentation"), &indentation);
    let trim_item = gio::MenuItem::new_submenu(Some("Trim Whitespace"), &trim);
    trim_item.set_action_and_target_value(Some("win.trim-whitespace-menu"), None);
    format.append_item(&trim_item);
    let change_case_item = gio::MenuItem::new_submenu(Some("Change Case"), &change_case);
    change_case_item.set_action_and_target_value(Some("win.change-case-menu"), None);
    format.append_item(&change_case_item);
    let wrap_lines_item = gio::MenuItem::new_submenu(Some("Wrap Lines"), &wrap_lines);
    wrap_lines_item.set_action_and_target_value(Some("win.wrap-lines-menu"), None);
    format.append_item(&wrap_lines_item);
    let sort_item = gio::MenuItem::new_submenu(Some("Sort"), &sort);
    sort_item.set_action_and_target_value(Some("win.sort-menu"), None);
    format.append_item(&sort_item);
    format
}

/// Standalone Insert menu containing the five insert actions without a
/// top-level `< Insert` back row (opened via `Alt+I`).
pub(super) fn build_insert_menu() -> gio::Menu {
    let insert = gio::Menu::new();
    let emoji = gio::MenuItem::new(Some("Emoji"), Some("ctx.insert-emoji"));
    emoji.set_attribute_value("accel", Some(&"<Control>period".to_variant()));
    insert.append_item(&emoji);
    insert.append(Some("Symbol…"), Some("win.insert-symbol"));
    insert.append(Some("File Path…"), Some("win.insert-path"));
    insert.append(Some("Folder Path…"), Some("win.insert-folder-path"));
    insert.append(Some("Text from File…"), Some("win.insert-file"));
    insert
}

/// Append shortcut hint pills beside submenu titles on `< Insert`, `< Format`,
/// `< Trim Whitespace`, `< Change Case`, `< Wrap Lines`, `< Sort`, and
/// `< Spelling` back rows.
pub(super) fn decorate_context_submenu_headers(popover: &gtk::PopoverMenu) {
    fn walk(widget: &gtk::Widget) {
        if widget.css_name() == "modelbutton"
            && widget.has_css_class("title")
            && widget.find_property("text").is_some()
            && widget.find_property("accel").is_some()
        {
            let hint = match widget.property::<Option<String>>("text").as_deref() {
                Some("Insert") => Some(("<Alt>i", "Alt+I")),
                Some("Format") => Some(("<Alt>f", "Alt+F")),
                Some("Trim Whitespace") => Some(("<Alt>Delete", "Alt+Del")),
                Some("Change Case") => Some(("<Alt>c", "Alt+C")),
                Some("Wrap Lines") => Some(("<Alt>Return", "Alt+Enter")),
                Some("Sort") => Some(("<Alt>s", "Alt+S")),
                Some("Spelling") => Some(("F12", "F12")),
                _ => None,
            };
            if let Some((accel, display)) = hint {
                if widget.property::<Option<String>>("accel").as_deref() != Some(accel) {
                    widget.set_property("accel", accel);
                }
                let mut child = widget.first_child();
                while let Some(next) = child {
                    child = next.next_sibling();
                    match next.css_name().as_str() {
                        "box" => {}
                        "label" => {
                            next.set_hexpand(true);
                            next.set_halign(gtk::Align::End);
                            next.set_margin_end(0);
                        }
                        "accelerator" => {
                            if let Some(label) = next.downcast_ref::<gtk::Label>() {
                                label.set_text(display);
                            }
                            next.add_css_class("based-submenu-hint-pill");
                            next.set_hexpand(true);
                            next.set_halign(gtk::Align::Start);
                            next.set_valign(gtk::Align::Center);
                            next.set_margin_start(0);
                        }
                        _ => {
                            next.set_visible(false);
                        }
                    }
                }
                return;
            }
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            walk(&next);
        }
    }

    if let Some(child) = popover.child() {
        walk(&child);
    }
}

/// Full right-click context menu for the editor view.
///
/// When `multiline_selection` is true, **Edit Indentation** also lists the
/// single-space and step-indent commands with their keyboard hints.
pub(super) fn build_context_menu(multiline_selection: bool) -> gio::Menu {
    build_context_menu_with_spelling(multiline_selection, &[])
}

/// The editor context menu with an optional trailing **Spelling** submenu
/// listing the suggestions for the selected word.
pub(super) fn build_context_menu_with_spelling(
    multiline_selection: bool,
    spelling_suggestions: &[String],
) -> gio::Menu {
    let append_with_accel = |menu: &gio::Menu, label: &str, action: &str, accel: &str| {
        let item = gio::MenuItem::new(Some(label), Some(action));
        item.set_attribute_value("accel", Some(&accel.to_variant()));
        menu.append_item(&item);
    };

    let history = gio::Menu::new();
    append_with_accel(&history, "Undo", "ctx.undo", "<Control>z");
    append_with_accel(&history, "Redo", "ctx.redo", "<Control><Shift>z");

    let clipboard = gio::Menu::new();
    append_with_accel(&clipboard, "Cut", "ctx.cut", "<Control>x");
    append_with_accel(&clipboard, "Copy", "ctx.copy", "<Control>c");
    append_with_accel(&clipboard, "Paste", "ctx.paste", "<Control>v");
    append_with_accel(&clipboard, "Delete", "ctx.delete", "Delete");

    let selection = gio::Menu::new();
    append_with_accel(&selection, "Select All", "ctx.select-all", "<Control>a");

    let insert = build_insert_menu();
    let format = build_format_menu(multiline_selection);

    let tools = gio::Menu::new();
    let insert_item = gio::MenuItem::new_submenu(Some("Insert"), &insert);
    insert_item.set_action_and_target_value(Some("win.insert-menu"), None);
    tools.append_item(&insert_item);
    let format_item = gio::MenuItem::new_submenu(Some("Format"), &format);
    format_item.set_action_and_target_value(Some("win.format-menu"), None);
    tools.append_item(&format_item);

    let menu = gio::Menu::new();
    menu.append_section(None, &history);
    menu.append_section(None, &clipboard);
    menu.append_section(None, &selection);
    menu.append_section(None, &tools);
    if !spelling_suggestions.is_empty() {
        let spelling_section = gio::Menu::new();
        let spelling = gio::Menu::new();
        for suggestion in spelling_suggestions {
            let item = gio::MenuItem::new(Some(suggestion), None);
            item.set_action_and_target_value(
                Some("win.spelling-suggestion"),
                Some(&suggestion.to_variant()),
            );
            spelling.append_item(&item);
        }
        spelling_section.append_submenu(Some("Spelling"), &spelling);
        menu.append_section(None, &spelling_section);
    }
    menu
}

pub(super) fn install_accels(app: &adw::Application) {
    app.set_accels_for_action("win.new", &["<Ctrl>n"]);
    app.set_accels_for_action("win.open", &["<Ctrl>o"]);
    app.set_accels_for_action("win.open-menu", &["<Alt>o"]);
    app.set_accels_for_action("win.open-folder", &["<Ctrl><Shift>o"]);
    app.set_accels_for_action("win.toggle-explorer", &["<Ctrl>b"]);
    app.set_accels_for_action("win.folder-menu", &["<Alt>b"]);
    app.set_accels_for_action("win.parent-folder", &["<Control><Alt>Up"]);
    app.set_accels_for_action("win.recent-folders-dialog", &["<Ctrl><Alt>b"]);
    app.set_accels_for_action("win.save", &["<Ctrl>s"]);
    app.set_accels_for_action("win.save-as", &["<Ctrl><Shift>s"]);
    app.set_accels_for_action("win.rename", &["F2"]);
    app.set_accels_for_action("win.reload", &["<Ctrl>r"]);
    app.set_accels_for_action("win.enter-diff", &["F5"]);
    app.set_accels_for_action("win.manage-app", &["<Ctrl>comma"]);
    app.set_accels_for_action("win.run-script", &["F9"]);
    app.set_accels_for_action("win.open-terminal", &["<Ctrl>t"]);
    app.set_accels_for_action("win.compare", &["<Ctrl><Alt>c"]);
    app.set_accels_for_action("win.find", &["<Ctrl>f"]);
    app.set_accels_for_action("win.find-in-files", &["<Ctrl><Shift>f"]);
    app.set_accels_for_action("win.find-next", &["F3"]);
    app.set_accels_for_action("win.find-previous", &["<Shift>F3"]);
    // F12 / Shift+F12 / Ctrl+F12 are handled in editing.rs (`based-spelling-keys`)
    // to avoid GTK 4.18's ShortcutController matching `F12` on `Ctrl+F12`.
    app.set_accels_for_action("win.replace", &["<Ctrl>h"]);
    app.set_accels_for_action("win.goto-line", &["<Ctrl>g", "<Ctrl>l"]);
    app.set_accels_for_action("win.insert-symbol", &["<Alt>period"]);
    app.set_accels_for_action("win.indent-double", &["<Control>bracketright"]);
    app.set_accels_for_action("win.indent-halve", &["<Control>bracketleft"]);
    app.set_accels_for_action("win.word-wrap", &["<Alt>z", "<Alt>w"]);
    app.set_accels_for_action("win.read-only", &["<Alt>r"]);
    app.set_accels_for_action("win.markdown-preview", &["<Alt>p", "<Ctrl><Shift>m"]);
    app.set_accels_for_action("win.fullscreen", &["F11"]);
    app.set_accels_for_action("win.close-tab", &["<Ctrl>w"]);
    app.set_accels_for_action("win.next-tab", &["<Ctrl>Page_Down", "<Ctrl>Tab"]);
    app.set_accels_for_action(
        "win.previous-tab",
        &[
            "<Ctrl>Page_Up",
            "<Ctrl><Shift>Tab",
            "<Ctrl><Shift>ISO_Left_Tab",
        ],
    );
    app.set_accels_for_action("win.nav-back", &["<Alt>Page_Up"]);
    app.set_accels_for_action("win.nav-forward", &["<Alt>Page_Down"]);
    app.set_accels_for_action("win.user-guide", &["F1"]);
    app.set_accels_for_action("win.quit", &["<Ctrl>q"]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_menu_spelling_submenu_lists_suggestions_last() {
        let menu = build_context_menu_with_spelling(false, &["the".to_string(), "tee".to_string()]);
        assert_eq!(menu.n_items(), 5);
        let spelling_section = menu.item_link(4, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(spelling_section.n_items(), 1);
        let label = spelling_section
            .item_attribute_value(0, gio::MENU_ATTRIBUTE_LABEL, None)
            .and_then(|value| value.get::<String>());
        assert_eq!(label.as_deref(), Some("Spelling"));
        let submenu = spelling_section
            .item_link(0, gio::MENU_LINK_SUBMENU)
            .unwrap();
        assert_eq!(submenu.n_items(), 2);
        for (index, suggestion) in ["the", "tee"].iter().enumerate() {
            let index = index as i32;
            let label = submenu
                .item_attribute_value(index, gio::MENU_ATTRIBUTE_LABEL, None)
                .and_then(|value| value.get::<String>());
            assert_eq!(label.as_deref(), Some(*suggestion));
            let action = submenu
                .item_attribute_value(index, gio::MENU_ATTRIBUTE_ACTION, None)
                .and_then(|value| value.get::<String>());
            assert_eq!(action.as_deref(), Some("win.spelling-suggestion"));
            let target = submenu
                .item_attribute_value(index, gio::MENU_ATTRIBUTE_TARGET, None)
                .and_then(|value| value.get::<String>());
            assert_eq!(target.as_deref(), Some(*suggestion));
        }
        // The existing sections stay in place above Spelling; without
        // suggestions the menu keeps its four-section layout.
        let history = menu.item_link(0, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(history.n_items(), 2);
        assert_eq!(build_context_menu(false).n_items(), 4);
    }

    #[test]
    fn context_menu_orders_insert_edit_and_trim_actions() {
        let attribute = |menu: &gio::MenuModel, index: i32, name: &str| {
            menu.item_attribute_value(index, name, None)
                .and_then(|value| value.get::<String>())
        };

        let menu = build_context_menu(false);
        assert_eq!(menu.n_items(), 4);

        let history = menu.item_link(0, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(history.n_items(), 2);
        assert_eq!(
            attribute(&history, 0, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("ctx.undo")
        );
        assert_eq!(
            attribute(&history, 0, "accel").as_deref(),
            Some("<Control>z")
        );
        assert_eq!(
            attribute(&history, 1, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("ctx.redo")
        );
        assert_eq!(
            attribute(&history, 1, "accel").as_deref(),
            Some("<Control><Shift>z")
        );

        let clipboard = menu.item_link(1, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(clipboard.n_items(), 4);
        for (index, (label, action)) in [
            ("Cut", "ctx.cut"),
            ("Copy", "ctx.copy"),
            ("Paste", "ctx.paste"),
            ("Delete", "ctx.delete"),
        ]
        .iter()
        .enumerate()
        {
            let index = index as i32;
            assert_eq!(
                attribute(&clipboard, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                Some(*label)
            );
            assert_eq!(
                attribute(&clipboard, index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                Some(*action)
            );
        }

        let selection = menu.item_link(2, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(selection.n_items(), 1);
        assert_eq!(
            attribute(&selection, 0, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("ctx.select-all")
        );

        // The bottom section has Insert and Format (Edit Indentation, Trim Whitespace, Change Case, Wrap Lines).
        let edit_section = menu.item_link(3, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(edit_section.n_items(), 2);
        assert_eq!(
            attribute(&edit_section, 0, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Insert")
        );
        assert_eq!(
            attribute(&edit_section, 0, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.insert-menu")
        );
        let insert = edit_section.item_link(0, gio::MENU_LINK_SUBMENU).unwrap();
        assert_eq!(insert.n_items(), 5);
        for (index, (label, action)) in [
            ("Emoji", "ctx.insert-emoji"),
            ("Symbol…", "win.insert-symbol"),
            ("File Path…", "win.insert-path"),
            ("Folder Path…", "win.insert-folder-path"),
            ("Text from File…", "win.insert-file"),
        ]
        .iter()
        .enumerate()
        {
            let index = index as i32;
            assert_eq!(
                attribute(&insert, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                Some(*label)
            );
            assert_eq!(
                attribute(&insert, index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                Some(*action)
            );
        }

        assert_eq!(
            attribute(&edit_section, 1, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Format")
        );
        assert_eq!(
            attribute(&edit_section, 1, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.format-menu")
        );
        let format = edit_section.item_link(1, gio::MENU_LINK_SUBMENU).unwrap();
        assert_eq!(format.n_items(), 5);

        assert_eq!(
            attribute(&format, 0, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Edit Indentation")
        );
        let indentation = format.item_link(0, gio::MENU_LINK_SUBMENU).unwrap();

        assert_eq!(indentation.n_items(), 2);
        for (index, (label, action)) in [
            ("Double", "win.indent-double"),
            ("Halve", "win.indent-halve"),
        ]
        .iter()
        .enumerate()
        {
            let index = index as i32;
            assert_eq!(
                attribute(&indentation, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                Some(*label)
            );
            assert_eq!(
                attribute(&indentation, index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                Some(*action)
            );
        }

        // A multi-line selection reveals Add/Remove Space and Increase/Decrease with hints.
        let multiline_menu = build_context_menu(true);
        let multiline_edit = multiline_menu.item_link(3, gio::MENU_LINK_SECTION).unwrap();
        let multiline_format = multiline_edit.item_link(1, gio::MENU_LINK_SUBMENU).unwrap();
        let multiline_indent = multiline_format
            .item_link(0, gio::MENU_LINK_SUBMENU)
            .unwrap();
        assert_eq!(multiline_indent.n_items(), 6);
        for (index, (label, action, accel)) in [
            ("Add Space", "win.indent-add-space", Some("space")),
            (
                "Remove Space",
                "win.indent-remove-space",
                Some("<Shift>space"),
            ),
            ("Increase", "win.indent-increase-include-empty", Some("Tab")),
            (
                "Decrease",
                "win.indent-decrease-no-flattening",
                Some("<Shift>Tab"),
            ),
            ("Double", "win.indent-double", None),
            ("Halve", "win.indent-halve", None),
        ]
        .iter()
        .enumerate()
        {
            let index = index as i32;
            assert_eq!(
                attribute(&multiline_indent, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                Some(*label)
            );
            assert_eq!(
                attribute(&multiline_indent, index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                Some(*action)
            );
            assert_eq!(
                attribute(&multiline_indent, index, "accel").as_deref(),
                *accel
            );
        }

        assert_eq!(
            attribute(&format, 1, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Trim Whitespace")
        );
        assert_eq!(
            attribute(&format, 1, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.trim-whitespace-menu")
        );
        let trim = format.item_link(1, gio::MENU_LINK_SUBMENU).unwrap();
        assert_eq!(trim.n_items(), 4);
        for (index, (label, action)) in [
            ("Leading", "win.trim-leading-whitespace"),
            ("Trailing", "win.trim-trailing-whitespace"),
            ("Blank Lines (strip)", "win.trim-blank-lines-strip"),
            ("Blank Lines (remove)", "win.trim-blank-lines-remove"),
        ]
        .iter()
        .enumerate()
        {
            let index = index as i32;
            assert_eq!(
                attribute(&trim, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                Some(*label)
            );
            assert_eq!(
                attribute(&trim, index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                Some(*action)
            );
        }

        assert_eq!(
            attribute(&format, 2, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Change Case")
        );
        assert_eq!(
            attribute(&format, 2, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.change-case-menu")
        );
        let change_case = format.item_link(2, gio::MENU_LINK_SUBMENU).unwrap();
        assert_eq!(change_case.n_items(), 4);
        for (index, (label, action)) in [
            ("All Upper Case", "win.change-case-upper"),
            ("All Lower Case", "win.change-case-lower"),
            ("Invert Case", "win.change-case-toggle"),
            ("Title Case", "win.change-case-title"),
        ]
        .iter()
        .enumerate()
        {
            let index = index as i32;
            assert_eq!(
                attribute(&change_case, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                Some(*label)
            );
            assert_eq!(
                attribute(&change_case, index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                Some(*action)
            );
        }

        assert_eq!(
            attribute(&format, 3, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Wrap Lines")
        );
        assert_eq!(
            attribute(&format, 3, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.wrap-lines-menu")
        );
        let wrap_lines = format.item_link(3, gio::MENU_LINK_SUBMENU).unwrap();
        assert_eq!(wrap_lines.n_items(), 2);
        assert_eq!(
            attribute(&wrap_lines, 0, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Max Width")
        );
        assert_eq!(
            attribute(&wrap_lines, 0, "custom").as_deref(),
            Some(WRAP_MAX_WIDTH_ID)
        );
        assert_eq!(
            attribute(&wrap_lines, 1, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Unwrap")
        );
        assert_eq!(
            attribute(&wrap_lines, 1, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.unwrap-lines")
        );

        assert_eq!(
            attribute(&format, 4, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Sort")
        );
        assert_eq!(
            attribute(&format, 4, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.sort-menu")
        );
        let sort = format.item_link(4, gio::MENU_LINK_SUBMENU).unwrap();
        assert_eq!(sort.n_items(), 2);
        let sort_order = sort.item_link(0, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(sort_order.n_items(), 2);
        for (index, label, items) in [
            (
                0,
                "Ascending",
                [
                    ("Case-Insensitive", "win.sort-ascending"),
                    ("Case-Sensitive", "win.sort-case-sensitive-ascending"),
                    ("Natural", "win.sort-natural-ascending"),
                ],
            ),
            (
                1,
                "Descending",
                [
                    ("Case-Insensitive", "win.sort-descending"),
                    ("Case-Sensitive", "win.sort-case-sensitive-descending"),
                    ("Natural", "win.sort-natural-descending"),
                ],
            ),
        ] {
            assert_eq!(
                attribute(&sort_order, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                Some(label)
            );
            let sub = sort_order.item_link(index, gio::MENU_LINK_SUBMENU).unwrap();
            assert_eq!(sub.n_items(), 3);
            for (sub_index, (sub_label, action)) in items.iter().enumerate() {
                let sub_index = sub_index as i32;
                assert_eq!(
                    attribute(&sub, sub_index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                    Some(*sub_label)
                );
                assert_eq!(
                    attribute(&sub, sub_index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                    Some(*action)
                );
            }
        }
        let sort_transform = sort.item_link(1, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(sort_transform.n_items(), 2);
        for (index, (label, action)) in [
            ("Reverse Order", "win.sort-reverse"),
            ("Remove Duplicates", "win.sort-remove-duplicates"),
        ]
        .iter()
        .enumerate()
        {
            let index = index as i32;
            assert_eq!(
                attribute(&sort_transform, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                Some(*label)
            );
            assert_eq!(
                attribute(&sort_transform, index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                Some(*action)
            );
        }

        let standalone_insert = build_insert_menu();
        assert_eq!(standalone_insert.n_items(), 5);
        assert_eq!(
            attribute(standalone_insert.upcast_ref(), 0, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Emoji")
        );
        assert_eq!(
            attribute(
                standalone_insert.upcast_ref(),
                0,
                gio::MENU_ATTRIBUTE_ACTION
            )
            .as_deref(),
            Some("ctx.insert-emoji")
        );
        assert_eq!(
            attribute(standalone_insert.upcast_ref(), 4, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Text from File…")
        );

        let standalone = build_format_menu(false);
        assert_eq!(standalone.n_items(), 5);
        assert_eq!(
            attribute(standalone.upcast_ref(), 0, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Edit Indentation")
        );
        assert_eq!(
            attribute(standalone.upcast_ref(), 1, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Trim Whitespace")
        );
        assert_eq!(
            attribute(standalone.upcast_ref(), 2, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Change Case")
        );
        assert_eq!(
            attribute(standalone.upcast_ref(), 3, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Wrap Lines")
        );
        assert_eq!(
            attribute(standalone.upcast_ref(), 4, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Sort")
        );
        let standalone_indent = standalone.item_link(0, gio::MENU_LINK_SUBMENU).unwrap();
        assert_eq!(standalone_indent.n_items(), 2);
        let standalone_multi = build_format_menu(true);
        let standalone_multi_indent = standalone_multi
            .item_link(0, gio::MENU_LINK_SUBMENU)
            .unwrap();
        assert_eq!(standalone_multi_indent.n_items(), 6);

        let standalone_sort = build_standalone_menu(&build_sort_menu());
        assert_eq!(standalone_sort.n_items(), 3);
        assert_eq!(
            standalone_sort
                .item_link(1, gio::MENU_LINK_SECTION)
                .unwrap()
                .n_items(),
            2
        );
        assert_eq!(
            standalone_sort
                .item_link(2, gio::MENU_LINK_SECTION)
                .unwrap()
                .n_items(),
            2
        );
    }

    #[test]
    fn app_data_entry_and_read_only_menu() {
        let action = |menu: &gio::MenuModel, index: i32| {
            menu.item_attribute_value(index, gio::MENU_ATTRIBUTE_ACTION, None)
                .and_then(|value| value.get::<String>())
        };
        let menu = build_main_menu(&build_file_menu());
        let section = menu.item_link(2, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(section.n_items(), 1);
        assert_eq!(action(&section, 0).as_deref(), Some("win.manage-app"));
        assert!(section.item_link(0, gio::MENU_LINK_SUBMENU).is_none());
        let mode = build_mode_menu();
        assert_eq!(mode.n_items(), 2);
        assert_eq!(
            mode.item_attribute_value(0, "custom", None)
                .and_then(|value| value.get::<String>())
                .as_deref(),
            Some(MODE_READ_ONLY_ID)
        );
        assert_eq!(
            mode.item_attribute_value(1, "custom", None)
                .and_then(|value| value.get::<String>())
                .as_deref(),
            Some(MODE_MARKDOWN_ID)
        );
        assert!(
            action(mode.upcast_ref::<gio::MenuModel>(), 0).is_none(),
            "the mode rows are custom toggle rows, not plain action items"
        );
        assert!(action(mode.upcast_ref::<gio::MenuModel>(), 1).is_none());
        let tools = menu.item_link(1, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(action(&tools, 1).as_deref(), Some("win.find-in-files"));
        assert_eq!(
            tools
                .item_attribute_value(tools.n_items() - 2, "custom", None)
                .and_then(|value| value.get::<String>())
                .as_deref(),
            Some(MAIN_WORD_WRAP_ID)
        );
        assert_eq!(
            tools
                .item_attribute_value(tools.n_items() - 1, "custom", None)
                .and_then(|value| value.get::<String>())
                .as_deref(),
            Some(MAIN_FOLDER_SIDEBAR_ID)
        );

        let scripts = menu.item_link(3, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(scripts.n_items(), 3);
        assert_eq!(action(&scripts, 0).as_deref(), Some("win.run-script"));
        assert_eq!(action(&scripts, 1).as_deref(), Some("win.open-terminal"));
        assert_eq!(action(&scripts, 2).as_deref(), Some("win.compare"));

        let app = menu.item_link(4, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(app.n_items(), 2);
        assert_eq!(action(&app, 0).as_deref(), Some("win.user-guide"));
        assert_eq!(action(&app, 1).as_deref(), Some("win.about"));
    }

    #[test]
    fn file_menu_offers_save_actions_and_updates_save_as_label() {
        let attribute = |menu: &gio::MenuModel, index: i32, name: &str| {
            menu.item_attribute_value(index, name, None)
                .and_then(|value| value.get::<String>())
        };
        let file_menu = build_file_menu();
        let menu = build_main_menu(&file_menu);
        let file = menu.item_link(0, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(file.n_items(), 4);
        assert_eq!(
            attribute(&file, 0, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Save")
        );
        assert_eq!(
            attribute(&file, 0, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.save")
        );
        assert_eq!(
            attribute(&file, 1, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Save As…")
        );
        assert_eq!(
            attribute(&file, 1, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.save-as")
        );
        assert_eq!(
            attribute(&file, 2, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.rename")
        );
        assert_eq!(
            attribute(&file, 3, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Reload")
        );
        assert_eq!(
            attribute(&file, 3, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
            Some("win.reload")
        );

        update_save_as_label(&file_menu, true);
        assert_eq!(
            attribute(&file, 1, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some(SAVE_COPY_LABEL)
        );
        update_save_as_label(&file_menu, false);
        assert_eq!(
            attribute(&file, 1, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
            Some("Save As…")
        );
    }

    #[test]
    fn home_paths_are_shortened_for_display_only() {
        let home = Path::new("/home/you");
        assert_eq!(
            display_path(Path::new("/home/you/notes/todo.md"), home),
            "~/notes/todo.md"
        );
        assert_eq!(display_path(home, home), "~");
        assert_eq!(
            display_path(Path::new("/home/you2/notes/todo.md"), home),
            "/home/you2/notes/todo.md"
        );
        assert_eq!(
            display_path(Path::new("/tmp/notes/todo.md"), home),
            "/tmp/notes/todo.md"
        );
    }

    #[test]
    fn directory_labels_end_with_a_slash() {
        let home = Path::new("/home/you");
        assert_eq!(
            display_directory(Path::new("/home/you/notes"), home),
            "~/notes/"
        );
        assert_eq!(display_directory(home, home), "~/");
        assert_eq!(display_directory(Path::new("/"), home), "/");
        assert_eq!(
            display_directory(Path::new("/tmp/notes"), home),
            "/tmp/notes/"
        );
    }

    #[test]
    fn open_menu_always_offers_a_path_row() {
        let attribute = |menu: &gio::MenuModel, index: i32, name: &str| {
            menu.item_attribute_value(index, name, None)
                .and_then(|value| value.get::<String>())
        };
        let empty = build_open_menu(&[]);
        assert_eq!(empty.n_items(), 2);
        let footer = empty.item_link(1, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(
            attribute(&footer, 0, "custom").as_deref(),
            Some(SCRATCHPADS_ID)
        );
        assert_eq!(
            attribute(
                empty.upcast_ref::<gio::MenuModel>(),
                0,
                gio::MENU_ATTRIBUTE_LABEL
            )
            .as_deref(),
            Some("Open location")
        );
        assert_eq!(
            attribute(empty.upcast_ref::<gio::MenuModel>(), 0, "custom").as_deref(),
            Some(OPEN_LOCATION_ID)
        );
        assert!(
            attribute(
                empty.upcast_ref::<gio::MenuModel>(),
                0,
                gio::MENU_ATTRIBUTE_ACTION
            )
            .is_none(),
            "the path row is a custom child, not a plain action item"
        );
    }

    #[test]
    fn open_menu_offers_location_and_recents() {
        let attribute = |menu: &gio::MenuModel, index: i32, name: &str| {
            menu.item_attribute_value(index, name, None)
                .and_then(|value| value.get::<String>())
        };
        let home = glib::home_dir();
        let first = home.join("notes/first.md");
        let second = home.join("notes/second.md");
        let menu = build_open_menu(&[second.clone(), first.clone()]);

        assert_eq!(
            attribute(
                menu.upcast_ref::<gio::MenuModel>(),
                0,
                gio::MENU_ATTRIBUTE_LABEL
            )
            .as_deref(),
            Some("Open location")
        );
        assert_eq!(
            attribute(menu.upcast_ref::<gio::MenuModel>(), 0, "custom").as_deref(),
            Some(OPEN_LOCATION_ID)
        );

        let files = menu.item_link(1, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(files.n_items(), 2);
        for (index, path) in [second, first].iter().enumerate() {
            let index = index as i32;
            assert_eq!(
                attribute(&files, index, gio::MENU_ATTRIBUTE_LABEL).as_deref(),
                path.file_name().and_then(|name| name.to_str())
            );
            assert_eq!(
                attribute(&files, index, gio::MENU_ATTRIBUTE_ACTION).as_deref(),
                Some("win.open-recent")
            );
            assert_eq!(
                attribute(&files, index, gio::MENU_ATTRIBUTE_TARGET).as_deref(),
                Some(path.to_string_lossy().as_ref())
            );
            let custom = recent_row_id(index as usize);
            assert_eq!(
                attribute(&files, index, "custom").as_deref(),
                Some(custom.as_str())
            );
        }

        assert_eq!(menu.n_items(), 3);
        let footer = menu.item_link(2, gio::MENU_LINK_SECTION).unwrap();
        assert_eq!(
            attribute(&footer, 0, "custom").as_deref(),
            Some(SCRATCHPADS_ID)
        );
    }

    #[test]
    fn eol_conversion_is_only_in_the_status_bar_menu() {
        let menu = build_main_menu(&build_file_menu());
        for section in 0..menu.n_items() {
            let section = menu.item_link(section, gio::MENU_LINK_SECTION).unwrap();
            for index in 0..section.n_items() {
                assert_ne!(
                    section
                        .item_attribute_value(index, gio::MENU_ATTRIBUTE_LABEL, None)
                        .and_then(|value| value.get::<String>())
                        .as_deref(),
                    Some("EOL Conversion")
                );
                assert_ne!(
                    section
                        .item_attribute_value(index, gio::MENU_ATTRIBUTE_ACTION, None)
                        .and_then(|value| value.get::<String>())
                        .as_deref(),
                    Some("win.enter-diff")
                );
            }
        }
        let eol = build_eol_menu();
        assert_eq!(eol.n_items(), 2);
        assert_eq!(
            eol.item_attribute_value(0, gio::MENU_ATTRIBUTE_ACTION, None)
                .unwrap()
                .get::<String>()
                .as_deref(),
            Some("win.convert-eol-crlf")
        );
        assert_eq!(
            eol.item_attribute_value(1, gio::MENU_ATTRIBUTE_ACTION, None)
                .unwrap()
                .get::<String>()
                .as_deref(),
            Some("win.convert-eol-lf")
        );
    }
}
