//! Display-dependent window smoke scenarios, run by one GTK test.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use adw::prelude::*;
use gtk::glib::variant::ToVariant;
use gtk::{gdk, gio};
use sourceview5::prelude::*;

use crate::core::baseline_store::{BaselineStore, LinkMode};
use crate::core::behavior::{Behavior, ScratchpadAutosave};
use crate::core::indent::IndentOperation;
use crate::core::inline::ChangeKind;
use crate::core::recent::RecentDocuments;
use crate::core::scratchpads::Scratchpad;
use crate::core::session_layout::{SessionLayout, SessionTab, TabViewState};
use crate::core::textstats::LineEnding;
use crate::ui::status_bar::{EditMode, WhitespaceFind};
use crate::ui::theme;
use crate::ui::toast::ToastKind;

use super::file_actions::save_action_label;
use super::{
    AppWindow, CREATE_LABEL, REVIEW_LABEL, SAVE_AS_LABEL, initialize, review_enabled,
    save_as_suggested, title_marker, title_markup, title_text,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub(super) fn test_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "based-ui-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn untitled_save_prompt_offers_save_as() {
    assert_eq!(save_action_label(true), "Save");
    assert_eq!(save_action_label(false), "Save As");
}

#[test]
fn window_title_puts_the_dirty_marker_first() {
    assert_eq!(title_text("notes.md", None, None, false), "notes.md");
    assert_eq!(
        title_text("notes.md", None, Some('●'), false),
        "●  notes.md"
    );
    assert_eq!(
        title_text("notes.md", Some('⇄'), None, false),
        "⇄  notes.md"
    );
    assert_eq!(
        title_text("notes.md", Some('▲'), Some('●'), false),
        "▲ ●  notes.md"
    );
    assert_eq!(title_text("Untitled", None, None, false), "Untitled");
    assert_eq!(
        title_text("notes.txt", None, None, true),
        "notes.txt (Read-Only)"
    );
    assert_eq!(
        title_text("notes.txt", None, Some('●'), true),
        "●  notes.txt (Read-Only)"
    );
}

#[test]
fn header_title_scales_the_dirty_marker_and_escapes_the_name() {
    assert_eq!(title_markup("notes.md", None, None, false), "notes.md");
    assert_eq!(
        title_markup("notes.md", None, Some('●'), false),
        "<span size=\"80%\" rise=\"1.5pt\">●</span>  notes.md"
    );
    assert_eq!(
        title_markup("notes.md", Some('⇄'), None, false),
        "⇄  notes.md"
    );
    assert_eq!(
        title_markup("notes.md", Some('▲'), Some('●'), false),
        "▲ <span size=\"80%\" rise=\"1.5pt\">●</span>  notes.md"
    );
    // The header label carries no read-only suffix: read-only/process state
    // is shown by the sibling header icon instead (the OS window title from
    // `title_text` keeps the textual suffix).
    assert_eq!(
        title_markup("a&b.md", None, Some('●'), false),
        "<span size=\"80%\" rise=\"1.5pt\">●</span>  a&amp;b.md"
    );
    assert_eq!(
        title_markup("Red Tab", None, title_marker(false, true), false),
        "<span size=\"80%\" rise=\"1.5pt\">○</span>  Red Tab"
    );
    // With the leading icon shown it follows the text symbols' spacing
    // rules: one space before a following marker, two before the name.
    assert_eq!(
        title_markup("notes.txt", None, Some('●'), true),
        " <span size=\"80%\" rise=\"1.5pt\">●</span>  notes.txt"
    );
    assert_eq!(title_markup("notes.txt", None, None, true), "  notes.txt");
    assert_eq!(
        title_markup("notes.txt", Some('⇄'), None, true),
        " ⇄  notes.txt"
    );
}

#[test]
fn review_button_is_enabled_only_for_pending_changes() {
    assert!(save_as_suggested(false));
    assert!(!save_as_suggested(true));

    assert!(review_enabled(false, false, false, false));
    assert!(review_enabled(true, false, false, false));
    assert!(review_enabled(true, true, true, false));
    assert!(!review_enabled(true, true, false, false));
    assert!(!review_enabled(true, true, true, true));
}

#[test]
#[ignore = "requires a display server"]
fn gtk_window_smoke() {
    gtk::init().unwrap();
    adw::init().unwrap();
    let theme_dir = test_dir();
    crate::ui::theme_catalog::smoke_at(&theme_dir.join("catalog"));
    let cola_dir = theme_dir.join("themes/cola-n-cream");
    std::fs::create_dir_all(&cola_dir).unwrap();
    std::fs::write(
        cola_dir.join("theme.conf"),
        include_str!("../../../examples/themes/cola-n-cream/theme.conf"),
    )
    .unwrap();
    std::fs::write(
        cola_dir.join("scheme.xml"),
        include_str!("../../../examples/themes/cola-n-cream/scheme.xml"),
    )
    .unwrap();
    theme::install_at(&theme_dir.join("themes"), None, &theme_dir.join("styles"));
    assert!(!theme::is_full_catalog_loaded());
    assert_eq!(theme::builtin(false).id, "light");
    assert!(!theme::is_full_catalog_loaded());
    let state_path = theme_dir.join("selection");
    std::fs::write(&state_path, "theme = cola-n-cream\n").unwrap();
    theme::install_at(
        &theme_dir.join("themes"),
        Some(&state_path),
        &theme_dir.join("styles"),
    );
    assert!(!theme::is_full_catalog_loaded());
    let startup_cola = theme::current();
    assert_eq!(startup_cola.id, "cola-n-cream");
    assert!(std::rc::Rc::ptr_eq(
        &startup_cola,
        &theme::by_id("cola-n-cream").unwrap()
    ));
    assert!(theme::is_full_catalog_loaded());
    std::fs::write(&state_path, "theme = removed-theme\n").unwrap();
    theme::install_at(
        &theme_dir.join("themes"),
        Some(&state_path),
        &theme_dir.join("styles"),
    );
    assert!(!theme::is_full_catalog_loaded());
    assert_eq!(theme::current().id, "dark");
    assert!(
        theme::diagnostics()
            .iter()
            .any(|d| d.contains("removed-theme"))
    );
    assert!(theme::is_full_catalog_loaded());
    assert_eq!(
        std::fs::read_to_string(&state_path).unwrap(),
        "theme = removed-theme\n"
    );
    theme::install_css();
    let app = adw::Application::builder()
        .application_id("io.github.AverniteDF.Test")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(initialize);
    app.register(None::<&gio::Cancellable>).unwrap();

    assert_eq!(
        app.accels_for_action("win.open-menu").as_slice(),
        ["<Alt>o"]
    );
    assert_eq!(
        app.accels_for_action("win.folder-menu").as_slice(),
        ["<Alt>b"]
    );
    assert_eq!(
        app.accels_for_action("win.recent-folders-dialog")
            .as_slice(),
        ["<Control><Alt>b"]
    );
    assert_eq!(
        app.accels_for_action("win.word-wrap").as_slice(),
        ["<Alt>z", "<Alt>w"]
    );
    assert_eq!(
        app.accels_for_action("win.read-only").as_slice(),
        ["<Alt>r"]
    );
    assert_eq!(
        app.accels_for_action("win.markdown-preview").as_slice(),
        ["<Alt>p", "<Shift><Control>m"]
    );
    assert_eq!(
        app.accels_for_action("win.goto-line").as_slice(),
        ["<Control>g", "<Control>l"]
    );
    assert_eq!(
        app.accels_for_action("win.close-tab").as_slice(),
        ["<Control>w"]
    );
    assert_eq!(app.accels_for_action("win.quit").as_slice(), ["<Control>q"]);
    assert_eq!(app.accels_for_action("win.new").as_slice(), ["<Control>n"]);
    assert_eq!(
        app.accels_for_action("win.reload").as_slice(),
        ["<Control>r"]
    );
    assert_eq!(
        app.accels_for_action("win.toggle-explorer").as_slice(),
        ["<Control>b"]
    );
    assert_eq!(
        app.accels_for_action("win.open-folder").as_slice(),
        ["<Shift><Control>o"]
    );
    assert_eq!(app.accels_for_action("win.enter-diff").as_slice(), ["F5"]);
    assert_eq!(app.accels_for_action("win.run-script").as_slice(), ["F9"]);
    assert_eq!(app.accels_for_action("win.fullscreen").as_slice(), ["F11"]);
    assert_eq!(app.accels_for_action("win.user-guide").as_slice(), ["F1"]);
    assert_eq!(
        app.accels_for_action("win.manage-app").as_slice(),
        ["<Control>comma"]
    );
    assert_eq!(
        app.accels_for_action("win.nav-back").as_slice(),
        ["<Alt>Page_Up"]
    );
    assert_eq!(
        app.accels_for_action("win.nav-forward").as_slice(),
        ["<Alt>Page_Down"]
    );
    assert_eq!(
        app.accels_for_action("win.parent-folder").as_slice(),
        ["<Control><Alt>Up"]
    );
    assert!(
        app.accels_for_action("win.indent-add-space").is_empty(),
        "Add Space uses Space on multi-line selections, not a global accel"
    );
    assert!(
        app.accels_for_action("win.indent-remove-space").is_empty(),
        "Remove Space uses Shift+Space on multi-line selections, not a global accel"
    );
    assert!(
        app.accels_for_action("win.indent-increase-include-empty")
            .is_empty()
    );
    assert!(
        app.accels_for_action("win.indent-decrease-no-flattening")
            .is_empty()
    );
    assert_eq!(
        app.accels_for_action("win.insert-symbol").as_slice(),
        ["<Alt>period"]
    );
    assert_eq!(
        app.accels_for_action("win.indent-double").as_slice(),
        ["<Control>bracketright"]
    );
    assert_eq!(
        app.accels_for_action("win.indent-halve").as_slice(),
        ["<Control>bracketleft"]
    );
    let dir = test_dir();
    // Baselines go to a temporary store, never the real one.
    let store = BaselineStore::at(dir.join("store"));
    type SmokeGroup = fn(&adw::Application, &Path, &BaselineStore);
    let groups: [(&str, SmokeGroup); 7] = [
        ("editor", editor_scenarios),
        ("tabs", tab_scenarios),
        ("files", file_scenarios),
        ("sidebar", sidebar_scenarios),
        ("appearance", appearance_scenarios),
        ("review", review_scenarios),
        ("dialogs", dialog_scenarios),
    ];
    let selected = std::env::var("BASED_GTK_SMOKE_GROUP").ok();
    assert!(
        selected
            .as_deref()
            .is_none_or(|selected| groups.iter().any(|(name, _)| *name == selected)),
        "unknown GTK smoke group: {selected:?}"
    );
    for (name, run) in groups {
        if selected.as_deref().is_none_or(|selected| selected == name) {
            eprintln!("GTK smoke: {name}");
            run(&app, &dir, &store);
            assert!(app.windows().is_empty(), "{name} left an open window");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
    std::fs::remove_dir_all(theme_dir).unwrap();
}

fn editor_scenarios(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    context_menu_focus_scenario(app, dir, store);
    trim_whitespace_scenario(app, store);
    gutter_selection_scenario(app, store.clone());
    editing_scenario(app, dir, store);
    literal_tabs_scenario(app, dir, store);
    read_only_warning_scenario(app, store);
    status_menu_first_open_scenario(app, store);
    review_button_follows_text_scenario(app, dir, store);
    indentation_scenario(app, dir, store);
    trailing_whitespace_scenario(app, dir, store);
    mixed_whitespace_scenario(app, store);
    whitespace_shortcut_scenario(app, dir, store);
    clipboard_scenario(app, dir, store);
    insert_symbol_scenario(app, store);
    search_replace_scenario(app, dir, store);
    plain_text_scenario(app, dir, store);
    document_state_scenario(app, dir, store);
    editor_history_scenario(app, dir, store);
    spelling_scenario(app, store);
    editor_top_right_alignment_scenario(app, store);
}

fn tab_scenarios(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    title_menu_scenario(app, dir, store);
    tab_menu_scenario(app, dir, store);
    tab_switcher_scenario(app, dir, store);
    startup_tab_bar_scroll_scenario(app, dir, store);
    tab_history_scenario(app, dir, store);
    sort_tabs_alphabetically_scenario(app, dir, store);
    quit_sequential_tabs_scenario(app, dir, store);
    quit_save_failure_scenario(app, dir, store);
    close_tab_scenario(app, dir, store);
    tab_open_and_new_scenario(app, dir, store);
    scratchpad_scenario(app, dir, store);
    behavior_session_scenario(app, dir, store);
    super::session_restore_tests::session_restore_and_shells_scenario(app, dir, store);
    recent_toggle_scenario(app, dir, store);
}

fn file_scenarios(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    file_chooser_dialog_scenario(app, dir, store);
    file_actions_scenario(app, dir, store);
    duplicate_open_scenario(app, dir, store);
    save_as_duplicate_scenario(app, dir, store);
    save_external_scenario(app, dir, store);
    recent_menu_scenario(app, dir, store);
    open_location_scenario(app, dir, store);
}

fn sidebar_scenarios(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    recent_trash_scenario(app, dir, store);
    explorer_panel_scenario(app, dir, store);
    explorer_keyboard_scenario(app, dir, store);
    explorer_context_actions_scenario(app, dir, store);
    batch_move_destination_owned_by_tab_scenario(app, dir, store);
    create_baselines_scenario(app, dir, store);
}

fn appearance_scenarios(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    theme_scenario(app, store);
    focused_line_number_color_scenario(app, dir, store);
    font_appearance_scenario(app, store);
    font_enter_applies_scenario(app, store);
    diff_line_number_width_scenario(app, dir, store);
    caret_font_size_scenario(app, dir, store);
    inspection_caret_resize_scenario(app, dir, store);
    restore_appearance_scenario(app, store);
}

fn review_scenarios(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    crate::ui::diff_page::DiffPage::incremental_review_smoke();
    crate::ui::app_dialog::baselines_tab::link_buttons_smoke(store, dir);
    crate::ui::app_dialog::baselines_tab::current_document_checkbox_smoke(store, dir);
    crate::ui::app_dialog::baselines_tab::folder_filter_and_select_all_smoke(store, dir);
    per_tab_diff_mode_scenario(app, dir, store);
    external_change_in_diff_scenario(app, dir, store);
    diff_actions_scenario(app, dir, store);
    diff_key_modifiers_scenario(app, dir, store);
    review_exit_scenario(app, dir, store);
    partial_confirm_scenario(app, dir, store);
    inspection_scenario(app, dir, store);
    inline_inspection_scenario(app, dir, store);
    whitespace_highlight_scenario(app, dir, store);
    caret_navigation_scenario(app, dir, store);
    blank_marker_scenario(app, dir, store);
    inspection_blank_marker_layer_scenario(app, dir, store);
    full_boundary_marker_scenario(app, dir, store);
    full_boundary_marker_after_accept_scenario(app, dir, store);
    full_boundary_marker_scroll_scenario(app, dir, store);
    focused_line_number_scenario(app, dir, store);
    trailing_blank_marker_scenario(app, dir, store);
    long_diff_scroll_scenario(app, dir, store);
    compare_files_scenario(app, dir, store);
    folder_compare_scenario(app, dir, store);
}

fn dialog_scenarios(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    gobject_cycles_scenario();
    transient_focus_scenario(app, store);
    manage_app_keyboard_navigation_scenario(app, dir, store);
    pinned_script_status_scenario(app, store);
    async_dialog_ownership_scenario(app, store);
    script_output_tab_scenario(app, dir, store);
    find_in_files_jump_scenario(app, dir, store);
    spelling_language_picker_scenario(app, store);
    compare_dialog_scenario(app, dir, store);
}

fn spelling_language_picker_scenario(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());
    window
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    let dialog = window.window.visible_dialog().unwrap();
    let stack = app_data_stack(&dialog);
    stack.set_visible_child_name("behavior");
    let page = stack.child_by_name("behavior").unwrap();
    wait_for(|| page.is_mapped());
    let row = widgets(&page)
        .into_iter()
        .filter_map(|widget| widget.downcast::<adw::ActionRow>().ok())
        .find(|row| row.title() == "Spell Check Language")
        .unwrap();
    let popover = widgets(row.upcast_ref())
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Popover>().ok())
        .expect("Spell Check Language popover");
    let tooltip_target = widgets(row.upcast_ref())
        .into_iter()
        .find(|widget| widget.has_css_class("suffixes") && widget.is::<gtk::Box>())
        .and_then(|suffixes| suffixes.first_child())
        .expect("tooltip suffix box");
    assert!(row.is_activatable());

    let languages = crate::ui::spelling::languages();
    let longest = languages
        .iter()
        .max_by_key(|language| language.name.chars().count())
        .expect("at least one installed dictionary");

    // Open the popover by activating the row and verify it stays open across
    // main-loop iterations.
    adw::prelude::ActionRowExt::activate(&row);
    wait_for(|| popover.is_visible() && popover.is_mapped());
    let main_context = gtk::glib::MainContext::default();
    for _ in 0..10 {
        main_context.iteration(false);
    }
    assert!(popover.is_visible());
    assert!(popover.is_mapped());
    // Outer Behavior viewport disables scroll-to-focus while the popover is open.
    let outer_viewport = row
        .ancestor(gtk::Viewport::static_type())
        .and_downcast::<gtk::Viewport>()
        .expect("Behavior tab viewport");
    assert!(!outer_viewport.is_scroll_to_focus());
    assert!(!tooltip_target.has_tooltip());

    let search = widgets(popover.upcast_ref())
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
        .expect("language filter field");
    assert_eq!(search.placeholder_text().as_deref(), Some("Filter"));
    assert!(search.primary_icon_name().is_none());
    assert!(search.secondary_icon_name().is_none());
    wait_for(|| search.is_mapped());

    assert!(!popover.has_arrow());
    assert_eq!(popover.position(), gtk::PositionType::Bottom);
    let content = popover.child().unwrap();
    // The popover can be mapped before its first allocation lands.
    wait_for(|| content.width() > 0 && content.height() > 0);
    let unfiltered_width = content.width();
    let unfiltered_height = content.height();

    let find_button = |name: &str| {
        widgets(popover.upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .find(|btn| {
                widgets(btn.upcast_ref())
                    .into_iter()
                    .filter_map(|w| w.downcast::<gtk::Label>().ok())
                    .any(|l| l.text() == name)
            })
    };

    // Derive the filter query from an installed language so this scenario works
    // in CI (which only installs hunspell-en-us) as well as richer machines.
    // Type progressively and backspace to verify the popover never grows.
    let filter_target = longest.name.clone();
    let filter_query = filter_target.to_lowercase();
    for partial in ["e", "en", "e", filter_query.as_str()] {
        search.set_text(partial);
        let main_context = gtk::glib::MainContext::default();
        for _ in 0..4 {
            main_context.iteration(false);
        }
        assert_eq!(content.width(), unfiltered_width);
        assert_eq!(content.height(), unfiltered_height);
    }
    wait_for(|| {
        let buttons: Vec<gtk::Button> = widgets(popover.upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .filter(gtk::prelude::WidgetExt::is_visible)
            .collect();
        !buttons.is_empty() && find_button(&filter_target).is_some_and(|btn| btn.is_visible())
    });
    assert_eq!(content.width(), unfiltered_width);
    assert_eq!(content.height(), unfiltered_height);

    // Down from Filter moves focus into the matching button; Up from that
    // button returns focus to Filter.
    let find_key_controller = |widget: &gtk::Widget, name: &str| -> gtk::EventControllerKey {
        let controllers = widget.observe_controllers();
        (0..controllers.n_items())
            .filter_map(|index| {
                controllers
                    .item(index)
                    .and_downcast::<gtk::EventControllerKey>()
            })
            .find(|controller| controller.name().as_deref() == Some(name))
            .unwrap_or_else(|| panic!("missing EventControllerKey {name}"))
    };
    let nav_keys = find_key_controller(&content, "based-spell-filter-nav");
    let esc_keys = find_key_controller(search.upcast_ref(), "based-spell-filter-esc");
    search.grab_focus();
    wait_for(|| {
        GtkWindowExt::focus(&window.window)
            .as_ref()
            .is_some_and(|w| {
                w == search.upcast_ref::<gtk::Widget>()
                    || w.is_ancestor(search.upcast_ref::<gtk::Widget>())
            })
    });
    let target_btn = find_button(&filter_target).unwrap();
    assert!(nav_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Down,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    wait_for(|| {
        GtkWindowExt::focus(&window.window)
            .as_ref()
            .is_some_and(|w| {
                w == target_btn.upcast_ref::<gtk::Widget>()
                    || w.is_ancestor(target_btn.upcast_ref::<gtk::Widget>())
            })
    });
    assert!(nav_keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gtk::gdk::Key::Up, &0u32, &gtk::gdk::ModifierType::empty()],
    ));
    wait_for(|| {
        GtkWindowExt::focus(&window.window)
            .as_ref()
            .is_some_and(|w| {
                w == search.upcast_ref::<gtk::Widget>()
                    || w.is_ancestor(search.upcast_ref::<gtk::Widget>())
            })
    });

    // End from the end of Filter moves focus to the last visible row;
    // Home jumps to the first visible row, then back to Filter on a second press.
    search.set_text("");
    wait_for(|| find_button("Off").is_some_and(|btn| btn.is_visible()));
    search.grab_focus();
    search.set_position(-1);
    wait_for(|| {
        GtkWindowExt::focus(&window.window)
            .as_ref()
            .is_some_and(|w| {
                w == search.upcast_ref::<gtk::Widget>()
                    || w.is_ancestor(search.upcast_ref::<gtk::Widget>())
            })
    });
    let visible_buttons = || -> Vec<gtk::Button> {
        widgets(popover.upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .filter(|btn| btn.is_visible() && btn.is_sensitive())
            .collect()
    };
    let all_btns = visible_buttons();
    let first_btn = all_btns.first().unwrap().clone();
    let last_btn = all_btns.last().unwrap().clone();
    let is_focused = |widget: &gtk::Widget| {
        GtkWindowExt::focus(&window.window)
            .as_ref()
            .is_some_and(|w| w == widget || w.is_ancestor(widget))
    };
    assert!(nav_keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gtk::gdk::Key::End, &0u32, &gtk::gdk::ModifierType::empty()],
    ));
    wait_for(|| is_focused(last_btn.upcast_ref()));
    assert!(nav_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Home,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    wait_for(|| is_focused(first_btn.upcast_ref()));
    assert!(nav_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Home,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    wait_for(|| is_focused(search.upcast_ref()));

    // Page_Down enters the list and Page_Up from row 0 returns to Filter.
    assert!(nav_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Page_Down,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    wait_for(|| {
        visible_buttons()
            .iter()
            .any(|btn| is_focused(btn.upcast_ref()))
    });
    if !is_focused(first_btn.upcast_ref()) {
        assert!(nav_keys.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::Home,
                &0u32,
                &gtk::gdk::ModifierType::empty()
            ],
        ));
        wait_for(|| is_focused(first_btn.upcast_ref()));
    }
    assert!(nav_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Page_Up,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    wait_for(|| is_focused(search.upcast_ref()));

    // Zero matches show the top-aligned placeholder while keeping width and
    // height locked to the initial opened size.
    search.set_text("zzzz-no-such-language");
    let find_empty_label = || {
        widgets(popover.upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .find(|label| label.is_visible() && label.text() == "No matching languages")
    };
    wait_for(|| find_empty_label().is_some());
    let empty_label = find_empty_label().unwrap();
    assert_eq!(empty_label.halign(), gtk::Align::Center);
    assert_eq!(empty_label.valign(), gtk::Align::Start);
    assert_eq!(content.width(), unfiltered_width);
    assert_eq!(content.height(), unfiltered_height);

    // First Esc clears the filter while keeping the popover open; second Esc
    // closes it.
    assert!(esc_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Escape,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    wait_for(|| search.text().is_empty());
    assert!(popover.is_visible());
    wait_for(|| find_button("Off").is_some_and(|btn| btn.is_visible()));
    assert_eq!(content.width(), unfiltered_width);
    assert_eq!(content.height(), unfiltered_height);

    // The popover displays the longest language name in full.
    let popup_label = widgets(find_button(&longest.name).unwrap().upcast_ref())
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Label>().ok())
        .expect("longest language label in popover");
    assert!(popup_label.max_width_chars() > 20);
    assert!(!popup_label.layout().is_ellipsized());

    // Selecting the longest language updates the row's inline label and closes
    // the popover, restoring tooltip eligibility on the suffix box.
    find_button(&longest.name).unwrap().emit_clicked();
    wait_for(|| !popover.is_visible());
    wait_for(|| tooltip_target.has_tooltip());
    assert!(outer_viewport.is_scroll_to_focus());
    let inline_label = widgets(tooltip_target.upcast_ref())
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
        .find(|label| label.is_mapped() && label.text() == longest.name.as_str())
        .expect("inline selected language label");
    assert!(inline_label.max_width_chars() > 20);
    assert!(popup_label.max_width_chars() > inline_label.max_width_chars());
    assert!(!row.has_tooltip());

    // Forcing the selected label narrower ellipsizes it and makes the tooltip
    // report the full descriptor; selecting Off clears it.
    inline_label.set_max_width_chars(5);
    wait_for(|| {
        inline_label.layout().is_ellipsized()
            && crate::ui::ellipsized_tooltip_text(&inline_label).as_deref()
                == Some(longest.name.as_str())
    });

    // Reopen and verify Esc closes immediately when the filter is empty.
    adw::prelude::ActionRowExt::activate(&row);
    wait_for(|| popover.is_visible());
    // Outer Behavior viewport disables scroll-to-focus while the popover is open.
    let outer_viewport = row
        .ancestor(gtk::Viewport::static_type())
        .and_downcast::<gtk::Viewport>()
        .expect("Behavior tab viewport");
    assert!(!outer_viewport.is_scroll_to_focus());
    assert!(!tooltip_target.has_tooltip());
    assert!(esc_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Escape,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    wait_for(|| !popover.is_visible());
    wait_for(|| tooltip_target.has_tooltip());
    assert!(outer_viewport.is_scroll_to_focus());

    // Selecting Off resets the inline label and clears ellipsized tooltip text.
    adw::prelude::ActionRowExt::activate(&row);
    wait_for(|| popover.is_visible());
    find_button("Off").unwrap().emit_clicked();
    wait_for(|| !popover.is_visible());
    wait_for(|| {
        widgets(tooltip_target.upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .any(|label| {
                label.is_mapped()
                    && label.text() == "Off"
                    && crate::ui::ellipsized_tooltip_text(&label).is_none()
            })
    });

    find_response_button(&page, "Close").unwrap().emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    window.window.destroy();
}

fn create_baselines_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use std::cell::RefCell;
    use std::fs;

    let root = dir.join("create-baselines");
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let qual_file = root.join("alpha.txt");
    let existing_file = root.join("beta.txt");
    let sub_a = sub.join("one.txt");
    let sub_b = sub.join("two.txt");
    let broken_link = root.join("broken.txt");
    fs::write(&qual_file, "alpha content\n").unwrap();
    fs::write(&existing_file, "beta content\n").unwrap();
    fs::write(&sub_a, "one\n").unwrap();
    fs::write(&sub_b, "two\n").unwrap();
    std::os::unix::fs::symlink(root.join("missing.txt"), &broken_link).unwrap();

    let existing_canon = fs::canonicalize(&existing_file).unwrap();
    store
        .write_for_canonical(&existing_canon, "beta content\n")
        .unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.set_explorer_folder(&root);
    window.open_path_in_tab(&qual_file, false);
    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);
    window.explorer.item_popover.set_autohide(false);

    // Verify open tab starts with "Create Baseline" button.
    assert_eq!(
        window.diff_button.label().as_deref(),
        Some("Create Baseline")
    );

    // Sorted order in root: sub (0), alpha.txt (1), beta.txt (2), broken.txt (3).
    let open_popover_on_row = |pos: u32| {
        let bounds = window
            .explorer
            .row_bounds_for_test(pos)
            .expect("row should have bounds");
        let x = f64::from(bounds.x() + 12);
        let y = f64::from(bounds.y() + bounds.height() / 2);
        assert!(window.explorer.open_context_popover_at_for_test(x, y));
        wait_for(|| window.explorer.item_popover.is_visible());
        window.explorer.item_popover.child().unwrap()
    };

    // Folder row shows "Create Baselines…", not "Create Baseline".
    let folder_menu = open_popover_on_row(0);
    assert!(find_response_button(&folder_menu, "Create Baselines…").is_some());
    assert!(find_response_button(&folder_menu, "Create Baseline").is_none());
    window.explorer.item_popover.popdown();

    // Existing-baseline file hides "Create Baseline".
    let existing_menu = open_popover_on_row(2);
    assert!(find_response_button(&existing_menu, "Create Baseline").is_none());
    window.explorer.item_popover.popdown();

    // Non-file (broken symlink) hides "Create Baseline".
    let broken_menu = open_popover_on_row(3);
    assert!(find_response_button(&broken_menu, "Create Baseline").is_none());
    window.explorer.item_popover.popdown();

    // Multi-selection shows "Create Baselines…".
    {
        let sel = window.explorer.selection_model().unwrap();
        sel.select_item(1, true);
        sel.select_item(2, false);
        let bounds = window.explorer.row_bounds_for_test(1).unwrap();
        let x = f64::from(bounds.x() + 12);
        let y = f64::from(bounds.y() + bounds.height() / 2);
        assert!(window.explorer.open_context_popover_at_for_test(x, y));
        wait_for(|| window.explorer.item_popover.is_visible());
        let multi_menu = window.explorer.item_popover.child().unwrap();
        assert!(find_response_button(&multi_menu, "Create Baselines…").is_some());
        window.explorer.item_popover.popdown();
        sel.select_item(1, true);
    }

    // Single file does not show Create Baseline / Create Baselines….
    let qual_menu = open_popover_on_row(1);
    assert!(find_response_button(&qual_menu, "Create Baseline").is_none());
    assert!(find_response_button(&qual_menu, "Create Baselines…").is_none());
    window.explorer.item_popover.popdown();

    // Trash item hides Create Baselines….
    let trash_dir = window.trash_store.ensure_files_dir().unwrap();
    let trashed = trash_dir.join("trashed-note.txt");
    fs::write(&trashed, "trashed\n").unwrap();
    window.set_explorer_folder(&trash_dir);
    gtk::test_widget_wait_for_draw(&window.window);
    if let Some(bounds) = window.explorer.row_bounds_for_test(0) {
        let x = f64::from(bounds.x() + 12);
        let y = f64::from(bounds.y() + bounds.height() / 2);
        assert!(window.explorer.open_context_popover_at_for_test(x, y));
        wait_for(|| window.explorer.item_popover.is_visible());
        let trash_menu = window.explorer.item_popover.child().unwrap();
        assert!(find_response_button(&trash_menu, "Create Baseline").is_none());
        assert!(find_response_button(&trash_menu, "Create Baselines…").is_none());
        window.explorer.item_popover.popdown();
    }
    let _ = fs::remove_file(&trashed);
    window.set_explorer_folder(&root);
    gtk::test_widget_wait_for_draw(&window.window);

    // Dialog test: scan folder with sub/{one.txt, two.txt} + alpha.txt (open in tab).
    let confirmed_files = Rc::new(RefCell::new(None));
    let confirmed_ref = confirmed_files.clone();
    let dialog = crate::ui::create_baselines_dialog::CreateBaselinesDialog::new(
        store.clone(),
        vec![root.clone()],
        window.baseline_excluded_roots(),
        crate::core::explorer::MAX_RECURSIVE_ENTRIES,
        Box::new(move |files| {
            *confirmed_ref.borrow_mut() = Some(files);
        }),
    );
    dialog.dialog.present(Some(&window.window));
    wait_for(|| dialog.scan_finished());
    assert_eq!(dialog.visible_page_name().as_deref(), Some("results"));
    assert_eq!(
        dialog.footer_note_icon_name().as_deref(),
        Some("edit-copy-symbolic")
    );
    assert_eq!(dialog.footer_note_text().as_deref(), Some("× 1"));
    assert_eq!(
        dialog.footer_note_tooltip().as_deref(),
        Some("1 file already has a baseline")
    );
    assert!(dialog.footer_note_icon_tooltip().is_none());
    assert!(dialog.footer_note_label_tooltip().is_none());
    assert_eq!(
        dialog.create_button_label().as_deref(),
        Some("Create Baselines (3)")
    );

    // Unchecking the `sub` folder drops checked count from 3 to 1.
    assert!(dialog.toggle_node_by_name_for_test("sub"));
    assert_eq!(
        dialog.create_button_label().as_deref(),
        Some("Create Baseline (1)")
    );

    // Clicking Create writes only the checked file (alpha.txt) and refreshes the open tab.
    dialog.click_create_for_test();
    let chosen = confirmed_files
        .borrow_mut()
        .take()
        .expect("Create should invoke callback");
    assert_eq!(chosen.len(), 1);
    let qual_canon = fs::canonicalize(&qual_file).unwrap();
    assert_eq!(chosen[0].1, qual_canon);
    window.write_batch_baselines(chosen);
    wait_for(|| store.has_for_canonical(&qual_canon));
    wait_for(|| window.diff_button.label().as_deref() == Some("Review Changes (F5)"));
    assert!(!store.has_for_canonical(&fs::canonicalize(&sub_a).unwrap()));
    assert!(!store.has_for_canonical(&fs::canonicalize(&sub_b).unwrap()));

    // Empty result dialog when all files already have baselines.
    let empty_dialog = crate::ui::create_baselines_dialog::CreateBaselinesDialog::new(
        store.clone(),
        vec![qual_file.clone(), existing_file.clone()],
        window.baseline_excluded_roots(),
        crate::core::explorer::MAX_RECURSIVE_ENTRIES,
        Box::new(|_| {}),
    );
    empty_dialog.dialog.present(Some(&window.window));
    wait_for(|| empty_dialog.scan_finished());
    assert_eq!(empty_dialog.visible_page_name().as_deref(), Some("empty"));
    assert!(empty_dialog.footer_note_text().is_none());
    assert!(empty_dialog.footer_note_tooltip().is_none());
    empty_dialog.dialog.close();

    window.window.destroy();
}

fn batch_move_destination_owned_by_tab_scenario(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    use crate::core::explorer::ExplorerEntry;

    let dir = dir.canonicalize().unwrap();
    let source = dir.join("batch-source");
    let destination = dir.join("batch-destination");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let owned = destination.join("note.md");
    let blocked = source.join("note.md");
    let other = source.join("other.md");
    std::fs::write(&owned, "open draft").unwrap();
    std::fs::write(&blocked, "source").unwrap();
    std::fs::write(&other, "other").unwrap();
    store.write_for_canonical(&blocked, "baseline").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.open_path(&owned);
    let owner = window.active_tab();
    window.open_path(&blocked);
    let source_tab = window.active_tab();
    std::fs::remove_file(&owned).unwrap();
    window.move_explorer_entries(
        &[
            ExplorerEntry {
                path: blocked.clone(),
                name: "note.md".into(),
                is_dir: false,
            },
            ExplorerEntry {
                path: other.clone(),
                name: "other.md".into(),
                is_dir: false,
            },
        ],
        &destination,
    );
    assert!(!owned.exists());
    assert_eq!(std::fs::read_to_string(&blocked).unwrap(), "source");
    assert!(store.has_for_canonical(&blocked));
    assert_eq!(owner.canonical_path(), Some(owned));
    assert_eq!(source_tab.canonical_path(), Some(blocked));
    assert!(!other.exists());
    assert!(destination.join("other.md").is_file());
    window.window.destroy();
}

fn explorer_context_actions_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let root = dir.join("explorer-context");
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let file_clean = root.join("clean.md");
    let file_dirty = root.join("dirty.md");
    let file_nested = sub.join("nested.md");
    std::fs::write(&file_clean, "clean\n").unwrap();
    std::fs::write(&file_dirty, "dirty\n").unwrap();
    std::fs::write(&file_nested, "nested\n").unwrap();

    let canon_clean = file_clean.canonicalize().unwrap();
    let canon_dirty = file_dirty.canonicalize().unwrap();
    let canon_nested = file_nested.canonicalize().unwrap();
    store
        .write_for_canonical(&canon_clean, "base-clean\n")
        .unwrap();
    store
        .write_for_canonical(&canon_dirty, "base-dirty\n")
        .unwrap();
    store
        .write_for_canonical(&canon_nested, "base-nested\n")
        .unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.set_explorer_folder(&root);
    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);
    window.explorer.item_popover.set_autohide(false);

    // Entries sorted: sub (0), clean.md (1), dirty.md (2).
    let row_clean_bounds = window
        .explorer
        .row_bounds_for_test(1)
        .expect("clean.md row should have bounds");
    let click_x = f64::from(row_clean_bounds.x() + 12);
    let click_y = f64::from(row_clean_bounds.y() + row_clean_bounds.height() / 2);

    let popover = &window.explorer.item_popover;
    let menu_keys = named_key_controller(popover.upcast_ref(), "based-sidebar-menu-keys");
    let press_menu_key = |key: gdk::Key| {
        menu_keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()])
    };

    // Right-clicking a file visibly focuses Open and keeps Delete unarmed.
    window.window.set_focus_visible(false);
    assert!(
        window
            .explorer
            .open_context_popover_at_for_test(click_x, click_y)
    );
    wait_for(|| window.explorer.item_popover.is_visible());
    let file_menu = popover.child().unwrap();
    let open = find_response_button(&file_menu, "Open").unwrap();
    let cut = find_response_button(&file_menu, "Cut").unwrap();
    let copy = find_response_button(&file_menu, "Copy").unwrap();
    let copy_path = find_response_button(&file_menu, "Copy full path").unwrap();
    assert!(open.is_focus());
    assert!(window.window.gets_focus_visible());
    let delete_btn = window
        .explorer
        .last_delete_button_for_test()
        .expect("file popover should have a Send to Trash button");
    assert!(!delete_btn.has_css_class("error"));
    assert!(delete_btn.tooltip_text().is_none());

    cut.set_sensitive(false);
    assert!(press_menu_key(gdk::Key::Down));
    assert!(copy.is_focus(), "Down should skip the disabled Cut action");
    assert!(press_menu_key(gdk::Key::KP_Up));
    assert!(open.is_focus());
    assert!(press_menu_key(gdk::Key::Up));
    assert!(
        delete_btn.is_focus(),
        "Up from the first action should wrap"
    );
    assert!(press_menu_key(gdk::Key::Up));
    assert!(copy_path.is_focus(), "Up should skip the separator");
    assert!(press_menu_key(gdk::Key::Home));
    assert!(open.is_focus(), "Home should jump to the first action");
    assert!(press_menu_key(gdk::Key::End));
    assert!(delete_btn.is_focus(), "End should jump to the last action");
    assert!(press_menu_key(gdk::Key::KP_Down));
    assert!(open.is_focus(), "Down from the last action should wrap");
    assert!(window.explorer.selection_model().unwrap().is_selected(1));

    // First click arms it without deleting.
    delete_btn.emit_clicked();
    assert!(delete_btn.has_css_class("error"));
    assert!(file_clean.exists());
    window.explorer.item_popover.popdown();
    wait_for(|| !window.explorer.item_popover.is_visible());

    // Regression: right-clicking a sidebar row while focus is in the editor
    // and immediately dismissing the popover must restore focus to the row
    // rather than leaving it on an ancestor fallback such as GtkPaned.
    window.active_tab().editor_view.grab_focus();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(
                window
                    .active_tab()
                    .editor_view
                    .clone()
                    .upcast::<gtk::Widget>(),
            )
    });
    let r1 = window.explorer.row_bounds_for_test(1).unwrap();
    assert!(window.explorer.open_context_popover_at_for_test(
        f64::from(r1.x() + 12),
        f64::from(r1.y() + r1.height() / 2),
    ));
    window.explorer.item_popover.popdown();
    wait_for(|| !window.explorer.item_popover.is_visible());
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window).is_some_and(|w| {
            w.is_ancestor(&window.explorer.root) && w.type_().name() == "GtkTreeExpander"
        })
    });

    // Pressing the Menu key (or Shift+F10) opens the unarmed context popover
    // for the selected row(s) with the first action visibly focused.
    window.window.set_focus_visible(false);
    assert!(window.explorer.open_context_popover_for_selected());
    wait_for(|| window.explorer.item_popover.is_visible());
    let keyboard_menu = popover.child().unwrap();
    assert!(
        find_response_button(&keyboard_menu, "Open")
            .unwrap()
            .is_focus()
    );
    assert!(window.window.gets_focus_visible());
    assert!(press_menu_key(gdk::Key::Down));
    assert!(
        find_response_button(&keyboard_menu, "Cut")
            .unwrap()
            .is_focus()
    );
    let menu_del_btn = window
        .explorer
        .last_delete_button_for_test()
        .expect("Menu key popover should have an unarmed Delete button");
    assert!(!menu_del_btn.has_css_class("error"));
    window.explorer.item_popover.popdown();
    wait_for(|| !window.explorer.item_popover.is_visible());

    // Pressing Delete while a row is selected opens the popover already armed.
    window
        .explorer
        .selection_model()
        .unwrap()
        .select_item(1, true);
    assert!(window.explorer.open_armed_delete_for_selected());
    wait_for(|| window.explorer.item_popover.is_visible());
    let armed_btn = window
        .explorer
        .last_delete_button_for_test()
        .expect("armed popover should have a Delete button");
    assert!(armed_btn.has_css_class("error"));
    assert!(armed_btn.is_focus());
    window.explorer.item_popover.popdown();
    wait_for(|| !window.explorer.item_popover.is_visible());

    window
        .explorer
        .selection_model()
        .unwrap()
        .select_item(0, true);
    assert!(window.explorer.open_context_popover_for_selected());
    wait_for(|| window.explorer.item_popover.is_visible());
    let folder_menu = window.explorer.item_popover.child().unwrap();
    assert!(find_response_button(&folder_menu, "Open as Root").is_none());
    let open_in_terminal = find_response_button(&folder_menu, "Open in Terminal").unwrap();
    let find_in_folder = find_response_button(&folder_menu, "Find in Folder…").unwrap();
    assert!(open_in_terminal.is_focus());
    assert!(press_menu_key(gdk::Key::Down));
    assert!(find_in_folder.is_focus());
    assert_eq!(
        open_in_terminal.next_sibling(),
        Some(find_in_folder.upcast::<gtk::Widget>())
    );
    window.explorer.item_popover.popdown();
    wait_for(|| !window.explorer.item_popover.is_visible());

    // Right-clicking empty space below the rows opens the New File / New Folder popover.
    for menu_label in ["New File…", "New Folder…"] {
        let (scroller_w, scroller_h) = window.explorer.scroller_size_for_test();
        assert!(window.explorer.open_context_popover_at_for_test(
            f64::from(scroller_w / 2),
            f64::from(scroller_h - 10)
        ));
        wait_for(|| window.explorer.item_popover.is_visible());
        assert!(window.explorer.last_delete_button_for_test().is_none());
        let menu = window.explorer.item_popover.child().unwrap();
        find_response_button(&menu, menu_label)
            .unwrap()
            .emit_clicked();
        wait_for(|| {
            window
                .window
                .visible_dialog()
                .is_some_and(|d| d.is_mapped())
        });
        let dialog = window
            .window
            .visible_dialog()
            .unwrap()
            .downcast::<adw::AlertDialog>()
            .unwrap();
        let entry = widgets(dialog.upcast_ref())
            .into_iter()
            .find_map(|w| w.downcast::<gtk::Entry>().ok())
            .expect("new entry dialog text field");
        wait_for(|| {
            gtk::prelude::GtkWindowExt::focus(&window.window)
                .as_ref()
                .is_some_and(|w| {
                    w == entry.upcast_ref::<gtk::Widget>()
                        || w.is_ancestor(entry.upcast_ref::<gtk::Widget>())
                })
        });
        find_response_button(dialog.upcast_ref(), "Cancel")
            .unwrap()
            .emit_clicked();
        wait_for(|| window.window.visible_dialog().is_none());
    }

    // Creating a file and folder from the sidebar.
    window.create_explorer_folder(&root, "created_dir");
    assert!(root.join("created_dir").is_dir());
    window.create_explorer_file(&root.join("created_dir"), "created.md");
    assert!(root.join("created_dir/created.md").is_file());
    assert_eq!(
        window.active_tab().canonical_path(),
        Some(root.join("created_dir/created.md").canonicalize().unwrap())
    );

    // Open nested.md in a tab, edit it (dirty), then rename its parent folder `sub` -> `renamed_sub`.
    AppWindow::open_path(&window, &file_nested);
    let nested_tab = window.active_tab();
    nested_tab.editor_buffer.set_text("nested edited\n");
    assert!(nested_tab.flags.dirty.get());

    window.rename_explorer_folder(&sub, "renamed_sub");
    let renamed_sub = root.join("renamed_sub");
    let renamed_nested = renamed_sub.join("nested.md").canonicalize().unwrap();
    assert!(!sub.exists());
    assert!(renamed_sub.is_dir());
    assert_eq!(nested_tab.canonical_path(), Some(renamed_nested.clone()));
    assert!(nested_tab.flags.dirty.get());
    assert!(!store.has_for_canonical(&canon_nested));
    assert_eq!(
        store
            .read_for_canonical(&renamed_nested)
            .unwrap()
            .as_deref(),
        Some("base-nested\n")
    );

    // Entering Diff Mode on nested.md blocks renaming its parent folder.
    window.enter_diff();
    assert!(nested_tab.diff_active());
    window.rename_explorer_folder(&renamed_sub, "blocked_sub");
    assert!(renamed_sub.is_dir());
    assert!(!root.join("blocked_sub").exists());
    // Dismiss the error dialog and exit Diff Mode.
    if let Some(dialog) = window.window.visible_dialog() {
        dialog.force_close();
    }
    window.exit_diff();

    // Open clean.md and dirty.md (making dirty.md dirty) to test Trash behavior.
    AppWindow::open_path(&window, &file_clean);
    let clean_tab = window.active_tab();
    AppWindow::open_path(&window, &file_dirty);
    let dirty_tab = window.active_tab();
    dirty_tab.editor_buffer.set_text("unsaved edit\n");
    assert!(dirty_tab.flags.dirty.get());

    // Probe whether this filesystem supports gio::File::trash (e.g. /tmp on tmpfs may not).
    let probe = root.join("trash-probe.tmp");
    std::fs::write(&probe, "probe").unwrap();
    let trash_supported = gtk::gio::File::for_path(&probe)
        .trash(None::<&gtk::gio::Cancellable>)
        .is_ok();
    let _ = std::fs::remove_file(&probe);

    if trash_supported {
        // Trashing clean.md removes its baseline and closes its clean tab automatically.
        window.trash_explorer_entry(&file_clean);
        assert!(!file_clean.exists());
        assert!(!store.has_for_canonical(&canon_clean));
        assert!(window.tab_by_id(clean_tab.id).is_none());

        // Trashing dirty.md removes its baseline but keeps the dirty tab open.
        window.trash_explorer_entry(&file_dirty);
        assert!(!file_dirty.exists());
        assert!(!store.has_for_canonical(&canon_dirty));
        assert!(window.tab_by_id(dirty_tab.id).is_some());
    }

    // Cut/Paste move: move created.md from created_dir/ into renamed_sub/
    // carrying its baseline and updating its open tab.
    let created_file = root.join("created_dir/created.md").canonicalize().unwrap();
    store
        .write_for_canonical(&created_file, "base-created\n")
        .unwrap();
    window.handle_explorer_action(crate::ui::explorer::ExplorerAction::MoveEntries {
        entries: vec![crate::core::explorer::ExplorerEntry {
            name: "created.md".to_string(),
            path: created_file.clone(),
            is_dir: false,
        }],
        dest_dir: renamed_sub.clone(),
    });
    let moved_created = renamed_sub.join("created.md").canonicalize().unwrap();
    assert!(!created_file.exists());
    assert!(moved_created.is_file());
    assert!(!store.has_for_canonical(&created_file));
    assert_eq!(
        store.read_for_canonical(&moved_created).unwrap().as_deref(),
        Some("base-created\n")
    );

    // Trash popover in the Folder Sidebar status bar: empty state, restore, and empty-all.
    window.explorer.trash_popover.set_autohide(false);
    window.explorer.trash_button.emit_clicked();
    wait_for(|| window.explorer.trash_popover.is_visible());
    window.explorer.trash_popover.popdown();
    wait_for(|| !window.explorer.trash_popover.is_visible());

    let trash_files = window.trash_store.files_dir();
    let trash_info = window.trash_store.info_dir();
    std::fs::create_dir_all(&trash_files).unwrap();
    std::fs::create_dir_all(&trash_info).unwrap();
    let restore_target = root.join("from-trash.md");
    std::fs::write(trash_files.join("from-trash.md"), "restored\n").unwrap();
    std::fs::write(
        trash_info.join("from-trash.md.trashinfo"),
        format!(
            "[Trash Info]\nPath={}\nDeletionDate=2026-11-26T08:30:00\n",
            restore_target.display()
        ),
    )
    .unwrap();
    let listed = window.trash_store.list();
    assert_eq!(listed.len(), 1);
    window.restore_trash_entry(&listed[0]);
    assert_eq!(
        std::fs::read_to_string(&restore_target).unwrap(),
        "restored\n"
    );
    assert!(window.trash_store.list().is_empty());

    std::fs::write(trash_files.join("temp.md"), "bye\n").unwrap();
    assert_eq!(window.trash_store.list().len(), 1);
    window.empty_trash();
    assert!(window.trash_store.list().is_empty());

    // Copy + Paste in the same folder duplicates with a unique name without
    // cloning the original's baseline. Also verify active-file bolding tracks
    // opening a file in a new tab, clears on an untitled tab, and does not
    // overwrite deliberate sidebar selection.
    window.explorer.refresh();
    window.explorer.select_path_for_test(&restore_target);
    let selected_before = window.explorer.selected_positions_for_test();
    AppWindow::open_path(&window, &restore_target);
    assert!(window.explorer.row_has_active_file_class(&restore_target));
    assert_eq!(
        window.explorer.selected_positions_for_test(),
        selected_before
    );
    window.window.lookup_action("new").unwrap().activate(None);
    assert!(!window.explorer.row_has_active_file_class(&restore_target));
    assert_eq!(
        window.explorer.selected_positions_for_test(),
        selected_before
    );
    assert!(window.explorer.copy_selected());
    assert!(window.explorer.paste_into_selected());
    let duplicated = root.join("from-trash (copy).md");
    assert!(duplicated.is_file());
    assert_eq!(std::fs::read_to_string(&duplicated).unwrap(), "restored\n");
    assert!(!store.has_for_canonical(&duplicated.canonicalize().unwrap()));

    // Cut + Paste moves the file into created_dir/ and carries its baseline.
    let cut_canon = duplicated.canonicalize().unwrap();
    store.write_for_canonical(&cut_canon, "base-dup\n").unwrap();
    window.explorer.select_path_for_test(&duplicated);
    assert!(window.explorer.cut_selected());
    window
        .explorer
        .select_path_for_test(&root.join("created_dir"));
    assert!(window.explorer.paste_into_selected());
    let pasted = root
        .join("created_dir/from-trash (copy).md")
        .canonicalize()
        .unwrap();
    assert!(!duplicated.exists());
    assert!(pasted.is_file());
    assert!(!store.has_for_canonical(&cut_canon));
    assert_eq!(
        store.read_for_canonical(&pasted).unwrap().as_deref(),
        Some("base-dup\n")
    );

    // Collapse All collapses any expanded folders.
    window.explorer.collapse_all();

    // Multi-select: selecting two files enables batch Copy/Paste, batch armed
    // Delete, and context-menu Open (omitted when a folder is also selected),
    // while disabling F2 Rename.
    let multi_a = root.join("multi-a.md");
    let multi_b = root.join("multi-b.md");
    std::fs::write(&multi_a, "alpha multi\n").unwrap();
    std::fs::write(&multi_b, "beta multi\n").unwrap();
    window.explorer.refresh();
    // Scenarios A–E for icon clicks and Ctrl+clicks:
    // A: none selected -> icon click selects item with checkmark.
    window.explorer.selection_model().unwrap().unselect_all();
    window.explorer.click_row_icon_for_test(&multi_a, false);
    assert_eq!(window.explorer.selected_positions_for_test().len(), 1);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("selection-mode-symbolic")
    );
    // B: 1 selected without checkmark -> clicking its icon keeps it selected with checkmark.
    window.explorer.select_path_for_test(&multi_a);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("text-x-generic-symbolic")
    );
    window.explorer.click_row_icon_for_test(&multi_a, false);
    assert_eq!(window.explorer.selected_positions_for_test().len(), 1);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("selection-mode-symbolic")
    );
    // C: 1 selected without checkmark -> clicking another item's icon switches selection + checkmark.
    window.explorer.select_path_for_test(&multi_a);
    window.explorer.click_row_icon_for_test(&multi_b, false);
    assert_eq!(window.explorer.selected_positions_for_test().len(), 1);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("text-x-generic-symbolic")
    );
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_b).as_deref(),
        Some("selection-mode-symbolic")
    );
    // D & E: 1 selected without checkmark -> Ctrl+click on its label is a no-op
    // (stays selected without a checkmark); when checked via icon click,
    // Ctrl+clicking its label clears the checkmark while keeping it selected.
    window.explorer.select_path_for_test(&multi_a);
    window.explorer.ctrl_click_row_label_for_test(&multi_a);
    assert_eq!(window.explorer.selected_positions_for_test().len(), 1);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("text-x-generic-symbolic")
    );
    window.explorer.click_row_icon_for_test(&multi_a, false);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("selection-mode-symbolic")
    );
    window.explorer.ctrl_click_row_label_for_test(&multi_a);
    assert_eq!(window.explorer.selected_positions_for_test().len(), 1);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("text-x-generic-symbolic")
    );

    window.explorer.select_path_for_test(&multi_a);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("text-x-generic-symbolic")
    );
    window.explorer.add_path_to_selection_for_test(&multi_b);
    assert_eq!(window.explorer.selected_positions_for_test().len(), 2);
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("selection-mode-symbolic")
    );
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_b).as_deref(),
        Some("selection-mode-symbolic")
    );
    assert!(!window.explorer.rename_selected());
    assert!(window.explorer.copy_selected());
    window
        .explorer
        .select_path_for_test(&root.join("created_dir"));
    assert_eq!(
        window.explorer.row_icon_name_for_test(&multi_a).as_deref(),
        Some("text-x-generic-symbolic")
    );
    assert!(window.explorer.paste_into_selected());
    assert!(root.join("created_dir/multi-a.md").is_file());
    assert!(root.join("created_dir/multi-b.md").is_file());

    // Multi-select armed Delete shows "Delete 2 items", and Open opens both files.
    window.explorer.select_path_for_test(&multi_a);
    window.explorer.add_path_to_selection_for_test(&multi_b);
    assert!(window.explorer.open_armed_delete_for_selected());
    wait_for(|| window.explorer.item_popover.is_visible());
    let multi_popover_child = window.explorer.item_popover.child().unwrap();
    let multi_open_btn =
        find_response_button(&multi_popover_child, "Open").expect("multi-file Open button");
    let multi_del_btn = window
        .explorer
        .last_delete_button_for_test()
        .expect("multi-select armed Delete button");
    assert!(multi_del_btn.has_css_class("error"));
    multi_open_btn.emit_clicked();
    wait_for(|| !window.explorer.item_popover.is_visible());
    assert!(
        window
            .tab_for_canonical_path(&multi_a.canonicalize().unwrap())
            .is_some()
    );
    assert!(
        window
            .tab_for_canonical_path(&multi_b.canonicalize().unwrap())
            .is_some()
    );

    // Batch Cut + Paste moves both files into renamed_sub/, and Enter
    // (`activate_selected`) opens all selected files in tabs.
    window.explorer.select_path_for_test(&multi_a);
    window.explorer.add_path_to_selection_for_test(&multi_b);
    assert!(window.explorer.cut_selected());
    window.explorer.select_path_for_test(&renamed_sub);
    assert!(window.explorer.paste_into_selected());
    assert!(!multi_a.exists());
    assert!(!multi_b.exists());
    let moved_multi_a = renamed_sub.join("multi-a.md");
    let moved_multi_b = renamed_sub.join("multi-b.md");
    assert!(moved_multi_a.is_file());
    assert!(moved_multi_b.is_file());
    if let Some(tab) = window.tab_for_canonical_path(&moved_multi_a.canonicalize().unwrap()) {
        window.close_tab_immediately(&tab);
    }
    if let Some(tab) = window.tab_for_canonical_path(&moved_multi_b.canonicalize().unwrap()) {
        window.close_tab_immediately(&tab);
    }
    window.explorer.select_path_for_test(&moved_multi_a);
    window
        .explorer
        .add_path_to_selection_for_test(&moved_multi_b);
    assert!(window.explorer.activate_selected());
    assert!(
        window
            .tab_for_canonical_path(&moved_multi_a.canonicalize().unwrap())
            .is_some()
    );
    assert!(
        window
            .tab_for_canonical_path(&moved_multi_b.canonicalize().unwrap())
            .is_some()
    );

    // Selecting a file + folder omits Open from the multi-select context menu.
    window.explorer.select_path_for_test(&restore_target);
    window
        .explorer
        .add_path_to_selection_for_test(&root.join("created_dir"));
    assert!(window.explorer.open_armed_delete_for_selected());
    wait_for(|| window.explorer.item_popover.is_visible());
    let mixed_popover_child = window.explorer.item_popover.child().unwrap();
    assert!(find_response_button(&mixed_popover_child, "Open").is_none());
    window.explorer.item_popover.popdown();
    wait_for(|| !window.explorer.item_popover.is_visible());

    // Browsing Trash in the sidebar disables Cut/Rename and routes armed
    // Delete on a top-level trashed item to permanent deletion.
    let trash_item_path = trash_files.join("in-trash.md");
    std::fs::write(&trash_item_path, "trashed\n").unwrap();
    window.set_explorer_folder(&trash_files);
    window.explorer.select_path_for_test(&trash_item_path);
    assert!(!window.explorer.cut_selected());
    assert!(!window.explorer.rename_selected());
    assert!(window.explorer.open_armed_delete_for_selected());
    wait_for(|| window.explorer.item_popover.is_visible());
    let trash_del_btn = window
        .explorer
        .last_delete_button_for_test()
        .expect("top-level trashed item should have armed Delete button");
    assert!(trash_del_btn.has_css_class("error"));
    trash_del_btn.emit_clicked();
    assert!(!trash_item_path.exists());

    window.window.destroy();
}

fn async_dialog_ownership_scenario(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());
    wait_for(crate::ui::run_script_dialog::close_for_smoke(
        &window.window,
    ));
    wait_for(crate::ui::find_in_files_dialog::close_for_smoke(
        &window.window,
    ));

    // Re-opening the same built-in reference tab focuses the existing tab
    // instead of creating a duplicate, and opens Markdown reference docs in
    // Markdown Preview mode with raw-source toggling still available.
    window.open_reference_tab(
        "scripts.md",
        "# Guide\n\n| Key | Action |\n| --- | --- |\n| `F1` | **Help** |\n",
    );
    let ref_id = window.active_tab().id;
    assert_eq!(window.tab_view.n_pages(), 1);
    assert!(window.active_tab().markdown_active());

    let preview_action = window.lookup_simple_action("markdown-preview").unwrap();
    assert!(preview_action.is_enabled());
    assert_eq!(
        preview_action.state().and_then(|v| v.get::<bool>()),
        Some(true)
    );

    // Find works inside Markdown Preview.
    window.window.lookup_action("find").unwrap().activate(None);
    let md_page = window.active_tab().markdown_page().unwrap();
    assert!(md_page.is_search_open());
    md_page.search_entry().set_text("Guide");
    md_page.close_search();
    assert!(!md_page.is_search_open());

    // Toggle back to raw source. Reference tabs are strictly read-only:
    // locked, so `Alt+R` is disabled and the headed MODE popover omits
    // the inert **Read Only** row, showing only **Markdown Preview**
    // (whose trailing checkmark is off and whose hint advertises
    // `Alt+P`); the inert row appears only in the warning form below.
    // The mode field itself stays sensitive, as it does on every tab.
    preview_action.change_state(&false.to_variant());
    assert!(!window.active_tab().markdown_active());
    assert!(window.active_tab().flags.locked_read_only.get());
    assert!(window.active_tab().flags.read_only.get());
    assert!(!window.active_tab().editor_view.is_editable());
    let read_only_action = window.lookup_simple_action("read-only").unwrap();
    assert!(!read_only_action.is_enabled());
    assert_eq!(
        read_only_action.state().and_then(|v| v.get::<bool>()),
        Some(true)
    );
    let ref_tab = window.active_tab();
    let mode_popover = ref_tab.status.mode_popover();
    let mode_label = ref_tab.status.mode_label().unwrap();
    let mode_click = (0..mode_label.observe_controllers().n_items())
        .filter_map(|i| mode_label.observe_controllers().item(i))
        .find_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .unwrap();
    mode_click.emit_by_name::<()>("released", &[&1i32, &0.0f64, &0.0f64]);
    wait_for(|| mode_popover.is_visible());
    let mode_header = find_widget_with_class(mode_popover.upcast_ref(), "based-popover-header")
        .expect("mode popover header")
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(mode_header.text(), "MODE");
    assert!(mode_label.is_sensitive());
    let read_only_row =
        find_widget_with_class(mode_popover.upcast_ref(), "based-tab-menu-check-row")
            .expect("Read Only row");
    assert!(!read_only_row.get_visible());
    assert!(read_only_row.is_sensitive());
    assert!(!read_only_row.is_focusable());
    assert!(read_only_row.has_css_class(crate::ui::status_bar::READ_ONLY_LOCKED_CLASS));
    let read_only_hint =
        find_widget_with_class(&read_only_row, "dim-label").expect("Read Only hint");
    assert!(!read_only_hint.get_visible());
    let mode_items = crate::ui::enabled_popover_menu_items(mode_popover);
    assert_eq!(mode_items.len(), 1);
    let markdown_item = mode_items[0].clone();
    assert!(markdown_item.get_visible());
    let markdown_title = markdown_item
        .first_child()
        .expect("toggle row content")
        .first_child()
        .expect("Markdown Preview label")
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(markdown_title.text(), "Markdown Preview");
    let markdown_check = markdown_title
        .next_sibling()
        .expect("Markdown Preview checkmark")
        .downcast::<gtk::Image>()
        .unwrap();
    assert_eq!(markdown_check.opacity(), 0.0);
    let markdown_accel = markdown_check
        .next_sibling()
        .expect("Alt+P hint")
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(markdown_accel.text(), "Alt+P");

    // Clicking the Markdown Preview row enters preview and closes the
    // popover.
    markdown_item
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    assert!(window.active_tab().markdown_active());
    assert!(!mode_popover.is_visible());
    assert!(markdown_item.get_visible());

    // Clicking the preview page's status-bar label exits preview directly.
    let mut search_stack = vec![md_page.root.clone().upcast::<gtk::Widget>()];
    let mut preview_status_label = None;
    while let Some(widget) = search_stack.pop() {
        if let Ok(label) = widget.clone().downcast::<gtk::Label>()
            && label.text() == "Markdown Preview"
        {
            preview_status_label = Some(label);
            break;
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            search_stack.push(next);
        }
    }
    let preview_status_label = preview_status_label.expect("preview status label");
    assert!(preview_status_label.tooltip_text().is_none());
    let status_click = (0..preview_status_label.observe_controllers().n_items())
        .filter_map(|i| preview_status_label.observe_controllers().item(i))
        .find_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .unwrap();
    status_click.emit_by_name::<()>("released", &[&1i32, &0.0f64, &0.0f64]);
    assert!(!window.active_tab().markdown_active());

    // Back in the (locked read-only) editor, a blocked edit shows the
    // dedicated warning popover with the **Read Only** row outlined as an
    // inert label: undimmed (locked CSS class), unclickable, and without
    // its `Alt+R` hint. The text is unchanged and the tab stays clean.
    // The normal headed **MODE** popover stays untouched.
    let warning_popover = ref_tab.status.read_only_warning_popover().unwrap();
    wait_for(|| window.active_tab().editor_view.is_mapped());
    window
        .active_tab()
        .editor_view
        .emit_by_name::<()>("backspace", &[]);
    wait_for(|| warning_popover.is_visible());
    assert!(!mode_popover.is_visible());
    assert!(warning_popover.has_css_class(crate::ui::status_bar::READ_ONLY_WARNING_CLASS));
    assert!(find_widget_with_class(warning_popover.upcast_ref(), "based-popover-header").is_none());
    let warning_row =
        find_widget_with_class(warning_popover.upcast_ref(), "based-tab-menu-check-row")
            .expect("Read Only warning row");
    assert!(warning_row.get_visible());
    assert!(warning_row.is_sensitive());
    assert!(!warning_row.is_focusable());
    assert!(warning_row.has_css_class(crate::ui::status_bar::READ_ONLY_LOCKED_CLASS));
    let warning_check = warning_row
        .first_child()
        .expect("warning row content")
        .first_child()
        .expect("warning row label")
        .next_sibling()
        .expect("warning row checkmark");
    assert!(!warning_check.get_visible());
    let warning_hint = find_widget_with_class(&warning_row, "dim-label").expect("Read Only hint");
    assert!(!warning_hint.get_visible());
    // The inert row swallows clicks: no popdown, no unlock.
    warning_row
        .clone()
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    assert!(warning_popover.is_visible());
    assert!(window.active_tab().flags.read_only.get());
    assert_eq!(
        window.current_text(),
        "# Guide\n\n| Key | Action |\n| --- | --- |\n| `F1` | **Help** |\n"
    );
    assert!(!window.active_tab().flags.dirty.get());
    warning_popover.popdown();
    wait_for(|| !warning_popover.is_visible());
    assert!(markdown_item.get_visible());
    assert!(
        find_widget_with_class(mode_popover.upcast_ref(), "based-popover-header")
            .expect("mode popover header")
            .get_visible()
    );

    // Toggle back to Markdown Preview.
    preview_action.change_state(&true.to_variant());
    assert!(window.active_tab().markdown_active());

    window.window.lookup_action("new").unwrap().activate(None);
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_ne!(window.active_tab().id, ref_id);
    // The preview toggle is enabled on a tab with no Markdown filename.
    assert!(preview_action.is_enabled());
    preview_action.change_state(&true.to_variant());
    assert!(window.active_tab().markdown_active());
    preview_action.change_state(&false.to_variant());
    assert!(!window.active_tab().markdown_active());

    window.open_reference_tab(
        "scripts.md",
        "# Guide\n\n| Key | Action |\n| --- | --- |\n| `F1` | **Help** |\n",
    );
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_eq!(window.active_tab().id, ref_id);
    assert!(window.active_tab().markdown_active());

    // A strictly read-only command-output tab behaves the same way,
    // A streaming script (`output = stream`) opens a strictly read-only process
    // tab whose MODE field stays dimmed and insensitive while running; a blocked
    // edit shows the dedicated warning popover (parented outside the insensitive
    // label, so its inert **Read Only** row stays undimmed). Markdown Preview is
    // unavailable while it runs, then becomes available on the finished output
    // like any other tab's, and rerunning the same preset reuses the tab and
    // leaves preview.
    let script_dir = test_dir();
    let write_exec_script = |name: &str, body: &str| {
        let p = script_dir.join(name);
        std::fs::write(&p, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    };
    let echo_script = write_exec_script("echo-test.sh", "#!/bin/sh\necho hi\necho err-line >&2\n");
    let echo_launch = crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: echo_script.clone(),
        preset_name: Some("echo-test".to_string()),
        display_name: "echo-test".to_string(),
        output_ext: None,
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(script_dir.clone()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Mixed,
        },
    };
    let tabs_before_stream = window.tab_view.n_pages();
    window.launch_streaming_script(echo_launch.clone());
    assert_eq!(window.tab_view.n_pages(), tabs_before_stream + 1);
    assert!(window.active_tab().is_process_tab());
    assert!(window.active_tab().flags.locked_read_only.get());
    let process_tab = window.active_tab();
    let process_popover = process_tab.status.mode_popover();
    let process_warning = process_tab.status.read_only_warning_popover().unwrap();
    let process_mode_label = process_tab.status.mode_label().unwrap();
    assert!(!process_mode_label.is_sensitive());
    assert!(process_tab.is_process_running());
    assert_eq!(process_tab.page().title().as_str(), "echo-test");
    assert_eq!(
        process_tab
            .page()
            .icon()
            .and_downcast::<gio::ThemedIcon>()
            .and_then(|icon| icon.names().first().map(|s| s.to_string()))
            .as_deref(),
        Some("media-playback-start-symbolic")
    );
    // The header bar mirrors the tab icon; the process play icon takes
    // precedence over the read-only padlock in both places.
    assert!(window.title_icon.get_visible());
    assert_eq!(
        window.title_icon.icon_name().as_deref(),
        Some("media-playback-start-symbolic")
    );
    assert!(process_tab.can_clear_process_output());
    assert!(!process_tab.markdown_eligible());
    assert!(!preview_action.is_enabled());
    process_tab.editor_view.emit_by_name::<()>("backspace", &[]);
    // The mode label stays genuinely insensitive while the separate
    // warning popover shows undimmed.
    assert!(!process_mode_label.is_sensitive());
    wait_for(|| process_warning.is_visible());
    assert!(!process_popover.is_visible());
    assert!(process_warning.has_css_class(crate::ui::status_bar::READ_ONLY_WARNING_CLASS));
    let process_warning_row =
        find_widget_with_class(process_warning.upcast_ref(), "based-tab-menu-check-row")
            .expect("Read Only warning row");
    assert!(process_warning_row.get_visible());
    assert!(process_warning_row.is_sensitive());
    assert!(!process_warning_row.is_focusable());
    assert!(process_warning_row.has_css_class(crate::ui::status_bar::READ_ONLY_LOCKED_CLASS));
    let process_warning_check = process_warning_row
        .first_child()
        .expect("process warning row content")
        .first_child()
        .expect("process warning row label")
        .next_sibling()
        .expect("process warning row checkmark");
    assert!(!process_warning_check.get_visible());
    let process_hint =
        find_widget_with_class(&process_warning_row, "dim-label").expect("Read Only hint");
    assert!(!process_hint.get_visible());
    process_warning.popdown();
    wait_for(|| !process_warning.is_visible());

    // Once the process finishes, Markdown Preview becomes available and
    // the MODE field is sensitive again.
    wait_for(|| !process_tab.is_process_running());
    assert_eq!(process_tab.page().title().as_str(), "echo-test");
    assert_eq!(
        process_tab
            .page()
            .icon()
            .and_downcast::<gio::ThemedIcon>()
            .and_then(|icon| icon.names().first().map(|s| s.to_string()))
            .as_deref(),
        Some("emblem-system-symbolic")
    );
    assert!(window.title_icon.get_visible());
    assert_eq!(
        window.title_icon.icon_name().as_deref(),
        Some("emblem-system-symbolic")
    );
    assert!(!process_tab.can_clear_process_output());
    process_tab.popup_context_menu(None);
    let ctx_menu = process_tab.ensure_context_menu().popover.clone();
    wait_for(|| ctx_menu.is_visible());
    assert!(context_menu_model_button(ctx_menu.upcast_ref(), "Copy").is_some());
    assert!(context_menu_model_button(ctx_menu.upcast_ref(), "Clear").is_none());
    ctx_menu.popdown();
    wait_for(|| !ctx_menu.is_visible());
    let process_text = process_tab.current_text();
    assert!(process_text.contains("hi"));
    assert!(process_text.contains("err-line"));
    assert!(process_text.contains("--- Exited (0) ---"));
    assert!(process_tab.markdown_eligible());
    assert!(preview_action.is_enabled());
    assert!(process_mode_label.is_sensitive());

    // Clicking the MODE field opens the headed popover, which omits the
    // inert **Read Only** row and offers only **Markdown Preview**, the
    // sole enabled item.
    let process_click = (0..process_mode_label.observe_controllers().n_items())
        .filter_map(|i| process_mode_label.observe_controllers().item(i))
        .find_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .unwrap();
    process_click.emit_by_name::<()>("released", &[&1i32, &0.0f64, &0.0f64]);
    wait_for(|| process_popover.is_visible());
    let process_row =
        find_widget_with_class(process_popover.upcast_ref(), "based-tab-menu-check-row")
            .expect("Read Only mode row");
    assert!(!process_row.get_visible());
    assert!(process_row.is_sensitive());
    assert!(!process_row.is_focusable());
    let process_items = crate::ui::enabled_popover_menu_items(process_popover);
    assert_eq!(process_items.len(), 1);
    let process_md_title = process_items[0]
        .first_child()
        .expect("toggle row content")
        .first_child()
        .expect("Markdown Preview label")
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(process_md_title.text(), "Markdown Preview");
    process_popover.popdown();
    wait_for(|| !process_popover.is_visible());

    // The finished output previews like any document's, and rerunning
    // the same preset (which reuses this tab) leaves preview.
    preview_action.change_state(&true.to_variant());
    assert!(process_tab.markdown_active());
    assert!(window.current_text().contains("hi"));
    preview_action.change_state(&false.to_variant());
    assert!(!process_tab.markdown_active());
    preview_action.change_state(&true.to_variant());
    assert!(process_tab.markdown_active());
    window.launch_streaming_script(echo_launch);
    assert_eq!(window.tab_view.n_pages(), tabs_before_stream + 1);
    assert!(Rc::ptr_eq(&window.active_tab(), &process_tab));
    assert!(!process_tab.markdown_active());
    assert!(process_tab.is_process_running());
    assert_eq!(process_tab.page().title().as_str(), "echo-test");
    assert_eq!(
        process_tab
            .page()
            .icon()
            .and_downcast::<gio::ThemedIcon>()
            .and_then(|icon| icon.names().first().map(|s| s.to_string()))
            .as_deref(),
        Some("media-playback-start-symbolic")
    );
    assert!(process_tab.can_clear_process_output());
    assert!(!process_tab.markdown_eligible());
    process_tab.popup_context_menu(None);
    let ctx_menu = process_tab.ensure_context_menu().popover.clone();
    wait_for(|| ctx_menu.is_visible());
    assert!(context_menu_model_button(ctx_menu.upcast_ref(), "Copy").is_some());
    assert!(context_menu_model_button(ctx_menu.upcast_ref(), "Clear").is_some());
    assert!(context_menu_model_button(ctx_menu.upcast_ref(), "Paste").is_none());
    ctx_menu.popdown();
    wait_for(|| !ctx_menu.is_visible());
    wait_for(|| !process_tab.is_process_running());

    // An `output = stderr` script runs in the background without opening a tab.
    // 1) Zero exit with no stderr completes silently (no toast, no tab).
    let bg_ok_script = write_exec_script("bg-ok.sh", "#!/bin/sh\necho ignored-stdout\n");
    let tabs_before_bg = window.tab_view.n_pages();
    window.last_toast.replace(None);
    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: bg_ok_script,
        preset_name: None,
        display_name: "bg-ok".to_string(),
        output_ext: None,
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(script_dir.clone()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Stderr,
        },
    });
    assert_eq!(window.tab_view.n_pages(), tabs_before_bg);
    wait_for(|| !window.any_streaming_script_running());
    assert!(window.last_toast.borrow().is_none());

    // 2) Non-zero exit with stderr shows an error toast with "Show Output";
    // clicking it opens a read-only process tab with the captured stderr.
    let bg_fail_script = write_exec_script("bg-fail.sh", "#!/bin/sh\necho boom >&2\nexit 7\n");
    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: bg_fail_script,
        preset_name: None,
        display_name: "bg-fail".to_string(),
        output_ext: None,
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(script_dir.clone()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Stderr,
        },
    });
    assert_eq!(window.tab_view.n_pages(), tabs_before_bg);
    wait_for(|| !window.any_streaming_script_running());
    // Pending stderr makes the status-bar Run Script button visible and yellow
    // until opened (via toast or popover) or dismissed.
    assert!(window.has_pending_stderr());
    let scripts_btn = window.active_tab().status.scripts_button().unwrap().clone();
    assert!(scripts_btn.is_visible());
    assert!(scripts_btn.has_css_class("based-scripts-warning"));
    let fail_toast = window
        .last_toast
        .borrow()
        .clone()
        .expect("error toast on non-zero output=none script");
    let fail_title = fail_toast.title().unwrap();
    assert!(
        fail_title.contains("exited with status 7"),
        "unexpected toast: {fail_title}"
    );
    assert_eq!(fail_toast.button_label().as_deref(), Some("Show Output"));
    fail_toast.emit_by_name::<()>("button-clicked", &[]);
    assert!(!window.has_pending_stderr());
    assert!(!scripts_btn.has_css_class("based-scripts-warning"));
    assert_eq!(window.tab_view.n_pages(), tabs_before_bg + 1);
    let fail_tab = window.active_tab();
    assert!(fail_tab.is_process_tab());
    assert!(!fail_tab.is_process_running());
    let fail_text = fail_tab.current_text();
    assert!(fail_text.contains("boom"));
    assert!(fail_text.contains("--- Exited (7) ---"));

    // 3) A still-running `output = none` script that writes to stderr shows a
    // warning toast; clicking "Show Output" mid-run promotes it to a live
    // streaming tab with both earlier and subsequent stderr.
    let bg_live_script = write_exec_script(
        "bg-live.sh",
        "#!/bin/sh\necho first-err >&2\nsleep 0.25\necho second-err >&2\n",
    );
    let tabs_before_live = window.tab_view.n_pages();
    window.last_toast.replace(None);
    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: bg_live_script,
        preset_name: None,
        display_name: "bg-live".to_string(),
        output_ext: None,
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(script_dir.clone()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Stderr,
        },
    });
    assert_eq!(window.tab_view.n_pages(), tabs_before_live);
    wait_for(|| window.last_toast.borrow().is_some());
    let live_toast = window.last_toast.borrow().clone().unwrap();
    assert!(
        live_toast.title().unwrap().contains("wrote to stderr"),
        "unexpected live stderr toast: {:?}",
        live_toast.title()
    );
    assert_eq!(live_toast.button_label().as_deref(), Some("Show Output"));
    live_toast.emit_by_name::<()>("button-clicked", &[]);
    assert_eq!(window.tab_view.n_pages(), tabs_before_live + 1);
    let live_tab = window.active_tab();
    assert!(live_tab.is_process_tab());
    wait_for(|| !live_tab.is_process_running());
    let live_text = live_tab.current_text();
    assert!(
        live_text.contains("first-err"),
        "missing first-err: {live_text}"
    );
    assert!(
        live_text.contains("second-err"),
        "missing second-err: {live_text}"
    );
    assert!(live_text.contains("--- Exited (0) ---"));
    let _ = std::fs::remove_dir_all(&script_dir);

    window.window.destroy();
}

fn gutter_selection_scenario(app: &adw::Application, store: BaselineStore) {
    let window = AppWindow::with_store(app, store);
    window.set_editor_text("one\ntwo\nthree\nfour\n");
    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);

    let view = &window.active_tab().editor_view;
    let buffer = view.buffer();
    let gutter = sourceview5::prelude::ViewExt::gutter(view, gtk::TextWindowType::Left);
    let bounds = gutter.compute_bounds(view).expect("gutter bounds");
    let x = f64::from(bounds.x()) + f64::from(bounds.width()) / 2.0;
    let line_y = |line: i32| {
        let (y, height) = view.line_yrange(&buffer.iter_at_line(line).unwrap());
        f64::from(y) + f64::from(height) / 2.0
    };
    let controllers = view.observe_controllers();
    let click = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|object| object.downcast::<gtk::GestureClick>().ok())
        .find(|gesture| gesture.button() == gtk::gdk::BUTTON_PRIMARY)
        .expect("gutter click gesture");
    let motion = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .find_map(|object| object.downcast::<gtk::EventControllerMotion>().ok())
        .expect("gutter motion controller");

    click.emit_by_name::<()>("pressed", &[&1i32, &x, &line_y(1)]);
    assert_eq!(selected_text(&buffer).as_deref(), Some("two\n"));
    motion.emit_by_name::<()>("motion", &[&x, &line_y(2)]);
    assert_eq!(selected_text(&buffer).as_deref(), Some("two\nthree\n"));
    click.emit_by_name::<()>("released", &[&1i32, &x, &line_y(2)]);

    // Gesture events use widget coordinates, so a scrolled document must
    // resolve the line under the pointer, not the same y from the buffer top.
    let text: String = (1..=200).map(|n| format!("line {n}\n")).collect();
    window.set_editor_text(&text);
    gtk::test_widget_wait_for_draw(&window.window);

    let adjustment = view.vadjustment().expect("vertical adjustment");
    // The text view refreshes its scroll range on idle after a text change.
    wait_for(|| adjustment.upper() > adjustment.page_size() + 100.0);
    let target = 100;
    let desired = line_y(target) - 20.0;
    adjustment.set_value(desired);
    wait_for(|| (adjustment.value() - desired).abs() < 0.5);
    assert!(adjustment.value() > 0.0);
    let visible_y = |line: i32| line_y(line) - adjustment.value();
    let pointer_y = visible_y(target);
    assert!(
        pointer_y >= 0.0 && pointer_y < adjustment.page_size(),
        "target line should be inside the viewport"
    );

    click.emit_by_name::<()>("pressed", &[&1i32, &x, &pointer_y]);
    assert_eq!(selected_text(&buffer).as_deref(), Some("line 101\n"));
    motion.emit_by_name::<()>("motion", &[&x, &visible_y(target + 2)]);
    assert_eq!(
        selected_text(&buffer).as_deref(),
        Some("line 101\nline 102\nline 103\n")
    );
    click.emit_by_name::<()>("released", &[&1i32, &x, &visible_y(target + 2)]);

    // A cancelled sequence has no release; motion must stop changing the
    // selection.
    click.emit_by_name::<()>("pressed", &[&1i32, &x, &visible_y(target)]);
    motion.emit_by_name::<()>("motion", &[&x, &visible_y(target + 2)]);
    assert_eq!(
        selected_text(&buffer).as_deref(),
        Some("line 101\nline 102\nline 103\n")
    );
    click.emit_by_name::<()>("cancel", &[&None::<gtk::gdk::EventSequence>]);
    motion.emit_by_name::<()>("motion", &[&x, &visible_y(target + 4)]);
    assert_eq!(
        selected_text(&buffer).as_deref(),
        Some("line 101\nline 102\nline 103\n")
    );

    // An unpaired release also ends the drag.
    click.emit_by_name::<()>("pressed", &[&1i32, &x, &visible_y(target)]);
    motion.emit_by_name::<()>("motion", &[&x, &visible_y(target + 1)]);
    assert_eq!(
        selected_text(&buffer).as_deref(),
        Some("line 101\nline 102\n")
    );
    click.emit_by_name::<()>(
        "unpaired-release",
        &[
            &x,
            &visible_y(target),
            &1u32,
            &None::<gtk::gdk::EventSequence>,
        ],
    );
    motion.emit_by_name::<()>("motion", &[&x, &visible_y(target + 3)]);
    assert_eq!(
        selected_text(&buffer).as_deref(),
        Some("line 101\nline 102\n")
    );
    window.window.destroy();
}

fn selected_text(buffer: &gtk::TextBuffer) -> Option<String> {
    let (start, end) = buffer.selection_bounds()?;
    Some(buffer.text(&start, &end, true).to_string())
}

pub(super) fn assert_toast(window: &AppWindow, kind: ToastKind, text: &str) {
    let toast = window.last_toast.borrow().as_ref().unwrap().clone();
    assert_eq!(
        toast.title().as_deref(),
        Some(crate::ui::toast::title(kind, text).as_str())
    );
    toast.dismiss();
}

fn assert_timestamp(text: &str) {
    assert_eq!(text.chars().count(), 16, "{text}");
    for (index, ch) in text.chars().enumerate() {
        match index {
            4 | 7 => assert_eq!(ch, '-', "{text}"),
            10 => assert_eq!(ch, ' ', "{text}"),
            13 => assert_eq!(ch, ':', "{text}"),
            _ => assert!(ch.is_ascii_digit(), "{text}"),
        }
    }
}

fn clipboard_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    fn descendants(root: &gtk::Widget) -> Vec<gtk::Widget> {
        let mut widgets = vec![root.clone()];
        let mut index = 0;
        while index < widgets.len() {
            let mut child = widgets[index].first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                widgets.push(widget);
            }
            index += 1;
        }
        widgets
    }
    fn select(view: &sourceview5::View, start: i32, end: i32) {
        view.grab_focus();
        let buffer = view.buffer();
        buffer.select_range(&buffer.iter_at_offset(start), &buffer.iter_at_offset(end));
    }
    fn clipboard_text(window: &AppWindow) -> String {
        gtk::glib::MainContext::default()
            .block_on(window.window.clipboard().read_text_future())
            .unwrap()
            .unwrap()
            .to_string()
    }
    let path = dir.join("clipboard.txt");
    std::fs::write(&path, "editor αβ\nsecond line\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("changed γδ\nsecond line\n");
    window.persist(None).unwrap();
    window.window.present();
    let buttons: Vec<gtk::Button> = descendants(window.window.upcast_ref())
        .into_iter()
        .filter_map(|widget| widget.downcast().ok())
        .collect();
    let copy = buttons
        .iter()
        .find(|button| button.icon_name().as_deref() == Some("edit-copy-symbolic"))
        .unwrap();
    let open = &window.open_button;
    assert_eq!(
        open.next_sibling().as_ref(),
        Some(copy.upcast_ref::<gtk::Widget>())
    );
    assert_eq!(
        copy.tooltip_text().as_deref(),
        Some("Copy Selected Text (Ctrl+C)")
    );
    assert!(!copy.gets_focus_on_click());
    let clock = std::time::Instant::now();
    window.active_tab().status_state.note_edit(
        clock - std::time::Duration::from_secs(5),
        std::time::SystemTime::now(),
    );

    select(&window.active_tab().editor_view, 8, 10);
    // Keyboard activation can focus the button without losing the source pane.
    copy.grab_focus();
    copy.emit_clicked();
    assert_eq!(copy.icon_name().as_deref(), Some("object-select-symbolic"));
    assert_eq!(clipboard_text(&window), "γδ");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 2 characters to clipboard",
    );
    wait_for(|| copy.icon_name().as_deref() == Some("edit-copy-symbolic"));
    assert_eq!(
        window
            .active_tab()
            .editor_buffer
            .selection_bounds()
            .map(|(a, b)| (a.offset(), b.offset())),
        Some((8, 10))
    );
    assert!(!window.active_tab().flags.dirty.get());

    // Copying the tab/title path uses the same checkmark feedback and no toast.
    window.last_toast.take();
    window.tab_popover_tab_id.set(Some(window.active_tab().id));
    window.copy_tab_file_name();
    assert_eq!(copy.icon_name().as_deref(), Some("object-select-symbolic"));
    assert_eq!(clipboard_text(&window), "clipboard.txt");
    assert!(window.last_toast.borrow().is_none());
    wait_for(|| copy.icon_name().as_deref() == Some("edit-copy-symbolic"));

    // Outside Diff Mode an empty editor selection selects and copies the whole
    // document, leaving it selected so the copied range is visible.
    select(&window.active_tab().editor_view, 0, 0);
    // Let the queued focus move settle before the button runs; otherwise the
    // focus change can clear the selection the button installs.
    wait_for(|| window.active_tab().editor_view.is_focus());
    copy.emit_clicked();
    assert_eq!(copy.icon_name().as_deref(), Some("object-select-symbolic"));
    assert_eq!(clipboard_text(&window), "changed γδ\nsecond line\n");
    assert_eq!(
        window
            .active_tab()
            .editor_buffer
            .selection_bounds()
            .map(|(a, b)| (a.offset(), b.offset())),
        Some((0, 23))
    );
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 23 characters (2 lines) to clipboard",
    );

    wait_for(|| copy.icon_name().as_deref() == Some("edit-copy-symbolic"));
    // An empty document selects nothing, so the warning, clipboard and icon
    // stay as they are.
    window.set_editor_text("");
    select(&window.active_tab().editor_view, 0, 0);
    window.window.clipboard().set_text("keep me");
    copy.emit_clicked();
    assert_toast(&window, ToastKind::Warning, "No selected text to copy!");
    assert_eq!(clipboard_text(&window), "keep me");
    assert_eq!(copy.icon_name().as_deref(), Some("edit-copy-symbolic"));
    window.set_editor_text("changed γδ\nsecond line\n");

    select(&window.active_tab().editor_view, 0, 1);
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "c");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 1 character to clipboard",
    );
    select(&window.active_tab().editor_view, 0, 11);
    copy.emit_clicked();
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 11 characters to clipboard",
    );
    select(
        &window.active_tab().editor_view,
        0,
        window.active_tab().editor_buffer.char_count(),
    );
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "changed γδ\nsecond line\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 23 characters (2 lines) to clipboard",
    );

    window.set_read_only(true);
    // The OS window title keeps the textual suffix, but the header label
    // and tab title drop it in favour of the padlock icon in both places.
    assert!(
        window
            .window
            .title()
            .is_some_and(|title| title.contains("(Read-Only)"))
    );
    assert!(!window.title_label.text().contains("(Read-Only)"));
    assert!(window.title_icon.get_visible());
    assert_eq!(
        window.title_icon.icon_name().as_deref(),
        Some("system-lock-screen-symbolic")
    );
    // The document is clean here, so the symbol-spacing rules give the
    // name two leading spaces in the label and the icon itself has no margin.
    assert!(window.title_label.text().starts_with("  clipboard.txt"));
    assert_eq!(window.title_icon.margin_end(), 0);
    assert!(!window.active_tab().page().title().contains("(Read-Only)"));
    assert_eq!(
        window
            .active_tab()
            .page()
            .icon()
            .and_downcast::<gio::ThemedIcon>()
            .and_then(|icon| icon.names().first().map(|s| s.to_string()))
            .as_deref(),
        Some("system-lock-screen-symbolic")
    );
    select(&window.active_tab().editor_view, 8, 10);
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "γδ");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 2 characters to clipboard",
    );
    // Read-only editors still select all when nothing is selected.
    select(&window.active_tab().editor_view, 0, 0);
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "changed γδ\nsecond line\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 23 characters (2 lines) to clipboard",
    );
    select(&window.active_tab().editor_view, 8, 10);
    window.set_read_only(false);
    assert!(
        window
            .window
            .title()
            .is_none_or(|title| !title.contains("(Read-Only)"))
    );
    assert!(!window.title_icon.get_visible());
    assert!(window.active_tab().page().icon().is_none());
    wait_for(|| copy.icon_name().as_deref() == Some("edit-copy-symbolic"));
    window.last_toast.take();
    window
        .active_tab()
        .editor_view
        .emit_by_name::<()>("copy-clipboard", &[]);
    assert_eq!(copy.icon_name().as_deref(), Some("object-select-symbolic"));
    assert_eq!(clipboard_text(&window), "γδ");
    assert!(
        window.last_toast.borrow().is_none(),
        "native Ctrl+C must not gain a toast"
    );
    wait_for(|| copy.icon_name().as_deref() == Some("edit-copy-symbolic"));

    window.enter_diff();
    select(window.diff().active_left_view(), 0, 7);
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "changed");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 7 characters to clipboard",
    );
    select(window.diff().active_right_view(), 0, 6);
    copy.grab_focus();
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "editor");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 6 characters to clipboard",
    );
    // With no selection in a Diff Mode pane, select-all and copy that pane
    // (never silently copy from the other pane's stale selection).
    select(window.diff().active_right_view(), 0, 0);
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "editor αβ\nsecond line\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 22 characters (2 lines) to clipboard",
    );

    // Native pane copies omit display-only markers and flash the icon too.
    wait_for(|| copy.icon_name().as_deref() == Some("edit-copy-symbolic"));
    let diff = window.diff();
    let left = diff.active_left_view();
    select(left, 0, 7);
    left.emit_by_name::<()>("copy-clipboard", &[]);
    assert_eq!(copy.icon_name().as_deref(), Some("object-select-symbolic"));
    assert_eq!(clipboard_text(&window), "changed");
    wait_for(|| copy.icon_name().as_deref() == Some("edit-copy-symbolic"));

    assert!(window.diff().left_view.buffer().has_selection());
    window.focus_relative(1);
    assert!(!window.diff().left_view.buffer().has_selection());
    assert!(!window.diff().right_view.buffer().has_selection());
    window.diff().inspect_button.emit_clicked();
    // Inline review highlighting is not a user text selection; with no
    // selection in inspection, select-all and copy the active inspection pane
    // rather than a hidden full-document view's selection.
    let hidden = window.diff().left_view.buffer();
    hidden.select_range(&hidden.start_iter(), &hidden.iter_at_offset(7));
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "changed γδ\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 11 characters to clipboard",
    );
    select(window.diff().active_left_view(), 8, 10);
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "γδ");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 2 characters to clipboard",
    );
    select(window.diff().active_right_view(), 7, 9);
    copy.grab_focus();
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "αβ");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 2 characters to clipboard",
    );
    window.diff().exit_button.emit_clicked();
    assert!(window.diff_active());
    assert!(
        !window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Close"));
    assert!(window.diff().exit_button.tooltip_text().is_none());
    window.diff().exit_button.emit_clicked();
    assert!(!window.diff_active());
    window.active_tab().editor_buffer.select_range(
        &window.active_tab().editor_buffer.iter_at_offset(8),
        &window.active_tab().editor_buffer.iter_at_offset(10),
    );
    copy.emit_clicked();
    assert_eq!(clipboard_text(&window), "γδ");
    assert_toast(
        &window,
        ToastKind::Success,
        "Copied 2 characters to clipboard",
    );
    assert_eq!(window.current_text(), "changed γδ\nsecond line\n");
    assert!(!window.active_tab().flags.dirty.get());
    assert_eq!(
        window
            .active_tab()
            .status_state
            .last_edit_text(clock)
            .as_deref(),
        Some("5 seconds ago")
    );
    window.window.destroy();
}

fn long_diff_scroll_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    fn settle() {
        let context = gtk::glib::MainContext::default();
        for _ in 0..40 {
            for _ in 0..100 {
                if !context.pending() {
                    break;
                }
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    fn assert_focus_visible(window: &AppWindow) {
        let tab = window.active_tab();
        let state = tab.diff_state.borrow();
        let session = state.as_ref().unwrap();
        let hunk = &session.diff().hunks[session.focus().unwrap()];
        for (view, line) in [
            (&window.diff().left_view, hunk.new_start),
            (&window.diff().right_view, hunk.old_start),
        ] {
            let iter = view.buffer().iter_at_line(line as i32).unwrap();
            let location = view.iter_location(&iter);
            let visible = view.visible_rect();
            assert!(
                location.y() >= visible.y() && location.y() < visible.y() + visible.height(),
                "hunk at line {line} (y={}) outside viewport {}..{}",
                location.y(),
                visible.y(),
                visible.y() + visible.height()
            );
        }
    }
    let baseline: String = (0..8000)
        .map(|i| {
            if i == 2000 {
                format!("line {i:05} {}\n", "x".repeat(400))
            } else {
                format!("line {i:05}\n")
            }
        })
        .collect();
    let live = baseline
        .replace(
            "line 02500\n",
            &format!("changed first\n{}", "extra line\n".repeat(80)),
        )
        .replace("line 06000\n", "changed second\n");
    let path = dir.join("long-scroll.md");
    std::fs::write(&path, &baseline).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text(&live);
    window.window.present();
    window.enter_diff();
    settle();
    window.focus_relative(1);
    settle();
    assert_focus_visible(&window);

    // Hunk navigation realigns both panes vertically and resets horizontal.
    let left_horizontal = window.diff().left_view.hadjustment().unwrap();
    let right_horizontal = window.diff().right_view.hadjustment().unwrap();
    left_horizontal.set_value(64.0);
    right_horizontal.set_value(48.0);
    assert!(left_horizontal.value() > 0.0);
    assert!(right_horizontal.value() > 0.0);
    window.focus_relative(1);
    settle();
    assert_eq!(left_horizontal.value(), 0.0);
    assert_eq!(right_horizontal.value(), 0.0);
    assert_focus_visible(&window);
    window.focus_relative(-1);
    settle();
    assert_focus_visible(&window);

    let live_changes = Rc::new(std::cell::Cell::new(0));
    let changes = live_changes.clone();
    window
        .diff()
        .left_view
        .buffer()
        .connect_changed(move |_| changes.set(changes.get() + 1));
    let largest_baseline_edit = Rc::new(std::cell::Cell::new(0usize));
    let largest = largest_baseline_edit.clone();
    window
        .diff()
        .right_view
        .buffer()
        .connect_delete_range(move |_, start, end| {
            largest.set(largest.get().max((end.offset() - start.offset()) as usize));
        });
    let largest = largest_baseline_edit.clone();
    window
        .diff()
        .right_view
        .buffer()
        .connect_insert_text(move |_, _, text| {
            largest.set(largest.get().max(text.chars().count()));
        });
    for _ in 0..3 {
        window.accept_focused();
        settle();
        assert_focus_visible(&window);
        window.undo_accept();
        settle();
        assert_focus_visible(&window);
    }
    // A newer Undo request must also win when Accept has not reached a frame yet.
    window.accept_focused();
    window.undo_accept();
    settle();
    assert_focus_visible(&window);
    assert_eq!(
        live_changes.get(),
        0,
        "Accept/Undo must not replace unchanged live text"
    );
    assert!(
        largest_baseline_edit.get() < 2000,
        "Accept/Undo must edit the changed baseline range, not replace the whole document"
    );
    // Full panes scroll independently after programmatic placement settles.
    let left = window.diff().left_view.vadjustment().unwrap();
    let right = window.diff().right_view.vadjustment().unwrap();
    let right_before = right.value();
    left.set_value(left.value() + 100.0);
    assert!(left.value() > right_before);
    assert!((right.value() - right_before).abs() < 1.0);
    let left_horizontal = window.diff().left_view.hadjustment().unwrap();
    let right_horizontal = window.diff().right_view.hadjustment().unwrap();
    let right_horizontal_before = right_horizontal.value();
    left_horizontal.set_value(left_horizontal.value() + 64.0);
    assert!(left_horizontal.value() > 0.0);
    assert!((right_horizontal.value() - right_horizontal_before).abs() < 1.0);
    window.diff().accept_all_button.emit_clicked();
    settle();
    window.undo_accept();
    settle();
    assert_focus_visible(&window);

    // The full views stay instantiated, populated and positioned throughout
    // inspection. A plain toggle must not edit their buffers or queue a scroll.
    let keys = (0..window.window.observe_controllers().n_items())
        .filter_map(|index| window.window.observe_controllers().item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-diff-keys"))
        .unwrap();
    let press = |key: gtk::gdk::Key| {
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[&key, &0u32, &gtk::gdk::ModifierType::empty()],
        )
    };
    window.focus_relative(1);
    settle();
    assert_focus_visible(&window);
    let full_buffers = [
        window.diff().left_view.buffer(),
        window.diff().right_view.buffer(),
    ];
    let toggle_edits = Rc::new(std::cell::Cell::new(0));
    for buffer in &full_buffers {
        let edits = toggle_edits.clone();
        buffer.connect_changed(move |_| edits.set(edits.get() + 1));
    }
    let visible_frames = Rc::new(std::cell::Cell::new(0));
    let frames = visible_frames.clone();
    let weak = Rc::downgrade(&window);
    let focus_guard = window.diff().root.add_tick_callback(move |_, _| {
        let Some(window) = weak.upgrade() else {
            return gtk::glib::ControlFlow::Break;
        };
        let full = window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .is_some_and(|session| !session.is_inspecting() && session.focus().is_some());
        if full && window.diff().panes_presented() {
            assert_focus_visible(&window);
            frames.set(frames.get() + 1);
        }
        gtk::glib::ControlFlow::Continue
    });
    let mut return_time = std::time::Duration::ZERO;
    for _ in 0..4 {
        let positions = [left.value(), right.value()];
        let scroll_requests = window.diff().full_scroll_requests();
        assert!(press(gtk::gdk::Key::Return));
        assert!(window.diff().panes_presented());
        assert_ne!(window.diff().active_left_view().buffer(), full_buffers[0]);
        assert_ne!(window.diff().active_right_view().buffer(), full_buffers[1]);
        assert_eq!(window.diff().left_view.buffer(), full_buffers[0]);
        assert_eq!(window.diff().right_view.buffer(), full_buffers[1]);
        assert!((left.value() - positions[0]).abs() < 1.0);
        assert!((right.value() - positions[1]).abs() < 1.0);
        wait_for(|| window.diff().panes_ready());
        let start = std::time::Instant::now();
        assert!(press(gtk::gdk::Key::Escape));
        return_time += start.elapsed();
        assert!(window.diff().panes_presented());
        assert!(
            window.diff().panes_ready(),
            "an unchanged return must not wait for placement frames"
        );
        assert_eq!(window.diff().active_left_view().buffer(), full_buffers[0]);
        assert_eq!(window.diff().active_right_view().buffer(), full_buffers[1]);
        assert_eq!(window.diff().full_scroll_requests(), scroll_requests);
        assert_eq!(toggle_edits.get(), 0);
        assert!((left.value() - positions[0]).abs() < 1.0);
        assert!((right.value() - positions[1]).abs() < 1.0);
        assert_focus_visible(&window);
        let frames_before = visible_frames.get();
        wait_for(|| visible_frames.get() > frames_before);
    }
    eprintln!(
        "8,000-line full-diff return: {:?} average; no buffer edits or scroll requests",
        return_time / 4
    );
    assert!(visible_frames.get() > 0);

    // Inspection navigation changes the return target, rather than restoring
    // the viewport saved for the previous hunk.
    assert!(press(gtk::gdk::Key::Return));
    assert!(press(gtk::gdk::Key::Up));
    assert!(press(gtk::gdk::Key::Escape));
    assert_focus_visible(&window);
    wait_for(|| window.diff().panes_ready());
    assert_focus_visible(&window);

    // Keep an intentionally off-centre viewport, including horizontal scroll,
    // rather than merely centring the same hunk again on every return.
    left.set_value(left.value() + 37.0);
    let horizontal = window.diff().left_view.hadjustment().unwrap();
    horizontal.set_value(64.0);
    assert!(horizontal.value() > 0.0);
    let positions = [left.value(), right.value(), horizontal.value()];
    assert_focus_visible(&window);
    assert!(press(gtk::gdk::Key::Return));
    wait_for(|| window.diff().panes_ready());
    assert!(press(gtk::gdk::Key::Escape));
    wait_for(|| window.diff().panes_ready());
    assert!((left.value() - positions[0]).abs() < 1.0);
    assert!((right.value() - positions[1]).abs() < 1.0);
    assert!((horizontal.value() - positions[2]).abs() < 1.0);

    // Accept and Undo can change baseline line coordinates during inspection.
    largest_baseline_edit.set(0);
    assert!(press(gtk::gdk::Key::Return));
    assert!(press(gtk::gdk::Key::Right));
    assert_eq!(
        live_changes.get(),
        0,
        "inspection accepts must retain the full live buffer"
    );
    assert!(press(gtk::gdk::Key::Escape));
    wait_for(|| window.diff().panes_ready());
    assert_focus_visible(&window);
    assert!(press(gtk::gdk::Key::Return));
    assert!(press(gtk::gdk::Key::Left));
    assert!(press(gtk::gdk::Key::Escape));
    wait_for(|| window.diff().panes_ready());
    assert_focus_visible(&window);

    // Superseded transition callbacks must not expose an obsolete viewport.
    assert!(
        largest_baseline_edit.get() < 2000,
        "inspection Accept/Undo must incrementally update the retained baseline"
    );
    for _ in 0..3 {
        assert!(press(gtk::gdk::Key::Return));
        assert!(press(gtk::gdk::Key::Escape));
    }
    wait_for(|| window.diff().panes_ready());
    assert_focus_visible(&window);
    focus_guard.remove();

    // User wheel scrolling immediately cancels an in-flight programmatic
    // scroll reset instead of being snapped back to 0.0.
    let diff = window.diff();
    diff.reset_scroll();
    assert!(!diff.panes_ready());
    let scroller = diff.full_scrollers()[0];
    let scroll_ctrl = (0..scroller.observe_controllers().n_items())
        .filter_map(|index| scroller.observe_controllers().item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerScroll>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-diff-pane-scroll"))
        .unwrap();
    let _ = scroll_ctrl.emit_by_name::<bool>("scroll", &[&0.0f64, &1.0f64]);
    assert!(diff.panes_ready());

    // Ctrl+End and Ctrl+Home on a diff pane move the hidden `insert` mark
    // alongside the viewport so a subsequent click never jumps back to an
    // earlier clicked line.
    let left_buf = diff.left_view.buffer();
    left_buf.place_cursor(&left_buf.iter_at_line(5).unwrap());
    let pane_keys = named_key_controller(diff.left_view.upcast_ref(), "based-diff-pane-keys");
    assert!(pane_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::End,
            &0u32,
            &gtk::gdk::ModifierType::CONTROL_MASK,
        ],
    ));
    wait_for(|| diff.panes_ready());
    assert_eq!(
        left_buf.iter_at_mark(&left_buf.get_insert()).offset(),
        left_buf.end_iter().offset(),
        "Ctrl+End must move the hidden insert mark to EOF"
    );
    assert!(
        left.value() > 0.0,
        "Ctrl+End must scroll the pane toward EOF"
    );
    assert!(pane_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Home,
            &0u32,
            &gtk::gdk::ModifierType::CONTROL_MASK,
        ],
    ));
    assert_eq!(
        left_buf.iter_at_mark(&left_buf.get_insert()).offset(),
        0,
        "Ctrl+Home must move the hidden insert mark to start"
    );
    assert!((left.value() - left.lower()).abs() < 1.0);

    window.window.destroy();
}

fn app_data_stack(dialog: &adw::Dialog) -> gtk::Stack {
    assert_eq!(dialog.title(), "Manage App");
    dialog
        .child()
        .unwrap()
        .downcast::<adw::ToastOverlay>()
        .unwrap()
        .child()
        .unwrap()
        .downcast::<adw::ToolbarView>()
        .unwrap()
        .content()
        .unwrap()
        .downcast::<gtk::Stack>()
        .unwrap()
}

pub(super) fn find_response_button(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    if let Some(button) = widget.downcast_ref::<gtk::Button>() {
        let matches = button.label().as_deref() == Some(label)
            || button
                .child()
                .and_then(|c| c.downcast::<gtk::Label>().ok())
                .is_some_and(|l| l.text() == label);
        if matches {
            return Some(button.clone());
        }
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(button) = find_response_button(&widget, label) {
            return Some(button);
        }
        child = widget.next_sibling();
    }
    None
}

fn named_key_controller(widget: &gtk::Widget, name: &str) -> gtk::EventControllerKey {
    let controllers = widget.observe_controllers();
    (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some(name))
        .unwrap_or_else(|| panic!("{name} key controller"))
}

fn find_spin_button(root: &gtk::Widget) -> Option<gtk::SpinButton> {
    if let Some(spin) = root.downcast_ref::<gtk::SpinButton>() {
        return Some(spin.clone());
    }
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(found) = find_spin_button(&widget) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

fn find_widget_with_class(root: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    if root.has_css_class(class) {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(found) = find_widget_with_class(&widget, class) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

fn gobject_cycles_scenario() {
    // About: the version button must not keep its ancestor toast overlay alive.
    let dialog = crate::ui::about_dialog::build_for_test();
    let child = dialog.child().expect("About dialog child");
    let version = find_widget_with_class(&child, "version-pill").expect("version button");
    let weak = version.downgrade();
    drop(version);
    drop(child);
    drop(dialog);
    assert!(
        weak.upgrade().is_none(),
        "the About dialog tree must be released"
    );

    // Status indicators: the click gestures must not keep their host labels alive.
    let bar = crate::ui::status_bar::StatusBar::editor();
    bar.set_baseline_diff_action("win.enter-diff");
    let diff = find_widget_with_class(bar.root.upcast_ref::<gtk::Widget>(), "baseline-diff")
        .expect("baseline diff indicator");
    let dot = find_widget_with_class(bar.root.upcast_ref::<gtk::Widget>(), "trailing-dot")
        .expect("status dot");
    let weak_diff = diff.downgrade();
    let weak = dot.downgrade();
    drop(diff);
    drop(dot);
    drop(bar);
    assert!(
        weak_diff.upgrade().is_none(),
        "the baseline diff indicator must be released"
    );
    assert!(weak.upgrade().is_none(), "the status dot must be released");

    // Diff line numbers: the query handler must not keep its renderer alive.
    let page = crate::ui::diff_page::DiffPage::new(crate::core::behavior::DEFAULT_TAB_WIDTH);
    let weak = page.left_renderer_weak();
    drop(page);
    assert!(
        weak.upgrade().is_none(),
        "the line-number renderer must be released"
    );
}

#[track_caller]
pub(super) fn wait_for(condition: impl Fn() -> bool) {
    use std::time::{Duration, Instant};

    let context = gtk::glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        for _ in 0..100 {
            if !context.pending() {
                break;
            }
            context.iteration(false);
        }
        if condition() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for UI state");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The text view parents its lazily created context-menu popover directly to
/// itself.
fn editor_context_menu(view: &sourceview5::View) -> Option<gtk::PopoverMenu> {
    let page = view.ancestor(gtk::Box::static_type())?;
    let mut child = page.first_child();
    while let Some(widget) = child {
        let next = widget.next_sibling();
        if let Ok(popover) = widget.downcast::<gtk::PopoverMenu>()
            && popover.widget_name() == "based-editor-context-menu"
        {
            return Some(popover);
        }
        child = next;
    }
    None
}

fn context_menu_model_button(root: &gtk::Widget, text: &str) -> Option<gtk::Widget> {
    let mut widgets = vec![root.clone()];
    while let Some(widget) = widgets.pop() {
        if widget.is_mapped()
            && widget.type_().name() == "GtkModelButton"
            && widget.property::<String>("text") == text
        {
            return Some(widget);
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            widgets.push(widget);
        }
    }
    None
}

fn open_editor_context_menu(window: &AppWindow) {
    assert!(
        window
            .active_tab()
            .editor_view
            .activate_action("menu.popup", None)
            .is_ok()
    );
    wait_for(|| {
        editor_context_menu(&window.active_tab().editor_view)
            .is_some_and(|popover| popover.is_mapped())
    });
}

fn close_editor_context_menu(window: &AppWindow) {
    let popover = editor_context_menu(&window.active_tab().editor_view).unwrap();
    popover.popdown();
    wait_for(|| !popover.is_visible());
}

fn transient_focus_scenario(app: &adw::Application, store: &BaselineStore) {
    fn descendants(root: &gtk::Widget) -> Vec<gtk::Widget> {
        let mut widgets = vec![root.clone()];
        let mut index = 0;
        while index < widgets.len() {
            let mut child = widgets[index].first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                widgets.push(widget);
            }
            index += 1;
        }
        widgets
    }

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    // Wait for the toplevel's initial Wayland configure and first frames
    // before opening a child popup programmatically.
    let frames = Rc::new(std::cell::Cell::new(0));
    let drawn = frames.clone();
    window.window.add_tick_callback(move |_, _| {
        drawn.set(drawn.get() + 1);
        if drawn.get() >= 3 {
            gtk::glib::ControlFlow::Break
        } else {
            gtk::glib::ControlFlow::Continue
        }
    });
    wait_for(|| frames.get() >= 3);
    let editor_focused = || {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(
                window
                    .active_tab()
                    .editor_view
                    .clone()
                    .upcast::<gtk::Widget>(),
            )
    };
    let menu = descendants(window.window.upcast_ref())
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::MenuButton>().ok())
        .find(|button| button.icon_name().as_deref() == Some("open-menu-symbolic"))
        .unwrap();
    assert!(menu.tooltip_text().is_none());
    // Automated popup calls have no real pointer/keyboard serial. Avoid a
    // Wayland input grab with serial 0; production menus retain autohide.
    menu.popover().unwrap().set_autohide(false);

    // Closing the menu with no selection restores editing focus.
    window.active_tab().editor_view.grab_focus();
    window.window.set_focus_visible(false);
    menu.popup();
    let main_popover = menu.popover().unwrap();
    wait_for(|| main_popover.is_mapped());
    assert!(main_popover.has_css_class("based-menu-popover"));
    let main_items = crate::ui::enabled_popover_menu_items(&main_popover);
    assert!(main_items.len() >= 2);
    wait_for(|| main_items[0].is_focus() && window.window.gets_focus_visible());
    let main_menu_keys = named_key_controller(main_popover.upcast_ref(), "based-main-menu-keys");
    assert!(main_menu_keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Down, &0u32, &gdk::ModifierType::empty()],
    ));
    assert!(main_items[1].is_focus());
    menu.popdown();
    wait_for(editor_focused);

    window.set_editor_text("");
    window.active_tab().flags.dirty.set(false);

    // Dismissing the unsaved-changes prompt restores editing focus.
    window
        .active_tab()
        .editor_buffer
        .insert_at_cursor("unsaved text");
    menu.grab_focus();
    window
        .window
        .lookup_action("close-tab")
        .unwrap()
        .activate(None);
    let dialog = window.window.visible_dialog().unwrap();
    dialog.close();
    wait_for(|| window.window.visible_dialog().is_none() && editor_focused());
    assert_eq!(window.current_text(), "unsaved text");
    assert!(window.active_tab().flags.dirty.get());

    // A menu action opening a dialog must keep that dialog's focus. On close,
    // Manage App returns focus to the editor.
    menu.popup();
    wait_for(|| menu.popover().unwrap().is_mapped());
    window
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    menu.popdown();
    let baselines = window.window.visible_dialog().unwrap();
    let stack = app_data_stack(&baselines);
    let baselines_page = stack.page(&stack.child_by_name("baselines").unwrap());
    assert_eq!(baselines_page.title().as_deref(), Some("Baselines"));
    assert!(stack.child_by_name("languages").is_none());
    assert!(stack.child_by_name("appearance").is_some());
    let behavior_page = stack.page(&stack.child_by_name("behavior").unwrap());
    assert_eq!(behavior_page.title().as_deref(), Some("Behavior"));
    assert_eq!(stack.pages().n_items(), 3);
    let page = stack.page(&stack.child_by_name("appearance").unwrap());
    assert_eq!(page.title().as_deref(), Some("Appearance"));
    assert!(page.icon_name().is_none());
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| focus.is_ancestor(&baselines))
    });
    baselines.close();
    wait_for(|| window.window.visible_dialog().is_none() && editor_focused());

    // Find chosen from the menu keeps its explicit focus target.
    menu.popup();
    wait_for(|| menu.popover().unwrap().is_mapped());
    window.window.lookup_action("find").unwrap().activate(None);
    menu.popdown();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window).is_some_and(|focus| {
            focus == window.active_tab().search_entry
                || focus.is_ancestor(&window.active_tab().search_entry)
        })
    });
    assert!(window.active_tab().search_bar.is_search_mode());
    window.active_tab().search_bar.set_search_mode(false);

    // Diff Mode returns to a visible pane, never to the hidden editor.
    let _ = window.ensure_diff_for_test();
    window.active_tab().stack.set_visible_child_name("diff");
    wait_for(|| window.diff().left_view.is_mapped());
    menu.grab_focus();
    menu.popup();
    wait_for(|| menu.popover().unwrap().is_mapped());
    menu.popdown();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(window.diff().left_view.clone().upcast::<gtk::Widget>())
    });
    window
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    window.window.visible_dialog().unwrap().close();
    wait_for(|| {
        window.window.visible_dialog().is_none()
            && gtk::prelude::GtkWindowExt::focus(&window.window)
                == Some(window.diff().left_view.clone().upcast::<gtk::Widget>())
    });
    window.window.destroy();
}

fn context_menu_focus_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());
    let editor_focused = || {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(
                window
                    .active_tab()
                    .editor_view
                    .clone()
                    .upcast::<gtk::Widget>(),
            )
    };

    window.window.set_focus_visible(false);
    assert!(
        window
            .active_tab()
            .editor_view
            .activate_action("menu.popup", None)
            .is_ok()
    );
    wait_for(|| {
        editor_context_menu(&window.active_tab().editor_view)
            .is_some_and(|popover| popover.is_mapped())
    });
    let context = editor_context_menu(&window.active_tab().editor_view).unwrap();
    assert!(context.has_css_class("based-menu-popover"));
    assert!(window.window.gets_focus_visible());
    let editor_items = crate::ui::enabled_popover_menu_items(&context);
    assert!(editor_items.len() >= 2);
    assert!(editor_items[0].is_focus());
    let editor_menu_keys = named_key_controller(context.upcast_ref(), "based-editor-menu-keys");
    let press_editor_key = |key: gdk::Key| {
        editor_menu_keys
            .emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()])
    };
    assert!(press_editor_key(gdk::Key::Down));
    assert!(editor_items[1].is_focus());
    assert!(press_editor_key(gdk::Key::Left));
    assert!(editor_items[0].is_focus());

    // Pressing Right on a submenu row opens it; pressing Left on its topmost
    // back row closes the submenu and returns focus to that submenu row.
    // The `< Insert` and `< Format` back rows append styled Alt+I / Alt+F hint
    // pills beside their titles.
    let find_hint_pill = |row: &gtk::Widget| -> Option<gtk::Label> {
        let mut child = row.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            if next.has_css_class("based-submenu-hint-pill") {
                return next.downcast::<gtk::Label>().ok();
            }
        }
        None
    };
    let insert_row = context_menu_model_button(context.upcast_ref(), "Insert").unwrap();
    insert_row.grab_focus();
    assert!(insert_row.is_focus());
    assert!(press_editor_key(gdk::Key::Right));
    let sub_items = crate::ui::enabled_popover_menu_items(&context);
    assert!(sub_items.len() >= 2);
    assert!(sub_items[0].is_focus());
    assert_eq!(
        find_hint_pill(&sub_items[0])
            .map(|l| l.text().to_string())
            .as_deref(),
        Some("Alt+I")
    );
    assert!(press_editor_key(gdk::Key::Right));
    assert!(sub_items[1].is_focus());
    assert!(press_editor_key(gdk::Key::Left));
    assert!(sub_items[0].is_focus());
    assert!(press_editor_key(gdk::Key::Left));
    assert!(insert_row.is_focus());
    assert!(window.window.gets_focus_visible());
    let format_row = context_menu_model_button(context.upcast_ref(), "Format").unwrap();
    format_row.grab_focus();
    assert!(press_editor_key(gdk::Key::Right));
    let format_sub_items = crate::ui::enabled_popover_menu_items(&context);
    assert_eq!(
        find_hint_pill(&format_sub_items[0])
            .map(|l| l.text().to_string())
            .as_deref(),
        Some("Alt+F")
    );
    assert!(press_editor_key(gdk::Key::Left));
    assert!(format_row.is_focus());
    context.popdown();
    // Keep focus outside the editor until the deferred restoration runs, as a
    // click-away leaves it. Without the hook it would stay on this button.
    window.open_button.grab_focus();
    assert!(!editor_focused());
    wait_for(editor_focused);

    // Alt+F opens the standalone Format menu (without `< Format`) anchored at
    // the caret, clears Alt-held UI, focuses the first formatting submenu, and
    // restores editor focus on close.
    let tab = window.active_tab();
    let format_shortcut =
        named_key_controller(tab.editor_view.upcast_ref(), "based-format-menu-shortcut");
    let press_alt_f = || {
        format_shortcut.emit_by_name::<bool>(
            "key-pressed",
            &[&gdk::Key::f, &0u32, &gdk::ModifierType::ALT_MASK],
        )
    };
    window.alt_keys.set((true, false));
    tab.status.set_alt_held(true);
    assert!(press_alt_f());
    let format_menu = tab.editor_format_menu.get().unwrap().popover.clone();
    wait_for(|| format_menu.is_mapped());
    assert_eq!(window.alt_keys.get(), (false, false));
    assert!(format_menu.has_css_class("based-menu-popover"));
    assert!(window.window.gets_focus_visible());
    let standalone_items = crate::ui::enabled_popover_menu_items(&format_menu);
    let standalone_labels: Vec<Option<String>> = standalone_items
        .iter()
        .map(|w| w.property::<Option<String>>("text"))
        .collect();
    assert!(!standalone_labels.contains(&Some("Format".to_string())));
    assert_eq!(
        standalone_labels.first().and_then(|s| s.as_deref()),
        Some("Edit Indentation")
    );
    assert!(standalone_items[0].is_focus());
    format_menu.popdown();
    window.open_button.grab_focus();
    assert!(!editor_focused());
    wait_for(editor_focused);

    // Alt+I and Alt+Ins open the standalone Insert menu (without `< Insert`)
    // anchored at the caret, clear Alt-held UI, focus Emoji, and restore editor
    // focus.
    let press_alt_i = || {
        format_shortcut.emit_by_name::<bool>(
            "key-pressed",
            &[&gdk::Key::i, &0u32, &gdk::ModifierType::ALT_MASK],
        )
    };
    for key in [gdk::Key::i, gdk::Key::Insert] {
        window.alt_keys.set((true, false));
        tab.status.set_alt_held(true);
        assert!(
            format_shortcut
                .emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::ALT_MASK],)
        );
        let insert_menu = tab.editor_insert_menu.get().unwrap().clone();
        wait_for(|| insert_menu.is_mapped());
        assert_eq!(window.alt_keys.get(), (false, false));
        assert!(insert_menu.has_css_class("based-menu-popover"));
        assert!(window.window.gets_focus_visible());
        let standalone_insert_items = crate::ui::enabled_popover_menu_items(&insert_menu);
        let standalone_insert_labels: Vec<Option<String>> = standalone_insert_items
            .iter()
            .map(|w| w.property::<Option<String>>("text"))
            .collect();
        assert!(!standalone_insert_labels.contains(&Some("Insert".to_string())));
        assert_eq!(
            standalone_insert_labels.first().and_then(|s| s.as_deref()),
            Some("Emoji")
        );
        assert!(standalone_insert_items[0].is_focus());
        insert_menu.popdown();
        window.open_button.grab_focus();
        assert!(!editor_focused());
        wait_for(editor_focused);
    }

    // Alt+Del, Alt+C, and Alt+Enter open standalone Trim Whitespace,
    // Change Case, and Wrap Lines menus when applicable, and stay closed when
    // their submenu has no enabled actions (e.g. empty buffer). Alt+Backspace
    // trims trailing whitespace directly instead of opening the Trim menu.
    let press_alt = |key: gdk::Key| {
        format_shortcut
            .emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::ALT_MASK])
    };
    tab.editor_buffer.set_text("");
    assert!(!press_alt(gdk::Key::Delete));
    assert!(!press_alt(gdk::Key::BackSpace));
    assert!(!press_alt(gdk::Key::c));
    assert!(!press_alt(gdk::Key::Return));
    assert!(!press_alt(gdk::Key::s));

    tab.editor_buffer.set_text("hello   \n");
    assert!(press_alt(gdk::Key::Delete));
    let trim_menu = tab.editor_trim_menu.get().unwrap().clone();
    wait_for(|| trim_menu.is_mapped());
    trim_menu.popdown();
    wait_for(editor_focused);
    assert!(press_alt(gdk::Key::BackSpace));
    assert_eq!(window.current_text(), "hello\n");
    assert!(!trim_menu.is_mapped());
    assert!(press_alt(gdk::Key::c));
    let change_case_menu = tab.editor_change_case_menu.get().unwrap().clone();
    wait_for(|| change_case_menu.is_mapped());
    change_case_menu.popdown();
    wait_for(editor_focused);
    assert!(press_alt(gdk::Key::Return));
    let wrap_menu = tab.editor_wrap_menu.get().unwrap().popover.clone();
    wait_for(|| wrap_menu.is_mapped());
    wrap_menu.popdown();
    wait_for(editor_focused);
    assert!(press_alt(gdk::Key::s));
    let sort_menu = tab.editor_sort_menu.get().unwrap().clone();
    wait_for(|| sort_menu.is_mapped());
    sort_menu.popdown();
    wait_for(editor_focused);

    // Alt+I and Alt+F are ignored in read-only mode (where `win.insert-menu`
    // and `win.format-menu` are also disabled) and when focus is outside the
    // editor.
    window.set_read_only(true);
    assert!(
        !window
            .lookup_simple_action("insert-menu")
            .unwrap()
            .is_enabled()
    );
    assert!(
        !window
            .lookup_simple_action("format-menu")
            .unwrap()
            .is_enabled()
    );
    assert!(!press_alt_i());
    assert!(!press_alt_f());
    while gtk::glib::MainContext::default().iteration(false) {}
    assert!(!tab.editor_insert_menu.get().unwrap().is_mapped());
    assert!(!format_menu.is_mapped());
    window.set_read_only(false);
    window.open_button.grab_focus();
    assert!(!editor_focused());
    assert!(!press_alt_i());
    assert!(!press_alt_f());
    while gtk::glib::MainContext::default().iteration(false) {}
    assert!(!tab.editor_insert_menu.get().unwrap().is_mapped());
    assert!(!format_menu.is_mapped());
    tab.editor_view.grab_focus();
    wait_for(editor_focused);

    window.set_explorer_folder(dir);
    let button = &window.explorer.folder_button;
    wait_for(|| button.is_mapped());
    let controllers = button.observe_controllers();
    let right_click = (0..controllers.n_items())
        .filter_map(|index| {
            controllers
                .item(index)?
                .downcast::<gtk::GestureClick>()
                .ok()
        })
        .find(|gesture| gesture.button() == gtk::gdk::BUTTON_SECONDARY)
        .unwrap();
    assert!(editor_focused());
    window.window.set_focus_visible(false);
    right_click.emit_by_name::<()>("pressed", &[&1_i32, &8.0_f64, &8.0_f64]);
    let folder_menu = std::iter::successors(button.first_child(), |widget| widget.next_sibling())
        .find_map(|widget| widget.downcast::<gtk::PopoverMenu>().ok())
        .unwrap();
    wait_for(|| folder_menu.is_mapped());
    assert!(folder_menu.has_css_class("based-menu-popover"));
    let folder_menu_keys =
        named_key_controller(folder_menu.upcast_ref(), "based-copy-path-menu-keys");
    let press_folder_key = |key: gdk::Key| {
        folder_menu_keys
            .emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()])
    };
    let copy_folder_name =
        context_menu_model_button(folder_menu.upcast_ref(), "Copy folder name").unwrap();
    let open_terminal =
        context_menu_model_button(folder_menu.upcast_ref(), "Open in Terminal").unwrap();
    assert!(copy_folder_name.is_focus());
    assert!(window.window.gets_focus_visible());
    assert!(press_folder_key(gdk::Key::Up));
    assert!(open_terminal.is_focus());
    assert!(press_folder_key(gdk::Key::Home));
    assert!(copy_folder_name.is_focus());
    folder_menu.popdown();
    button.grab_focus();
    assert!(!editor_focused());
    wait_for(editor_focused);
    window.window.destroy();
}

fn trim_whitespace_scenario(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());
    let buffer = window.active_tab().editor_buffer.clone();
    let leading = window
        .window
        .lookup_action("trim-leading-whitespace")
        .unwrap();
    let trailing = window
        .window
        .lookup_action("trim-trailing-whitespace")
        .unwrap();
    let blank_remove = window
        .window
        .lookup_action("trim-blank-lines-remove")
        .unwrap();
    let blank_strip = window
        .window
        .lookup_action("trim-blank-lines-strip")
        .unwrap();
    let submenu = window.window.lookup_action("trim-whitespace-menu").unwrap();

    let open_format_submenu = |context: &gtk::PopoverMenu| {
        let format_row = context_menu_model_button(context.upcast_ref(), "Format").unwrap();
        assert!(format_row.is_sensitive());
        assert!(format_row.activate());
        wait_for(|| context_menu_model_button(context.upcast_ref(), "Trim Whitespace").is_some());
    };

    // A clean document disables all four items and the submenu heading.
    window.set_editor_text("a\nb\n");
    open_editor_context_menu(&window);
    assert!(!leading.is_enabled());
    assert!(!trailing.is_enabled());
    assert!(!blank_remove.is_enabled());
    assert!(!blank_strip.is_enabled());
    assert!(!submenu.is_enabled());
    let context = editor_context_menu(&window.active_tab().editor_view).unwrap();
    open_format_submenu(&context);
    assert!(
        !context_menu_model_button(context.upcast_ref(), "Trim Whitespace")
            .unwrap()
            .is_sensitive()
    );
    close_editor_context_menu(&window);

    // A 0-byte document disables every trim item and the heading.
    window.set_editor_text("");
    open_editor_context_menu(&window);
    assert!(!leading.is_enabled());
    assert!(!trailing.is_enabled());
    assert!(!blank_remove.is_enabled());
    assert!(!blank_strip.is_enabled());
    assert!(!submenu.is_enabled());
    let context = editor_context_menu(&window.active_tab().editor_view).unwrap();
    open_format_submenu(&context);
    assert!(
        !context_menu_model_button(context.upcast_ref(), "Trim Whitespace")
            .unwrap()
            .is_sensitive()
    );
    close_editor_context_menu(&window);
    window.trim_blank_lines_remove();
    assert_eq!(window.current_text(), "");
    assert_toast(&window, ToastKind::Info, "No blank lines to remove");
    window.trim_blank_lines_strip();
    assert_toast(&window, ToastKind::Info, "No blank lines to strip");

    // A single-space document is one real blank line.
    window.set_editor_text(" ");
    open_editor_context_menu(&window);
    assert!(blank_remove.is_enabled());
    assert!(blank_strip.is_enabled());
    assert!(submenu.is_enabled());
    close_editor_context_menu(&window);
    blank_remove.activate(None);
    assert_eq!(window.current_text(), "");
    assert_toast(&window, ToastKind::Success, "1 blank line was removed");

    window.set_editor_text(" ");
    blank_strip.activate(None);
    assert_eq!(window.current_text(), "");
    assert_toast(
        &window,
        ToastKind::Success,
        "1 blank line was stripped of 1 whitespace character",
    );

    // Whole-document leading trim, success toast and one undo step.
    window.set_editor_text(" a\n  b\n");
    open_editor_context_menu(&window);
    assert!(leading.is_enabled());
    assert!(!trailing.is_enabled());
    assert!(submenu.is_enabled());
    let context = editor_context_menu(&window.active_tab().editor_view).unwrap();
    open_format_submenu(&context);
    assert!(
        context_menu_model_button(context.upcast_ref(), "Trim Whitespace")
            .unwrap()
            .is_sensitive()
    );
    close_editor_context_menu(&window);
    leading.activate(None);
    assert_eq!(window.current_text(), "a\nb\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "3 leading whitespace characters were removed",
    );
    undo_editor(&window);
    assert_eq!(window.current_text(), " a\n  b\n");

    // Whole-document trailing trim, success toast and one undo step.
    window.set_editor_text("a \nb \n");
    open_editor_context_menu(&window);
    assert!(!leading.is_enabled());
    assert!(trailing.is_enabled());
    assert!(submenu.is_enabled());
    close_editor_context_menu(&window);
    trailing.activate(None);
    assert_eq!(window.current_text(), "a\nb\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "2 trailing whitespace characters were removed",
    );
    undo_editor(&window);
    assert_eq!(window.current_text(), "a \nb \n");

    // Singular wording for each side.
    window.set_editor_text(" a\n");
    window.trim_leading_whitespace();
    assert_eq!(window.current_text(), "a\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "1 leading whitespace character was removed",
    );
    undo_editor(&window);
    assert_eq!(window.current_text(), " a\n");

    window.set_editor_text("a \n");
    window.trim_trailing_whitespace();
    assert_eq!(window.current_text(), "a\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "1 trailing whitespace character was removed",
    );
    undo_editor(&window);
    assert_eq!(window.current_text(), "a \n");

    // Blank lines can be removed entirely.
    window.set_editor_text("a\n\n \n b\n\nc\n");
    open_editor_context_menu(&window);
    assert!(blank_remove.is_enabled());
    assert!(blank_strip.is_enabled());
    assert!(submenu.is_enabled());
    close_editor_context_menu(&window);
    blank_remove.activate(None);
    assert_eq!(window.current_text(), "a\n b\nc\n");
    assert_toast(&window, ToastKind::Success, "3 blank lines were removed");
    undo_editor(&window);
    assert_eq!(window.current_text(), "a\n\n \n b\n\nc\n");

    // Blank lines can be stripped instead.
    window.set_editor_text("a\n   \n \nb\n");
    open_editor_context_menu(&window);
    assert!(blank_remove.is_enabled());
    assert!(blank_strip.is_enabled());
    close_editor_context_menu(&window);
    blank_strip.activate(None);
    assert_eq!(window.current_text(), "a\n\n\nb\n");
    assert_toast(
        &window,
        ToastKind::Success,
        "2 blank lines were stripped of 4 whitespace characters",
    );
    undo_editor(&window);
    assert_eq!(window.current_text(), "a\n   \n \nb\n");

    // Empty blank lines enable removal but not stripping.
    window.set_editor_text("a\n\nb\n");
    open_editor_context_menu(&window);
    assert!(blank_remove.is_enabled());
    assert!(!blank_strip.is_enabled());
    assert!(submenu.is_enabled());
    close_editor_context_menu(&window);

    // A selection limits the target lines for both sides.
    window.set_editor_text(" a \n b \n c \n");
    buffer.select_range(
        &buffer.iter_at_line(0).unwrap(),
        &buffer.iter_at_line(1).unwrap(),
    );
    open_editor_context_menu(&window);
    assert!(leading.is_enabled());
    assert!(trailing.is_enabled());
    assert!(submenu.is_enabled());
    close_editor_context_menu(&window);
    leading.activate(None);
    assert_eq!(window.current_text(), "a \n b \n c \n");
    undo_editor(&window);
    assert_eq!(window.current_text(), " a \n b \n c \n");

    buffer.select_range(
        &buffer.iter_at_line(0).unwrap(),
        &buffer.iter_at_line(1).unwrap(),
    );
    open_editor_context_menu(&window);
    close_editor_context_menu(&window);
    trailing.activate(None);
    assert_eq!(window.current_text(), " a\n b \n c \n");

    // A selection also limits blank-line removal.
    window.set_editor_text("a\n\nb\n\nc\n");
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    open_editor_context_menu(&window);
    assert!(blank_remove.is_enabled());
    assert!(!blank_strip.is_enabled());
    assert!(submenu.is_enabled());
    close_editor_context_menu(&window);
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    blank_remove.activate(None);
    assert_eq!(window.current_text(), "a\nb\n\nc\n");
    undo_editor(&window);
    assert_eq!(window.current_text(), "a\n\nb\n\nc\n");

    // …and blank-line stripping.
    window.set_editor_text("a\n  \nb\n \nc\n");
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    open_editor_context_menu(&window);
    assert!(blank_remove.is_enabled());
    assert!(blank_strip.is_enabled());
    close_editor_context_menu(&window);
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    blank_strip.activate(None);
    assert_eq!(window.current_text(), "a\n\nb\n \nc\n");

    // Trailing-only selection keeps the submenu enabled.
    window.set_editor_text("a \nb\nc \n");
    buffer.select_range(
        &buffer.iter_at_line(0).unwrap(),
        &buffer.iter_at_line(1).unwrap(),
    );
    open_editor_context_menu(&window);
    assert!(!leading.is_enabled());
    assert!(trailing.is_enabled());
    assert!(submenu.is_enabled());
    close_editor_context_menu(&window);

    // A selection with no leading, trailing or blank-line whitespace disables
    // every item and the heading.
    window.set_editor_text("a \nb\nc \n");
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    open_editor_context_menu(&window);
    assert!(!leading.is_enabled());
    assert!(!trailing.is_enabled());
    assert!(!blank_remove.is_enabled());
    assert!(!blank_strip.is_enabled());
    assert!(!submenu.is_enabled());
    close_editor_context_menu(&window);

    // Direct invocation still reports each no-op. Restore the selection
    // because closing a programmatically opened popup may move focus.
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    window.trim_leading_whitespace();
    assert_toast(&window, ToastKind::Info, "No leading whitespace to remove");
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    window.trim_trailing_whitespace();
    assert_eq!(window.current_text(), "a \nb\nc \n");
    assert_toast(&window, ToastKind::Info, "No trailing whitespace to remove");
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    window.trim_blank_lines_remove();
    assert_toast(&window, ToastKind::Info, "No blank lines to remove");
    buffer.select_range(
        &buffer.iter_at_line(1).unwrap(),
        &buffer.iter_at_line(2).unwrap(),
    );
    window.trim_blank_lines_strip();
    assert_toast(&window, ToastKind::Info, "No blank lines to strip");

    // Read-only disables both actions and the heading, and does nothing.
    window.set_editor_text(" a \n");
    window.set_read_only(true);
    open_editor_context_menu(&window);
    assert!(!leading.is_enabled());
    assert!(!trailing.is_enabled());
    assert!(!blank_remove.is_enabled());
    assert!(!blank_strip.is_enabled());
    assert!(!submenu.is_enabled());
    close_editor_context_menu(&window);
    window.trim_leading_whitespace();
    window.trim_trailing_whitespace();
    window.trim_blank_lines_remove();
    window.trim_blank_lines_strip();
    assert_eq!(window.current_text(), " a \n");
    window.set_read_only(false);

    // Diff Mode does nothing.
    let _ = window.ensure_diff_for_test();
    window.active_tab().stack.set_visible_child_name("diff");
    window.trim_leading_whitespace();
    window.trim_trailing_whitespace();
    window.trim_blank_lines_remove();
    window.trim_blank_lines_strip();
    assert_eq!(window.current_text(), " a \n");
    window.active_tab().stack.set_visible_child_name("editor");

    // Change Case submenu: disabled on empty document, operates on the whole
    // document when nothing is selected (preserving cursor without selecting),
    // operates on selection when present (keeping selection), single undo step,
    // read-only disabled; Select All disabled when whole buffer selected.
    let change_case_menu = window.window.lookup_action("change-case-menu").unwrap();
    let cc_upper = window.window.lookup_action("change-case-upper").unwrap();
    let cc_lower = window.window.lookup_action("change-case-lower").unwrap();
    let cc_toggle = window.window.lookup_action("change-case-toggle").unwrap();
    let cc_title = window.window.lookup_action("change-case-title").unwrap();

    window.set_editor_text("");
    open_editor_context_menu(&window);
    assert!(!change_case_menu.is_enabled());
    assert!(!cc_upper.is_enabled());
    close_editor_context_menu(&window);

    window.set_editor_text("hello world\n");
    let buffer = &window.active_tab().editor_buffer;
    buffer.place_cursor(&buffer.iter_at_offset(3));
    open_editor_context_menu(&window);
    assert!(change_case_menu.is_enabled());
    assert!(cc_upper.is_enabled());
    assert!(cc_lower.is_enabled());
    assert!(cc_toggle.is_enabled());
    assert!(cc_title.is_enabled());
    let context = editor_context_menu(&window.active_tab().editor_view).unwrap();
    assert!(
        context_menu_model_button(context.upcast_ref(), "Select All")
            .unwrap()
            .is_sensitive()
    );
    close_editor_context_menu(&window);

    cc_upper.activate(None);
    assert_eq!(window.current_text(), "HELLO WORLD\n");
    assert!(!buffer.has_selection());
    assert_eq!(buffer.cursor_position(), 3);
    window
        .active_tab()
        .editor_view
        .activate_action("text.undo", None)
        .unwrap();
    assert_eq!(window.current_text(), "hello world\n");

    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    open_editor_context_menu(&window);
    assert!(
        !context_menu_model_button(context.upcast_ref(), "Select All")
            .unwrap()
            .is_sensitive()
    );
    close_editor_context_menu(&window);

    buffer.select_range(&buffer.iter_at_offset(0), &buffer.iter_at_offset(5));
    cc_upper.activate(None);
    assert_eq!(window.current_text(), "HELLO world\n");
    assert_eq!(window.active_tab().selection_offsets(), Some((0, 5)));
    cc_lower.activate(None);
    assert_eq!(window.current_text(), "hello world\n");
    cc_title.activate(None);
    assert_eq!(window.current_text(), "Hello world\n");
    cc_toggle.activate(None);
    assert_eq!(window.current_text(), "hELLO world\n");
    window
        .active_tab()
        .editor_view
        .activate_action("text.undo", None)
        .unwrap();
    assert_eq!(window.current_text(), "Hello world\n");

    window.set_read_only(true);
    open_editor_context_menu(&window);
    assert!(!change_case_menu.is_enabled());
    assert!(!cc_upper.is_enabled());
    close_editor_context_menu(&window);
    window.set_read_only(false);

    // Wrap Lines submenu: disabled on empty/read-only documents, inline Max
    // Width row edits without auto-applying, clicking Max Width or activating
    // the width button wraps and remembers the width for the session, single
    // undo step, selection expands to touched lines, and Unwrap joins paragraphs.
    let pump = || while gtk::glib::MainContext::default().iteration(false) {};
    let wrap_menu = window.window.lookup_action("wrap-lines-menu").unwrap();
    let unwrap_action = window.window.lookup_action("unwrap-lines").unwrap();

    window.set_editor_text("");
    open_editor_context_menu(&window);
    assert!(!wrap_menu.is_enabled());
    assert!(!unwrap_action.is_enabled());
    close_editor_context_menu(&window);

    let sample = "  one two three four five\n\nalpha beta gamma delta\n";
    window.set_editor_text(sample);
    open_editor_context_menu(&window);
    assert!(wrap_menu.is_enabled());
    assert!(unwrap_action.is_enabled());
    let active_tab = window.active_tab();
    let ctx_wrap_row = &active_tab.editor_context_menu.get().unwrap().wrap_width_row;
    assert_eq!(ctx_wrap_row.width(), 80);

    // Stepping or setting the width does not wrap until applied.
    ctx_wrap_row.step(-1);
    pump();
    assert_eq!(ctx_wrap_row.width(), 79);
    assert_eq!(window.current_text(), sample);

    // Clicking the width button focuses it without wrapping.
    ctx_wrap_row.value_button.emit_clicked();
    pump();
    assert_eq!(window.current_text(), sample);

    // Valid width wraps, remembers 12 for the session, and undoes as one step.
    let tab = window.active_tab();
    let ctx_menu = tab.editor_context_menu.get().unwrap();
    ctx_menu.wrap_width_row.set_width(12);
    window.apply_wrap_from_row(&ctx_menu.wrap_width_row, &ctx_menu.popover);
    pump();
    assert_eq!(
        window.current_text(),
        "  one two\n  three four\n  five\n\nalpha beta\ngamma delta\n"
    );
    open_editor_context_menu(&window);
    assert_eq!(
        window
            .active_tab()
            .editor_context_menu
            .get()
            .unwrap()
            .wrap_width_row
            .width(),
        12
    );
    close_editor_context_menu(&window);

    // Unwrap joins paragraphs back together, preserving indentation & blank lines.
    unwrap_action.activate(None);
    assert_eq!(window.current_text(), sample);
    window
        .active_tab()
        .editor_view
        .activate_action("text.undo", None)
        .unwrap();
    assert_eq!(
        window.current_text(),
        "  one two\n  three four\n  five\n\nalpha beta\ngamma delta\n"
    );
    window
        .active_tab()
        .editor_view
        .activate_action("text.undo", None)
        .unwrap();
    assert_eq!(window.current_text(), sample);

    // Partial-line selection expands to touched lines only.
    let buffer = &window.active_tab().editor_buffer;
    let line2_start = buffer.iter_at_line(2).unwrap();
    let mut line2_mid = line2_start;
    line2_mid.forward_chars(5);
    buffer.select_range(&line2_start, &line2_mid);
    open_editor_context_menu(&window);
    let tab = window.active_tab();
    let ctx_menu = tab.editor_context_menu.get().unwrap();
    window.apply_wrap_from_row(&ctx_menu.wrap_width_row, &ctx_menu.popover);
    pump();
    assert_eq!(
        window.current_text(),
        "  one two three four five\n\nalpha beta\ngamma delta\n"
    );

    window.set_read_only(true);
    open_editor_context_menu(&window);
    assert!(!wrap_menu.is_enabled());
    assert!(!unwrap_action.is_enabled());
    close_editor_context_menu(&window);
    window.set_read_only(false);

    window.window.destroy();
}

fn plain_text_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let assert_plain_text = |window: &Rc<AppWindow>| {
        assert!(window.active_tab().editor_buffer.language().is_none());
        assert!(!window.active_tab().editor_buffer.is_highlight_syntax());
        for view in window.ensure_diff_for_test().views() {
            let buffer = view.buffer().downcast::<sourceview5::Buffer>().unwrap();
            assert!(buffer.language().is_none());
            assert!(!buffer.is_highlight_syntax());
        }
    };

    // Untitled: no language and no syntax highlighting.
    let window = AppWindow::with_store(app, store.clone());
    assert_plain_text(&window);

    // An extension that GtkSourceView could recognize still opens as plain text.
    let rust = dir.join("plain.rs");
    std::fs::write(&rust, "fn main() { println!(\"plain\"); }\n").unwrap();
    AppWindow::open_path(&window, &rust);
    assert_plain_text(&window);
    assert_eq!(
        window.current_text(),
        "fn main() { println!(\"plain\"); }\n"
    );
    assert_eq!(
        window.active_tab().editor_buffer.cursor_position(),
        0,
        "a newly opened file starts at the top"
    );

    // Markdown is plain text too; headings and emphasis are not styled.
    let markdown = dir.join("plain.md");
    std::fs::write(&markdown, "# Title\n\n* emphasis * and `code`\n").unwrap();
    AppWindow::open_path(&window, &markdown);
    assert_plain_text(&window);
    assert_eq!(window.active_tab().editor_buffer.cursor_position(), 0);
    window.window.destroy();
}

fn spelling_scenario(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());
    let tab = window.active_tab();
    let buffer = tab.editor_buffer.clone();

    // Off by default: a misspelled selection never gets a Spelling submenu.
    window.set_editor_text("  teh  ");
    buffer.select_range(&buffer.iter_at_offset(0), &buffer.iter_at_offset(7));
    open_editor_context_menu(&window);
    let context = editor_context_menu(&tab.editor_view).unwrap();
    assert!(context_menu_model_button(context.upcast_ref(), "Spelling").is_none());
    close_editor_context_menu(&window);

    // Selecting a language makes suggestions available for the next menu.
    window
        .apply_behavior(Behavior {
            spell_check_language: Some("en_US".to_string()),
            ..Behavior::default()
        })
        .unwrap();
    open_editor_context_menu(&window);
    let spelling_row = context_menu_model_button(context.upcast_ref(), "Spelling")
        .expect("Spelling submenu for a misspelled selection");
    assert_eq!(
        crate::ui::enabled_popover_menu_items(&context)
            .last()
            .cloned(),
        Some(spelling_row.clone())
    );
    let has_hint_pill = |row: &gtk::Widget| -> Option<String> {
        let mut child = row.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            if next.has_css_class("based-submenu-hint-pill") {
                return next
                    .downcast::<gtk::Label>()
                    .ok()
                    .map(|label| label.text().to_string());
            }
        }
        None
    };
    assert_eq!(has_hint_pill(&spelling_row), None);
    assert!(spelling_row.activate());
    wait_for(|| context_menu_model_button(context.upcast_ref(), "the").is_some());
    let spelling_header = crate::ui::enabled_popover_menu_items(&context)
        .into_iter()
        .find(|row| row.has_css_class("title"))
        .expect("Spelling submenu back row");
    assert_eq!(has_hint_pill(&spelling_header).as_deref(), Some("F12"));
    let suggestion =
        context_menu_model_button(context.upcast_ref(), "the").expect("English suggestion");
    assert!(suggestion.activate());
    wait_for(|| !context.is_visible());
    // Only the trimmed word is replaced; surrounding whitespace is preserved
    // and the cursor lands immediately after the replacement.
    assert_eq!(window.current_text(), "  the  ");
    assert_eq!(buffer.cursor_position(), 5);
    assert!(!buffer.has_selection());
    window.settle_dirty();
    assert!(tab.flags.dirty.get());
    undo_editor(&window);
    assert_eq!(window.current_text(), "  teh  ");

    // A correctly spelled word has no submenu, and neither does a multi-word
    // selection.
    window.set_editor_text("the");
    buffer.select_range(&buffer.iter_at_offset(0), &buffer.iter_at_offset(3));
    open_editor_context_menu(&window);
    assert!(context_menu_model_button(context.upcast_ref(), "Spelling").is_none());
    close_editor_context_menu(&window);
    window.set_editor_text("teh word");
    buffer.select_range(&buffer.iter_at_offset(0), &buffer.iter_at_offset(8));
    open_editor_context_menu(&window);
    assert!(context_menu_model_button(context.upcast_ref(), "Spelling").is_none());
    close_editor_context_menu(&window);

    // Read-only tabs and Markdown Preview never offer spelling actions.
    window.set_editor_text("teh");
    window.set_read_only(true);
    buffer.select_range(&buffer.iter_at_offset(0), &buffer.iter_at_offset(3));
    open_editor_context_menu(&window);
    assert!(context_menu_model_button(context.upcast_ref(), "Spelling").is_none());
    close_editor_context_menu(&window);
    window.set_read_only(false);
    buffer.select_range(&buffer.iter_at_offset(0), &buffer.iter_at_offset(3));
    assert!(tab.spelling_candidate().is_some());
    window.enter_markdown_preview_for(&tab);
    assert!(tab.markdown_active());
    assert!(tab.spelling_candidate().is_none());
    let markdown_menu = tab.markdown.borrow().as_ref().unwrap().context_menu.clone();
    assert!(context_menu_model_button(markdown_menu.upcast_ref(), "Spelling").is_none());
    window.leave_markdown_preview_for(&tab);

    // F12 / Shift+F12 jump forward/backward between unrecognized words,
    // wrapping around, skipping URLs/identifiers, and opening/reusing the
    // top-right Spelling popover when suggestions exist.
    window.set_editor_text("good teh word recieve https://example.com/baad snake_case camelCase");
    buffer.place_cursor(&buffer.start_iter());
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(buffer.text(&start, &end, false), "teh");
    let spelling_menu = tab.editor_spelling_menu.get().unwrap().clone();
    wait_for(|| spelling_menu.is_visible());
    assert!(
        context_menu_model_button(spelling_menu.upcast_ref(), "the").is_some(),
        "standalone Spelling popover should show suggestions for teh"
    );
    fn has_spelling_add_button(widget: &gtk::Widget) -> bool {
        if let Some(button) = widget.downcast_ref::<gtk::Button>()
            && button.has_css_class("based-spelling-add-button")
            && button.label().as_deref() == Some("+")
        {
            return true;
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            if has_spelling_add_button(&next) {
                return true;
            }
        }
        false
    }
    assert!(
        has_spelling_add_button(spelling_menu.upcast_ref()),
        "standalone Spelling popover should show + (Add) button beside the current word"
    );
    // The current-word label is non-focusable, and initial focus lands on
    // the top suggestion rather than the word itself or the `+` button.
    let first_spelling_item = crate::ui::enabled_popover_menu_items(&spelling_menu)
        .into_iter()
        .find(|item| item.css_name() == "modelbutton")
        .expect("first suggestion item in Spelling popover");
    assert_eq!(
        first_spelling_item
            .property::<Option<String>>("text")
            .as_deref(),
        Some("the")
    );
    let main_context = gtk::glib::MainContext::default();
    while main_context.pending() {
        main_context.iteration(false);
    }
    let before_visible = spelling_menu.is_visible();
    assert!(
        before_visible,
        "Spelling popover closed before advancing from teh"
    );
    // Focus moving into the popover can drop the editor selection (seen on
    // headless X11 without an accessibility bus); advancing must still start
    // after the word the popover is showing instead of re-finding it.
    buffer.place_cursor(&buffer.iter_at_offset(5));
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(
        buffer.text(&start, &end, false),
        "recieve",
        "selection=({}, {}), before_visible={before_visible}, after_visible={}, target={:?}",
        start.offset(),
        end.offset(),
        spelling_menu.is_visible(),
        tab.spelling_target.borrow(),
    );
    assert!(spelling_menu.is_visible());
    wait_for(|| context_menu_model_button(spelling_menu.upcast_ref(), "receive").is_some());
    // Wraps past skipped URL/identifier tokens back to "teh".
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(buffer.text(&start, &end, false), "teh");
    // Previous wraps back to "recieve".
    let before_visible = spelling_menu.is_visible();
    window
        .window
        .lookup_action("previous-misspelled-word")
        .unwrap()
        .activate(None);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(
        buffer.text(&start, &end, false),
        "recieve",
        "selection=({}, {}), before_visible={before_visible}, after_visible={}, target={:?}",
        start.offset(),
        end.offset(),
        spelling_menu.is_visible(),
        tab.spelling_target.borrow(),
    );
    tab.hide_spelling_menu();
    wait_for(|| !spelling_menu.is_visible());
    wait_for(|| tab.editor_view.is_focus());
    // With a misspelled word already selected and the popover hidden, F12
    // opens the popover for that selection instead of advancing.
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    wait_for(|| spelling_menu.is_visible());
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(buffer.text(&start, &end, false), "recieve");
    assert_eq!(
        tab.spelling_target
            .borrow()
            .as_ref()
            .map(|t| t.word.as_str()),
        Some("recieve")
    );
    // Pressing F12 again while the popover is open advances normally.
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(buffer.text(&start, &end, false), "teh");
    tab.hide_spelling_menu();
    wait_for(|| !spelling_menu.is_visible());

    // Focus moving into the Spelling popover can drop the editor selection;
    // accepting a suggestion still replaces the stored target word, records
    // one undo step without disturbing earlier history, and undo restores it.
    window.set_editor_text("");
    buffer.begin_user_action();
    buffer.insert_at_cursor("teh");
    buffer.end_user_action();
    tab.begin_editor_action();
    buffer.insert_at_cursor(" word");
    buffer.end_user_action();
    buffer.place_cursor(&buffer.start_iter());
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    wait_for(|| spelling_menu.is_visible());
    buffer.place_cursor(&buffer.iter_at_offset(3));
    window
        .window
        .lookup_action("spelling-suggestion")
        .unwrap()
        .activate(Some(&"the".to_variant()));
    wait_for(|| !spelling_menu.is_visible());
    assert_eq!(window.current_text(), "the word");
    assert_eq!(tab.editor_history_availability(), (true, false));
    undo_editor(&window);
    assert_eq!(window.current_text(), "teh word");
    assert_eq!(tab.editor_history_availability(), (true, true));
    undo_editor(&window);
    assert_eq!(window.current_text(), "teh");
    assert_eq!(tab.editor_history_availability(), (true, true));
    undo_editor(&window);
    assert_eq!(window.current_text(), "");
    assert_eq!(tab.editor_history_availability(), (false, true));

    // F12 selects its target with a buffer mark move; the custom undo
    // action must remain enabled so the first Ctrl+Z/Undo undoes the
    // preceding edit instead of being swallowed as a disabled action.
    window.set_editor_text("Nanzen-ji");
    buffer.place_cursor(&buffer.end_iter());
    buffer.begin_user_action();
    buffer.insert_at_cursor("'s");
    buffer.end_user_action();
    buffer.place_cursor(&buffer.start_iter());
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    wait_for(|| spelling_menu.is_visible());
    tab.hide_spelling_menu();
    wait_for(|| !spelling_menu.is_visible());
    wait_for(|| tab.editor_view.is_focus());
    buffer.place_cursor(&buffer.start_iter());
    assert_eq!(window.current_text(), "Nanzen-ji's");
    undo_editor(&window);
    assert_eq!(window.current_text(), "Nanzen-ji");

    // Read-only tab: no-op.
    window.set_read_only(true);
    buffer.place_cursor(&buffer.start_iter());
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    assert!(buffer.selection_bounds().is_none());
    assert!(!spelling_menu.is_visible());
    window.set_read_only(false);

    // Switching spelling off removes the submenu again and disables F12 navigation.
    window
        .apply_behavior(Behavior {
            spell_check_language: None,
            ..Behavior::default()
        })
        .unwrap();
    buffer.place_cursor(&buffer.start_iter());
    window.last_toast.replace(None);
    window
        .window
        .lookup_action("next-misspelled-word")
        .unwrap()
        .activate(None);
    assert!(buffer.selection_bounds().is_none());
    assert_toast(&window, ToastKind::Warning, "Spell Check Language is Off");
    window.last_toast.replace(None);
    window
        .window
        .lookup_action("previous-misspelled-word")
        .unwrap()
        .activate(None);
    assert!(buffer.selection_bounds().is_none());
    assert_toast(&window, ToastKind::Warning, "Spell Check Language is Off");
    window.last_toast.replace(None);
    window
        .window
        .lookup_action("edit-personal-dictionary")
        .unwrap()
        .activate(None);
    assert_toast(&window, ToastKind::Warning, "Spell Check Language is Off");
    open_editor_context_menu(&window);
    assert!(context_menu_model_button(context.upcast_ref(), "Spelling").is_none());
    close_editor_context_menu(&window);

    window.window.destroy();
}

fn editor_top_right_alignment_scenario(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());
    window
        .apply_behavior(Behavior {
            spell_check_language: Some("en_US".to_string()),
            ..Behavior::default()
        })
        .unwrap();
    let second = window.new_tab_and_select();
    wait_for(|| {
        second.editor_page.width() > 0
            && second.editor_page.width() == window.tab_view.width()
            && second.editor_page.height() > 0
    });
    let buffer = &second.editor_buffer;
    buffer.set_text("teh");
    buffer.place_cursor(&buffer.start_iter());

    let scrollbar_thin = || {
        second
            .editor_scroller
            .vscrollbar()
            .has_css_class("based-thin-scrollbar")
    };
    let scrollbar_restored =
        || !scrollbar_thin() && second.editor_scroller.vscrollbar().can_target();
    assert!(scrollbar_restored());
    let open_spelling = || {
        buffer.place_cursor(&buffer.start_iter());
        window
            .window
            .lookup_action("next-misspelled-word")
            .unwrap()
            .activate(None);
        wait_for(|| second.is_spelling_menu_visible());
        wait_for(|| second.editor_spelling_menu.get().unwrap().width() > 0);
        wait_for(scrollbar_thin);
    };
    let close_spelling = || {
        second.hide_spelling_menu();
        wait_for(|| !second.is_spelling_menu_visible());
        window.alt_keys.set((false, false));
        window.update_tab_history_overlay_visibility();
        wait_for(scrollbar_restored);
    };
    let assert_aligned = |label: &str| {
        window.alt_keys.set((true, false));
        window.update_tab_history_overlay_visibility();
        wait_for(|| window.tab_history_overlay.revealer.reveals_child());
        let bounds = || {
            (
                popover_visible_rect(second.editor_spelling_menu.get().unwrap(), &window.window),
                window
                    .tab_history_overlay
                    .revealer
                    .compute_bounds(&window.window)
                    .expect("history revealer bounds"),
            )
        };
        wait_for(|| {
            let (popover, revealer) = bounds();
            let popover_right = popover.x() + popover.width();
            let revealer_right = revealer.x() + revealer.width();
            (popover_right - revealer_right).abs() < 0.01
                && (popover.y() - revealer.y()).abs() < 0.01
        });
        let (popover, revealer) = bounds();
        let popover_right = popover.x() + popover.width();
        let revealer_right = revealer.x() + revealer.width();
        assert_eq!(
            popover_right, revealer_right,
            "top-right horizontal alignment ({label})"
        );
        assert_eq!(
            popover.y(),
            revealer.y(),
            "top-right vertical alignment ({label})"
        );
        assert_eq!(
            second.editor_page.width() as f32 - revealer_right,
            super::tab::EDITOR_END_INSET as f32,
            "shared right inset ({label})"
        );
        let page_top = second
            .editor_page
            .compute_bounds(&window.window)
            .expect("editor page bounds")
            .y();
        let expected_top = page_top
            + super::tab::editor_top_offset(&second.search_bar) as f32
            + super::tab::EDITOR_TOP_INSET as f32;
        assert_eq!(revealer.y(), expected_top, "shared top inset ({label})");
        assert!(
            revealer.y()
                >= page_top
                    + second.search_bar.height() as f32
                    + super::tab::EDITOR_TOP_INSET as f32,
            "controls clear the search bar ({label})"
        );
        assert!(scrollbar_thin(), "scrollbar thin ({label})");
    };

    // Without the search bar both top-right corners share the inset.
    open_spelling();
    assert_aligned("no search");
    close_spelling();

    // Opening the search bar moves both below it and keeps them aligned.
    second.search_bar.set_search_mode(true);
    wait_for(|| search_bar_settled(&second.search_bar));
    wait_for(|| second.search_bar.height() > 0);
    open_spelling();
    assert_aligned("search open");
    close_spelling();

    // The Alt overlay alone also thins the scrollbar and restores it.
    window.alt_keys.set((true, false));
    window.update_tab_history_overlay_visibility();
    wait_for(|| window.tab_history_overlay.revealer.reveals_child());
    wait_for(scrollbar_thin);
    assert!(scrollbar_thin());
    window.alt_keys.set((false, false));
    window.update_tab_history_overlay_visibility();
    wait_for(scrollbar_restored);
    assert!(scrollbar_restored());

    // Expanding the Replace row updates the shared offset after allocation.
    let search_height = second.search_bar.height();
    second.search_controls.replace_toggle.set_active(true);
    wait_for(|| second.search_bar.height() > search_height);
    open_spelling();
    assert_aligned("replace open");
    close_spelling();

    // Markdown Preview and process-log scrollbars follow the same rule.
    window.enter_markdown_preview_for(&second);
    assert!(second.markdown_active());
    let markdown_scrollbar = second.markdown_page().unwrap().scroller().vscrollbar();
    assert!(!markdown_scrollbar.has_css_class("based-thin-scrollbar"));
    window.alt_keys.set((true, false));
    window.update_tab_history_overlay_visibility();
    wait_for(|| window.tab_history_overlay.revealer.reveals_child());
    wait_for(|| markdown_scrollbar.has_css_class("based-thin-scrollbar"));
    assert!(markdown_scrollbar.can_target());
    window.alt_keys.set((false, false));
    window.update_tab_history_overlay_visibility();
    wait_for(|| !markdown_scrollbar.has_css_class("based-thin-scrollbar"));
    assert!(markdown_scrollbar.can_target());
    window.leave_markdown_preview_for(&second);
    wait_for(|| !second.markdown_active());

    second.set_process_log_active(true);
    assert!(second.process_log_active());
    let log_scrollbar = second.process_log_view().unwrap().scroller.vscrollbar();
    assert!(!log_scrollbar.has_css_class("based-thin-scrollbar"));
    window.alt_keys.set((true, false));
    window.update_tab_history_overlay_visibility();
    wait_for(|| window.tab_history_overlay.revealer.reveals_child());
    wait_for(|| log_scrollbar.has_css_class("based-thin-scrollbar"));
    assert!(log_scrollbar.can_target());
    window.alt_keys.set((false, false));
    window.update_tab_history_overlay_visibility();
    wait_for(|| !log_scrollbar.has_css_class("based-thin-scrollbar"));
    assert!(log_scrollbar.can_target());
    second.set_process_log_active(false);

    window.window.destroy();
}

/// Whether `search_bar`'s internal revealer has finished matching its target
/// open/closed state.
fn search_bar_settled(search_bar: &gtk::SearchBar) -> bool {
    search_bar
        .first_child()
        .and_then(|child| child.downcast::<gtk::Revealer>().ok())
        .is_none_or(|revealer| revealer.is_child_revealed() == search_bar.is_search_mode())
}

/// Visible bounds of a mapped `GtkPopover` in `window` content coordinates,
/// accounting for the popup surface position and shadow margins.
fn popover_visible_rect(
    popover: &gtk::PopoverMenu,
    window: &adw::ApplicationWindow,
) -> gtk::graphene::Rect {
    use gdk::prelude::PopupExt;

    let surface = popover.surface().expect("mapped popover surface");
    let popup = surface.downcast::<gdk::Popup>().expect("gdk popup surface");
    let (wx, wy) = window.surface_transform();
    let (px, py) = popover.surface_transform();
    let x = popup.position_x() as f32 - wx as f32 + px as f32;
    let y = popup.position_y() as f32 - wy as f32 + py as f32;
    gtk::graphene::Rect::new(x, y, popover.width() as f32, popover.height() as f32)
}

fn undo_editor(window: &AppWindow) {
    window
        .active_tab()
        .editor_view
        .activate_action("text.undo", None)
        .unwrap();
}

fn editor_history_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    let first = window.active_tab();
    let buffer = &first.editor_buffer;
    let type_text = |text: &str| {
        buffer.begin_user_action();
        buffer.insert_at_cursor(text);
        buffer.end_user_action();
    };
    type_text("é");
    type_text("猫");

    let second = window.new_tab_and_select();
    second.editor_buffer.insert_at_cursor("other tab");
    undo_editor(&window);
    assert!(second.current_text().is_empty());
    assert_eq!(first.current_text(), "é猫");
    window.tab_view.set_selected_page(first.page());
    undo_editor(&window);
    assert!(first.current_text().is_empty());
    first
        .editor_view
        .activate_action("text.redo", None)
        .unwrap();
    assert_eq!(first.current_text(), "é猫");

    // Keep the orientation of both selections across a grouped replacement.
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    first.begin_editor_action();
    buffer.delete_selection(true, true);
    buffer.insert_at_cursor("x");
    buffer.select_range(&buffer.end_iter(), &buffer.start_iter());
    buffer.end_user_action();
    undo_editor(&window);
    assert_eq!(first.current_text(), "é猫");
    assert_eq!(buffer.cursor_position(), 0);
    assert_eq!(first.selection_offsets(), Some((0, 2)));
    first
        .editor_view
        .activate_action("text.redo", None)
        .unwrap();
    assert_eq!(first.current_text(), "x");
    assert_eq!(buffer.cursor_position(), 1);
    assert_eq!(first.selection_offsets(), Some((0, 1)));

    // Saving retains both directions, and a new edit after Undo forks redo.
    undo_editor(&window);
    window
        .persist_for(
            &first,
            Some(&crate::core::fsutil::SaveTarget::observe(&dir.join("history.md")).unwrap()),
        )
        .unwrap();
    assert_eq!(first.editor_history_availability(), (true, true));
    buffer.place_cursor(&buffer.end_iter());
    type_text("!");
    assert_eq!(first.editor_history_availability(), (true, false));
    buffer.place_cursor(&buffer.start_iter());
    buffer.place_cursor(&buffer.end_iter());
    type_text("?");
    undo_editor(&window);
    assert_eq!(first.current_text(), "é猫!");
    undo_editor(&window);
    assert_eq!(first.current_text(), "é猫");
    window.settle_dirty();
    assert!(!first.flags.dirty.get());

    first.set_editor_text("different text");
    assert_eq!(first.editor_history_availability(), (false, false));
    window.window.destroy();
}

fn document_state_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());

    // An emptied untitled document has nothing to save.
    window.active_tab().editor_buffer.insert_at_cursor("x");
    assert!(window.active_tab().flags.dirty.get());
    assert!(window.window.has_css_class(theme::DIRTY_CLASS));
    window.active_tab().editor_buffer.set_text("");
    assert!(!window.active_tab().flags.dirty.get());
    assert!(!window.window.has_css_class(theme::DIRTY_CLASS));

    // Loading a document clears the last-edit stamp; typing sets it.
    let path = dir.join("state.md");
    std::fs::write(&path, "alpha beta gamma\n").unwrap();
    AppWindow::open_path(&window, &path);
    assert!(!window.active_tab().status_state.has_edit());
    window.active_tab().editor_buffer.insert_at_cursor("x");
    assert!(window.active_tab().status_state.has_edit());
    window.update_last_edit();

    // Both kinds of save clear the last-edit stamp until the next edit.
    window.persist(Some(&dir.join("state-saved.md"))).unwrap();
    assert!(!window.active_tab().status_state.has_edit());
    window.active_tab().editor_buffer.insert_at_cursor("y");
    assert!(window.active_tab().status_state.has_edit());
    window.persist(None).unwrap();
    assert!(!window.active_tab().status_state.has_edit());
    AppWindow::open_path(&window, &path);
    assert!(!window.active_tab().status_state.has_edit());

    // Undoing back to the saved text makes a file-backed document clean.
    assert!(!window.active_tab().flags.dirty.get());
    window.active_tab().editor_buffer.insert_at_cursor("y");
    window.settle_dirty();
    assert!(window.active_tab().flags.dirty.get());
    undo_editor(&window);
    window.settle_dirty();
    assert!(!window.active_tab().flags.dirty.get());

    // Equal character counts still require exact text comparison.
    let original = window.current_text();
    let replacement = original.replacen("alpha", "omega", 1);
    assert_ne!(original, replacement);
    assert_eq!(original.chars().count(), replacement.chars().count());
    window.active_tab().editor_buffer.set_text(&replacement);
    window.settle_dirty();
    assert!(window.active_tab().flags.dirty.get());
    window.active_tab().editor_buffer.set_text(&original);
    window.settle_dirty();
    assert!(!window.active_tab().flags.dirty.get());

    // The actual idle callback coalesces edits and clears the pending flag.
    window.active_tab().editor_buffer.insert_at_cursor("z");
    undo_editor(&window);
    assert!(window.active_tab().flags.dirty.get());
    assert!(window.active_tab().flags.dirty_check_pending.get());
    let context = gtk::glib::MainContext::default();
    while window.active_tab().flags.dirty_check_pending.get() {
        context.iteration(false);
    }
    assert!(!window.active_tab().flags.dirty.get());
    window.window.destroy();
}

fn save_external_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use std::time::SystemTime;

    use crate::core::pending::ExternalCheck;

    let path = dir.join("save-external.txt");
    std::fs::write(&path, "disk one\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.active_tab().editor_buffer.set_text("local edit\n");
    // A timestamp-only change is harmless even when the editor has a draft.
    let file = std::fs::File::open(&path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
    window.check_external(ExternalCheck::Focus);
    assert!(window.window.visible_dialog().is_none());
    assert!(window.active_tab().flags.dirty.get());
    assert!(!window.active_tab().doc.borrow().disk_timestamp_changed());
    file.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1))
        .unwrap();
    window.last_toast.borrow_mut().take();
    window.save_then(None);
    assert!(window.window.visible_dialog().is_none());
    assert!(window.last_toast.borrow().is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "local edit\n");

    window.set_editor_text("keep another draft\n");
    std::fs::write(&path, "disk two\n").unwrap();
    window
        .active_tab()
        .doc
        .borrow_mut()
        .set_last_mtime(Some(SystemTime::UNIX_EPOCH));
    window.window.present();

    window.save_then(None);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert!(dialog.body().contains("Saving now"));
    assert!(dialog.has_response("cancel"));
    assert!(dialog.has_response("overwrite"));
    find_response_button(dialog.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert!(!window.active_tab().flags.external_dialog_open.get());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "disk two\n");
    assert!(window.active_tab().doc.borrow().disk_timestamp_changed());

    // Save As to the current path must use the same overwrite guard.
    window.save_as_path(&path, None);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    find_response_button(dialog.upcast_ref(), "Overwrite")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "keep another draft\n"
    );
    assert!(!window.active_tab().doc.borrow().disk_timestamp_changed());

    std::fs::remove_file(&path).unwrap();
    window.set_editor_text("draft after removal\n");
    window.save_then(None);
    wait_for(|| window.window.visible_dialog().is_some());
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(dialog.heading().as_deref(), Some("Could not save"));
    assert!(dialog.body().contains("The current file is unavailable"));
    assert!(!path.exists());
    assert_eq!(window.current_text(), "draft after removal\n");
    dialog.force_close();
    wait_for(|| window.window.visible_dialog().is_none());
    window.window.destroy();
}
fn quit_sequential_tabs_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let f1 = dir.join("quit-seq-1.txt");
    let f2 = dir.join("quit-seq-2.txt");
    std::fs::write(&f1, "one\n").unwrap();
    std::fs::write(&f2, "two\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();

    // Tab 1: clean file with accepted diff review.
    AppWindow::open_path(&window, &f1);
    window.create_baseline();
    window.set_editor_text("ONE\n");
    window.active_tab().flags.dirty.set(true);
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    window.accept_focused();
    assert!(window.has_accepted_diff());

    // Tab 2: dirty file.
    AppWindow::open_path(&window, &f2);
    window.active_tab().editor_buffer.insert_at_cursor("dirty ");
    assert!(window.active_tab().flags.dirty.get());

    // Tab 3: clean untitled tab.
    window.new_tab_and_select();
    assert_eq!(window.tab_view.n_pages(), 3);

    // Quit steps sequentially: first Tab 1 (reviewing), then Tab 2 (dirty).
    assert!(gtk::prelude::WidgetExt::activate_action(&window.window, "win.quit", None).is_ok());
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        dialog.heading().as_deref(),
        Some("Discard accepted changes?")
    );
    assert!(dialog.body().contains("continue quitting?"));
    // Discarding Tab 1 closes Tab 1 and immediately prompts Tab 2.
    find_response_button(dialog.upcast_ref(), "Discard and Quit")
        .unwrap()
        .emit_clicked();
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .and_then(|d| d.downcast::<adw::AlertDialog>().ok())
            .is_some_and(|d| d.is_mapped() && d.heading().as_deref() == Some("Save changes?"))
    });
    // Cancelling on Tab 2 aborts Quit, leaving Tab 2 open (and Tab 1 already closed).
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    find_response_button(dialog.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert!(window.window.is_visible());
    assert_eq!(window.tab_view.n_pages(), 2);

    // Quitting again prompts Tab 2; discarding finishes closing the window.
    assert!(gtk::prelude::WidgetExt::activate_action(&window.window, "win.quit", None).is_ok());
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    find_response_button(dialog.upcast_ref(), "Discard Changes")
        .unwrap()
        .emit_clicked();
    wait_for(|| app.windows().is_empty());
}

fn quit_save_failure_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("quit-save-failure.txt");
    std::fs::write(&path, "saved").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    window.open_path(&path);
    window.active_tab().editor_buffer.set_text("unsaved draft");
    std::fs::remove_file(path).unwrap();

    window.request_close_window();
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window.window.visible_dialog().unwrap();
    find_response_button(dialog.upcast_ref(), "Save")
        .unwrap()
        .emit_clicked();
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .is_some_and(|dialog| {
                dialog.is_mapped() && dialog.heading().as_deref() == Some("Could not save")
            })
    });
    assert!(!window.close_state.get().is_closing_window());
    assert_eq!(window.current_text(), "unsaved draft");
    window.window.visible_dialog().unwrap().force_close();
    wait_for(|| window.window.visible_dialog().is_none());

    window.request_close_window();
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window.window.visible_dialog().unwrap();
    find_response_button(dialog.upcast_ref(), "Discard Changes")
        .unwrap()
        .emit_clicked();
    wait_for(|| app.windows().is_empty());
}

fn close_tab_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("close-tab.txt");
    std::fs::write(&path, "hello\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    AppWindow::open_path(&window, &path);
    window.active_tab().editor_buffer.insert_at_cursor("dirty ");
    assert!(window.active_tab().flags.dirty.get());

    // Ctrl+W on a dirty tab prompts Save / Discard Changes / Cancel.
    assert!(
        gtk::prelude::WidgetExt::activate_action(&window.window, "win.close-tab", None).is_ok()
    );
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(dialog.heading().as_deref(), Some("Save changes?"));
    find_response_button(dialog.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(window.tab_view.n_pages(), 1);
    assert!(window.active_tab().flags.dirty.get());

    // Discarding closes the last tab and spawns a fresh empty untitled tab.
    assert!(
        gtk::prelude::WidgetExt::activate_action(&window.window, "win.close-tab", None).is_ok()
    );
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    find_response_button(dialog.upcast_ref(), "Discard Changes")
        .unwrap()
        .emit_clicked();
    wait_for(|| {
        window.window.visible_dialog().is_none()
            && window.active_tab().doc.borrow().path().is_none()
    });
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.current_text(), "");
    assert!(!window.active_tab().flags.dirty.get());

    window.window.destroy();
}

fn tab_open_and_new_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let f1 = dir.join("tab-first.txt");
    let f2 = dir.join("tab-second.txt");
    std::fs::write(&f1, "first\n").unwrap();
    std::fs::write(&f2, "second\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    assert_eq!(window.tab_view.n_pages(), 1);

    // Opening a file reuses the initial untouched empty untitled tab.
    AppWindow::finish_open_dialog(&window, Some(f1.clone()));
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.current_text(), "first\n");

    // Opening a second file creates a new tab without disturbing the first.
    window.active_tab().editor_buffer.insert_at_cursor("dirty ");
    AppWindow::finish_open_dialog(&window, Some(f2.clone()));
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_eq!(window.current_text(), "second\n");

    // New File (Ctrl+N) opens a fresh untitled tab without prompting.
    window.new_button.emit_clicked();
    assert_eq!(window.tab_view.n_pages(), 3);
    assert!(window.active_tab().doc.borrow().path().is_none());
    assert_eq!(window.current_text(), "");

    // Next/Previous tab actions cycle through tabs.
    window.select_relative_tab(1);
    assert_eq!(window.current_text(), "dirty first\n");
    window.select_relative_tab(-1);
    assert_eq!(window.current_text(), "");

    window.window.destroy();
}

fn title_menu_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("title-menu.md");
    std::fs::write(&path, "title\n").unwrap();
    let other_path = dir.join("title-menu-other.md");
    std::fs::write(&other_path, "other\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());

    // A sole untitled tab has no title tooltip or menu.
    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);
    assert!(window.title_label.tooltip_text().is_none());
    assert!(!window.open_active_tab_menu_at_title_point(1.0, 1.0));
    assert!(!window.tab_popover.is_visible());

    AppWindow::open_path(&window, &path);
    let canonical = path.canonicalize().unwrap();
    let canonical_text = canonical.display().to_string();

    assert_eq!(
        window.title_label.tooltip_text().as_deref(),
        Some(canonical_text.as_str())
    );

    // Right-clicking the header title opens the full tab header context menu
    // for the active tab, suppresses the title tooltip while showing, and
    // returns focus to the editor on dismissal.
    window.tab_popover.set_autohide(false);
    let editor_focused = || {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(
                window
                    .active_tab()
                    .editor_view
                    .clone()
                    .upcast::<gtk::Widget>(),
            )
    };
    window.active_tab().editor_view.grab_focus();
    assert!(editor_focused());
    window.window.set_focus_visible(false);
    let tab_menu_ready = || {
        context_menu_model_button(window.tab_popover.upcast_ref(), "Copy file name").is_some()
            && context_menu_model_button(window.tab_popover.upcast_ref(), "Copy full path")
                .is_some()
    };
    assert!(window.open_active_tab_menu_at_title_point(1.0, 1.0));
    wait_for(|| window.tab_popover.is_visible());
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(tab_menu_ready);
    assert_popover_fits_vertically(window.window.upcast_ref(), window.tab_popover.upcast_ref());
    // Reopening the exact same menu must also fit without vertical scrolling
    // even when `vadj.upper` does not change between opens.
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());
    assert!(window.open_active_tab_menu_at_title_point(1.0, 1.0));
    wait_for(|| window.tab_popover.is_visible());
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(tab_menu_ready);
    assert_popover_fits_vertically(window.window.upcast_ref(), window.tab_popover.upcast_ref());
    assert!(window.tab_popover.has_css_class("based-menu-popover"));
    assert_eq!(
        window.tab_popover_tab_id.get(),
        Some(window.active_tab().id)
    );
    let copy_file_name =
        context_menu_model_button(window.tab_popover.upcast_ref(), "Copy file name").unwrap();
    let copy_full_path =
        context_menu_model_button(window.tab_popover.upcast_ref(), "Copy full path").unwrap();
    assert!(
        context_menu_model_button(window.tab_popover.upcast_ref(), "Open folder in sidebar")
            .is_some()
    );
    assert!(copy_file_name.is_focus());
    assert!(window.window.gets_focus_visible());
    let tab_keys = named_key_controller(window.tab_popover.upcast_ref(), "based-tab-menu-keys");
    assert!(tab_keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Down, &0u32, &gdk::ModifierType::empty()],
    ));
    assert!(copy_full_path.is_focus());
    assert!(window.title_label.tooltip_text().is_none());
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());
    wait_for(editor_focused);
    assert_eq!(
        window.title_label.tooltip_text().as_deref(),
        Some(canonical_text.as_str())
    );

    window.active_tab().editor_view.grab_focus();
    window.last_toast.take();
    assert!(window.open_active_tab_menu_at_title_point(1.0, 1.0));
    wait_for(|| window.tab_popover.is_visible());
    window
        .window
        .lookup_action("copy-tab-file-name")
        .unwrap()
        .activate(None);
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());
    wait_for(editor_focused);
    let copied = gtk::glib::MainContext::default()
        .block_on(window.window.clipboard().read_text_future())
        .unwrap()
        .unwrap();
    assert_eq!(copied, "title-menu.md");
    assert!(
        window.last_toast.borrow().is_none(),
        "copying the file name must not show a toast"
    );

    window.active_tab().editor_view.grab_focus();
    window.last_toast.take();
    assert!(window.open_active_tab_menu_at_title_point(1.0, 1.0));
    wait_for(|| window.tab_popover.is_visible());
    window
        .window
        .lookup_action("copy-tab-full-path")
        .unwrap()
        .activate(None);
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());
    wait_for(editor_focused);
    let copied = gtk::glib::MainContext::default()
        .block_on(window.window.clipboard().read_text_future())
        .unwrap()
        .unwrap();
    assert_eq!(copied, canonical_text);
    assert!(
        window.last_toast.borrow().is_none(),
        "copying the full path must not show a toast"
    );

    // With another clean saved tab open, an untitled active tab still opens
    // the tab context menu from the title bar with "Close other saved tabs".
    AppWindow::open_path(&window, &other_path);
    window.window.lookup_action("new").unwrap().activate(None);
    assert!(window.active_tab().doc.borrow().path().is_none());
    assert!(window.title_label.tooltip_text().is_none());
    assert_eq!(window.title_label.label().as_str(), "Untitled");
    assert!(window.open_active_tab_menu_at_title_point(1.0, 1.0));
    wait_for(|| window.tab_popover.is_visible());
    assert!(context_menu_model_button(window.tab_popover.upcast_ref(), "Copy file name").is_none());
    assert!(
        context_menu_model_button(window.tab_popover.upcast_ref(), "Close other saved tabs")
            .is_some()
    );
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());

    window.window.destroy();
}

fn startup_tab_bar_scroll_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    // Open enough tabs before presenting the window so the tab bar overflows,
    // mirroring session restoration or opening many files at startup.
    for i in 0..20 {
        let path = dir.join(format!("startup-scroll-tab-{i:02}.md"));
        std::fs::write(&path, format!("tab {i}\n")).unwrap();
        AppWindow::open_path(&window, &path);
    }
    let last_page = window.tab_view.nth_page(window.tab_view.n_pages() - 1);
    window.tab_view.set_selected_page(&last_page);

    window.window.present();
    window.schedule_scroll_active_tab_into_view();
    gtk::test_widget_wait_for_draw(&window.window);

    let active_tab_visible = || {
        if !window.tab_bar.is_overflowing() {
            return false;
        }
        let Some(tab_widget) = super::find_tab_widget(window.tab_bar.upcast_ref(), &last_page)
        else {
            return false;
        };
        let Some(scrolled) =
            super::find_ancestor_scrolled_window(&tab_widget, window.tab_bar.upcast_ref())
        else {
            return false;
        };
        let Some(bounds) = tab_widget.compute_bounds(&scrolled) else {
            return false;
        };
        let visible_width = scrolled.width() as f32;
        visible_width > 0.0
            && bounds.width() > 0.0
            && scrolled.hadjustment().value() > 0.0
            && bounds.x() >= -1.0
            && bounds.x() + bounds.width() <= visible_width + 1.0
    };
    wait_for(active_tab_visible);

    // Scroll the tab bar back to the far left so the active tab is off-screen,
    // then choose the active tab from the tab switcher menu and verify it
    // scrolls back into view.
    let tab_widget = super::find_tab_widget(window.tab_bar.upcast_ref(), &last_page).unwrap();
    let scrolled =
        super::find_ancestor_scrolled_window(&tab_widget, window.tab_bar.upcast_ref()).unwrap();
    scrolled.hadjustment().set_value(0.0);
    wait_for(|| {
        tab_widget
            .compute_bounds(&scrolled)
            .is_some_and(|b| b.x() + b.width() > scrolled.width() as f32 + 1.0)
    });
    let active_id = window.active_tab().id;
    window.select_tab_from_menu(active_id);
    wait_for(active_tab_visible);
    let wait_scroll_done = || {
        wait_for(|| {
            window
                .tab_scroll_animation
                .borrow()
                .as_ref()
                .is_none_or(|a| a.state() != adw::AnimationState::Playing)
        });
    };
    wait_scroll_done();

    // Selecting an off-screen middle tab leaves a 6px margin from the clipped
    // edge (both when scrolling right and when scrolling left).
    let middle_page = window.tab_view.nth_page(window.tab_view.n_pages() / 2);
    let middle_widget = super::find_tab_widget(window.tab_bar.upcast_ref(), &middle_page).unwrap();
    scrolled.hadjustment().set_value(0.0);
    wait_for(|| {
        middle_widget
            .compute_bounds(&scrolled)
            .is_some_and(|b| b.x() + b.width() > scrolled.width() as f32 + 1.0)
    });
    window.tab_view.set_selected_page(&middle_page);
    wait_scroll_done();
    wait_for(|| {
        middle_widget
            .compute_bounds(&scrolled)
            .is_some_and(|b| b.x() + b.width() <= scrolled.width() as f32 - 5.0)
    });

    // Scroll to the far right so the middle tab is off-screen to the left,
    // then re-select it from the menu and verify the 6px left margin.
    let adj = scrolled.hadjustment();
    let max_scroll = (adj.upper() - adj.page_size()).max(adj.lower());
    adj.set_value(max_scroll);
    wait_for(|| {
        middle_widget
            .compute_bounds(&scrolled)
            .is_some_and(|b| b.x() < -1.0)
    });
    let middle_id = window.active_tab().id;
    window.select_tab_from_menu(middle_id);
    wait_scroll_done();
    wait_for(|| {
        middle_widget
            .compute_bounds(&scrolled)
            .is_some_and(|b| b.x() >= 5.0)
    });

    // Scrolling back to the first tab lands all the way at 0 (no leftover
    // scroll offset from tabbox padding).
    let first_page = window.tab_view.nth_page(0);
    window.tab_view.set_selected_page(&first_page);
    wait_scroll_done();
    wait_for(|| adj.value() <= 0.5);

    // Opening a brand-new tab at the end (e.g. User Guide via F1) while
    // scrolled all the way to the left must scroll far enough to reveal the
    // entire new tab header even as AdwTabBox animates its width in.
    window
        .window
        .lookup_action("user-guide")
        .unwrap()
        .activate(None);
    let guide_page = window.tab_view.selected_page().unwrap();
    assert_eq!(guide_page.title().as_str(), "User Guide.md");
    wait_for(|| window.tab_scroll_animation.borrow().is_some());
    wait_scroll_done();
    let guide_widget = super::find_tab_widget(window.tab_bar.upcast_ref(), &guide_page).unwrap();
    wait_for(|| {
        let Some(b) = guide_widget.compute_bounds(&scrolled) else {
            return false;
        };
        let visible_width = scrolled.width() as f32;
        let max_scroll = (adj.upper() - adj.page_size()).max(adj.lower());
        b.width() > 0.0
            && b.x() >= 0.0
            && b.x() + b.width() <= visible_width + 1.0
            && (max_scroll - adj.value()).abs() <= 1.5
    });

    window.window.destroy();
}

fn find_tab_close_button(root: &gtk::Widget) -> Option<gtk::Widget> {
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if widget.is::<gtk::Button>()
            && widget.has_css_class("tab-close-button")
            && widget.is_visible()
        {
            return Some(widget);
        }
        let mut child = widget.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            stack.push(next);
        }
    }
    None
}

fn tab_switcher_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    let root = dir.join("tab-switcher");
    let left = root.join("left");
    let right = root.join("right");
    for folder in [&left, &right] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("Alpha.txt"), "alpha\n").unwrap();
    }
    let z_path = root.join("z.txt");
    std::fs::write(&z_path, "z\n").unwrap();
    AppWindow::open_path(&window, &z_path);
    let z = window.active_tab();
    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);
    assert!(!window.tab_bar.is_overflowing());
    assert!(window.open_tab_menu_for(&z, 24.0, 16.0));
    assert!(window.tab_switcher.borrow().is_none());
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());

    AppWindow::open_path(&window, &left.join("Alpha.txt"));
    let alpha_left = window.active_tab();
    AppWindow::open_path(&window, &right.join("Alpha.txt"));
    let alpha_right = window.active_tab();
    let blue = window.load_scratchpad(Scratchpad::Blue).unwrap();
    let red = window.load_scratchpad(Scratchpad::Red).unwrap();
    for _ in 0..16 {
        window.create_tab();
    }
    window.tab_view.set_selected_page(z.page());
    z.editor_buffer.insert_at_cursor("draft");
    wait_for(|| window.tab_bar.is_overflowing());

    let show_switcher = || {
        assert!(window.open_tab_menu_for(&alpha_right, 24.0, 16.0));
        let section = window.tab_switcher.borrow().as_ref().unwrap().clone();
        wait_for(|| section.is_mapped());
        section
    };
    let buttons = |root: &gtk::Widget| {
        widgets(root)
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .collect::<Vec<_>>()
    };
    let current = |button: &gtk::Button| button.has_css_class("tab-switcher-current");
    let target = |button: &gtk::Button| button.action_target_value().unwrap().get::<u64>().unwrap();
    let section = show_switcher();
    assert_eq!(window.active_tab().id, z.id);
    assert_eq!(window.tab_popover_tab_id.get(), Some(alpha_right.id));
    let menu = window.tab_popover.menu_model().unwrap();
    assert!(
        menu.item_attribute_value(menu.n_items() - 1, gio::MENU_ATTRIBUTE_LABEL, None)
            .is_none()
    );
    assert!(
        buttons(section.upcast_ref())
            .iter()
            .all(|b| !b.has_tooltip())
    );
    let scroller = section
        .first_child()
        .and_downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let tabs = buttons(scroller.upcast_ref());
    assert_eq!(tabs.len(), 19);
    assert_eq!(target(&tabs[0]), alpha_left.id);
    assert_eq!(target(&tabs[1]), alpha_right.id);
    assert_eq!(target(tabs.last().unwrap()), z.id);
    assert!(current(tabs.last().unwrap()));
    assert_eq!(tabs.iter().filter(|button| current(button)).count(), 1);
    for (button, folder) in tabs.iter().zip(["/left/", "/right/"]) {
        let content = button.child().and_downcast::<gtk::Box>().unwrap();
        assert_eq!(content.orientation(), gtk::Orientation::Vertical);
        let name = content.first_child().and_downcast::<gtk::Label>().unwrap();
        assert_eq!(name.text(), "Alpha.txt");
        let directory = content.last_child().and_downcast::<gtk::Label>().unwrap();
        assert!(directory.text().ends_with(folder));
        assert!(directory.has_css_class("caption"));
        assert!(directory.has_css_class("dim-label"));
    }
    gtk::test_widget_wait_for_draw(&section);
    let controllers = tabs[1].observe_controllers();
    let right_click = (0..controllers.n_items())
        .filter_map(|index| {
            controllers
                .item(index)?
                .downcast::<gtk::GestureClick>()
                .ok()
        })
        .find(|gesture| gesture.button() == gtk::gdk::BUTTON_SECONDARY)
        .expect("file-backed tab row has a copy-path gesture");
    right_click.emit_by_name::<()>("pressed", &[&1i32, &4.0f64, &4.0f64]);
    let copied = gtk::glib::MainContext::default()
        .block_on(window.window.clipboard().read_text_future())
        .unwrap()
        .unwrap();
    assert_eq!(
        copied.as_str(),
        right
            .join("Alpha.txt")
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert_eq!(window.active_tab().id, z.id);
    assert!(window.tab_popover.is_visible());
    assert_toast(&window, ToastKind::Success, "Copied full path");
    // Navigating across mixed GtkModelButton and custom gtk::Button sections
    // must not leave GtkPopoverMenu's SELECTED state lingering on a modelbutton.
    let tab_menu_keys =
        named_key_controller(window.tab_popover.upcast_ref(), "based-tab-menu-keys");
    let press_tab_menu_key = |key: gdk::Key| {
        tab_menu_keys
            .emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()])
    };
    let copy_name_item =
        context_menu_model_button(window.tab_popover.upcast_ref(), "Copy file name").unwrap();
    let open_folder_item =
        context_menu_model_button(window.tab_popover.upcast_ref(), "Open folder in sidebar")
            .unwrap();
    assert!(copy_name_item.grab_focus());
    assert!(press_tab_menu_key(gdk::Key::Up));
    assert!(!copy_name_item.is_focus());
    assert!(
        !copy_name_item
            .state_flags()
            .contains(gtk::StateFlags::SELECTED),
        "moving Up off the first modelbutton must not leave SELECTED set"
    );
    assert!(open_folder_item.grab_focus());
    assert!(press_tab_menu_key(gdk::Key::Down));
    assert!(tabs[0].is_focus());
    assert!(
        !open_folder_item
            .state_flags()
            .contains(gtk::StateFlags::SELECTED),
        "moving Down off the last modelbutton must not leave SELECTED set"
    );
    assert!(tabs[0].grab_focus());
    assert!(tabs[0].is_focus());
    assert!(window.tab_popover.child_focus(gtk::DirectionType::Down));
    assert!(
        tabs[1].is_focus(),
        "expected next tab row, focus was {:?}",
        gtk::prelude::GtkWindowExt::focus(&window.window)
    );
    let last = tabs.last().unwrap();
    assert!(last.grab_focus());
    wait_for(|| scroller.vadjustment().value() > 0.0);
    let title = last.child().and_downcast::<gtk::Label>().unwrap();
    let title_y = title.compute_bounds(last).unwrap().y() + title.layout_offsets().1 as f32;
    let text_center = title_y + title.layout().pixel_size().1 as f32 / 2.0;
    let row_bounds = last.compute_bounds(last).unwrap();
    let row_center = row_bounds.y() + row_bounds.height() / 2.0;
    assert!((text_center - row_center).abs() <= 1.0);
    assert!(last.activate());
    wait_for(|| !window.tab_popover.is_visible());
    assert_eq!(window.active_tab().id, z.id);

    let section = show_switcher();
    let swatch_row = section.last_child().and_downcast::<gtk::Box>().unwrap();
    let switcher_separator = swatch_row.prev_sibling().unwrap();
    assert!(switcher_separator.is::<gtk::Separator>());
    assert!(switcher_separator.has_css_class("based-tab-switcher-separator"));
    let swatches = buttons(swatch_row.upcast_ref());
    assert_eq!(
        swatches.iter().map(target).collect::<Vec<_>>(),
        [red.id, blue.id]
    );
    gtk::test_widget_wait_for_draw(&section);
    assert_eq!(swatch_row.width(), section.width());
    assert!((swatches[0].width() - swatches[1].width()).abs() <= 1);
    assert!(swatches.iter().all(|button| !current(button)));
    assert!(swatches[1].grab_focus());
    assert!(swatches[1].activate());
    wait_for(|| !window.tab_popover.is_visible() && window.active_tab().id == blue.id);
    // Popover focus restoration runs from an idle callback after closing.
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window).as_ref()
            == Some(blue.editor_view.upcast_ref())
    });
    let section = show_switcher();
    let active_swatches: Vec<_> = buttons(&section.last_child().unwrap())
        .iter()
        .filter(|button| current(button))
        .map(target)
        .collect();
    assert_eq!(active_swatches, [blue.id]);
    let alpha = buttons(&section.first_child().unwrap()).remove(1);
    assert!(alpha.grab_focus());
    assert!(alpha.activate());
    wait_for(|| !window.tab_popover.is_visible() && window.active_tab().id == alpha_right.id);
    assert!(z.flags.dirty.get());

    // Tab title updates (such as a running process tab finishing) reflect
    // immediately in an already-open tab header menu.
    let section = show_switcher();
    let z_button = buttons(&section.first_child().unwrap())
        .into_iter()
        .find(|button| target(button) == z.id)
        .unwrap();
    let z_label = z_button.child().and_downcast::<gtk::Label>().unwrap();
    z.page().set_title("▶  live-job");
    assert_eq!(z_label.text(), "▶  live-job");
    z.page().set_title("\u{2699}\u{FE0E}  live-job");
    assert_eq!(z_label.text(), "\u{2699}\u{FE0E}  live-job");
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());

    window.window.destroy();
}

fn insert_symbol_scenario(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    window.set_editor_text("a?b");
    let tab = window.active_tab();
    let buffer = &tab.editor_buffer;
    buffer.select_range(&buffer.iter_at_offset(2), &buffer.iter_at_offset(1));
    let action = window.window.lookup_action("insert-symbol").unwrap();
    let open = || {
        action.activate(None);
        wait_for(|| window.window.visible_dialog().is_some());
        let dialog = window.window.visible_dialog().unwrap();
        assert_eq!(dialog.title().as_str(), "Insert Symbol");
        dialog
    };
    let dialog = open();
    let content = dialog.child().unwrap();
    let dropdown = widgets(&content)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::DropDown>().ok())
        .unwrap();
    let grid = widgets(&content)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Grid>().ok())
        .unwrap();
    let grid_buttons = || {
        widgets(grid.upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .collect::<Vec<_>>()
    };
    assert_eq!(grid_buttons().len(), 16);

    // Switch to Currency (12 populated slots, 4 disabled placeholders).
    dropdown.set_selected(5);
    let buttons = grid_buttons();
    assert_eq!(buttons.len(), 16);
    assert_eq!(buttons.iter().filter(|b| b.is_sensitive()).count(), 12);
    assert_eq!(buttons.iter().filter(|b| !b.is_sensitive()).count(), 4);

    let euro = buttons
        .into_iter()
        .find(|button| button.label().as_deref() == Some("€"))
        .unwrap();
    euro.emit_clicked();
    wait_for(|| window.current_text() == "a€b" && window.window.visible_dialog().is_none());
    undo_editor(&window);
    assert_eq!(window.current_text(), "a?b");

    // Reopening remembers the last selected page; switching back to Common inserts "—".
    let dialog = open();
    let content = dialog.child().unwrap();
    let dropdown = widgets(&content)
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::DropDown>().ok())
        .unwrap();
    assert_eq!(dropdown.selected(), 5);
    dropdown.set_selected(0);
    let dash = widgets(&content)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some("—"))
        .unwrap();
    dash.emit_clicked();
    wait_for(|| window.current_text() == "a—b" && window.window.visible_dialog().is_none());
    open().close();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(window.current_text(), "a—b");
    window.set_read_only(true);
    assert!(!action.is_enabled());
    window.window.destroy();
}

fn tab_menu_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path_a = dir.join("tab-menu-a.md");
    let path_b = dir.join("tab-menu-b.md");
    std::fs::write(&path_a, "alpha\n").unwrap();
    std::fs::write(&path_b, "beta\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path_a);
    AppWindow::open_path(&window, &path_b);
    window.window.lookup_action("new").unwrap().activate(None);

    let tabs = window.ordered_tabs();
    assert_eq!(tabs.len(), 3);
    let tab_a = tabs[0].clone();
    let tab_b = tabs[1].clone();
    let tab_untitled = tabs[2].clone();
    assert_eq!(window.active_tab().id, tab_untitled.id);

    let canonical_a = path_a.canonicalize().unwrap().display().to_string();
    let canonical_b = path_b.canonicalize().unwrap().display().to_string();
    assert_eq!(
        tab_a.page().tooltip().as_deref(),
        Some(canonical_a.as_str())
    );
    assert_eq!(
        tab_b.page().tooltip().as_deref(),
        Some(canonical_b.as_str())
    );
    assert!(
        tab_untitled
            .page()
            .tooltip()
            .as_deref()
            .unwrap_or("")
            .is_empty()
    );

    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);
    window.tab_popover.set_autohide(false);

    let tab_bar_widget = window.tab_bar.clone().upcast::<gtk::Widget>();
    let widget_a = super::find_tab_widget(&tab_bar_widget, tab_a.page())
        .expect("tab bar should contain a tab widget for tab_a");
    let widget_b = super::find_tab_widget(&tab_bar_widget, tab_b.page())
        .expect("tab bar should contain a tab widget for tab_b");
    let widget_untitled = super::find_tab_widget(&tab_bar_widget, tab_untitled.page())
        .expect("tab bar should contain a tab widget for untitled tab");
    let close_a = find_tab_close_button(&widget_a)
        .expect("tab widget should contain a visible tab-close-button");
    assert!(widget_a.has_tooltip());
    assert!(widget_b.has_tooltip());

    // Select tab_a so its close button is visible and targetable, then verify
    // right-clicking the close button does not open the menu.
    window.tab_view.set_selected_page(tab_a.page());
    wait_for(|| close_a.can_target());
    gtk::test_widget_wait_for_draw(&window.window);
    let bounds_close_a = close_a.compute_bounds(&window.tab_bar).unwrap();
    let close_x = f64::from(bounds_close_a.x() + bounds_close_a.width() / 2.0);
    let close_y = f64::from(bounds_close_a.y() + bounds_close_a.height() / 2.0);
    assert!(!window.open_tab_menu_at(close_x, close_y));
    assert!(!window.tab_popover.is_visible());
    assert_eq!(
        tab_a.page().tooltip().as_deref(),
        Some(canonical_a.as_str())
    );

    // Switch back to the untitled tab: since multiple tabs are open, its
    // context menu offers "Close other saved tabs" (without Copy path items).
    window.tab_view.set_selected_page(tab_untitled.page());
    gtk::test_widget_wait_for_draw(&window.window);
    let bounds_a = widget_a.compute_bounds(&window.tab_bar).unwrap();
    let bounds_untitled = widget_untitled.compute_bounds(&window.tab_bar).unwrap();
    let header_x = f64::from(bounds_a.x() + 12.0);
    let header_y = f64::from(bounds_a.y() + bounds_a.height() / 2.0);
    let untitled_x = f64::from(bounds_untitled.x() + 12.0);
    let untitled_y = f64::from(bounds_untitled.y() + bounds_untitled.height() / 2.0);

    assert!(window.open_tab_menu_at(untitled_x, untitled_y));
    wait_for(|| window.tab_popover.is_visible());
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());

    let editor_focused = || {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(tab_untitled.editor_view.clone().upcast::<gtk::Widget>())
    };
    tab_untitled.editor_view.grab_focus();
    assert!(editor_focused());

    // Right-clicking an inactive saved tab opens the popover without switching
    // tabs and suppresses only that tab's widget tooltip (preventing both the
    // full-path tooltip and AdwTab's fallback title tooltip) until dismissed.
    window.window.set_focus_visible(false);
    assert!(window.open_tab_menu_at(header_x, header_y));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.active_tab().id, tab_untitled.id);
    assert!(!widget_a.has_tooltip());
    assert!(widget_b.has_tooltip());

    // Opening the tab menu visibly focuses the first enabled item and supports
    // Up/Down, Left/Right, and Home/End navigation through its enabled items
    // without switching the active tab.
    assert!(window.tab_popover.has_css_class("based-menu-popover"));
    let tab_menu_keys =
        named_key_controller(window.tab_popover.upcast_ref(), "based-tab-menu-keys");
    let press_tab_menu_key = |key: gdk::Key| {
        tab_menu_keys
            .emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()])
    };
    let copy_name_item =
        context_menu_model_button(window.tab_popover.upcast_ref(), "Copy file name").unwrap();
    let copy_path_item =
        context_menu_model_button(window.tab_popover.upcast_ref(), "Copy full path").unwrap();
    let open_folder_item =
        context_menu_model_button(window.tab_popover.upcast_ref(), "Open folder in sidebar")
            .unwrap();
    assert!(copy_name_item.is_focus());
    assert!(window.window.gets_focus_visible());
    let has_motion = |widget: &gtk::Widget| {
        let controllers = widget.observe_controllers();
        (0..controllers.n_items())
            .filter_map(|i| controllers.item(i))
            .any(|obj| obj.is::<gtk::EventControllerMotion>())
    };
    assert!(
        !has_motion(&copy_name_item) && !has_motion(&copy_path_item),
        "leaf modelbuttons must not steal keyboard focus on hover"
    );
    assert!(press_tab_menu_key(gdk::Key::Down));
    assert!(copy_path_item.is_focus());
    assert!(press_tab_menu_key(gdk::Key::Up));
    assert!(copy_name_item.is_focus());
    assert!(press_tab_menu_key(gdk::Key::Up));
    assert!(open_folder_item.is_focus());
    assert!(press_tab_menu_key(gdk::Key::Right));
    assert!(copy_name_item.is_focus());
    assert!(press_tab_menu_key(gdk::Key::KP_Right));
    assert!(copy_path_item.is_focus());
    assert!(press_tab_menu_key(gdk::Key::Left));
    assert!(copy_name_item.is_focus());
    assert!(press_tab_menu_key(gdk::Key::KP_Left));
    assert!(open_folder_item.is_focus());
    assert_eq!(window.active_tab().id, tab_untitled.id);
    assert!(press_tab_menu_key(gdk::Key::Home));
    assert!(copy_name_item.is_focus());
    assert!(press_tab_menu_key(gdk::Key::End));
    assert!(open_folder_item.is_focus());

    // Updating the tab title while the popover is visible keeps the tooltip suppressed.
    window.update_title_for(&tab_a);
    assert!(!widget_a.has_tooltip());

    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());
    wait_for(editor_focused);
    assert!(widget_a.has_tooltip());
    assert_eq!(
        tab_a.page().tooltip().as_deref(),
        Some(canonical_a.as_str())
    );

    // Copy file name from the inactive saved tab while an untitled tab is active.
    window.last_toast.take();
    assert!(window.open_tab_menu_at(header_x, header_y));
    wait_for(|| window.tab_popover.is_visible());
    window
        .window
        .lookup_action("copy-tab-file-name")
        .unwrap()
        .activate(None);
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());
    wait_for(editor_focused);
    let copied = gtk::glib::MainContext::default()
        .block_on(window.window.clipboard().read_text_future())
        .unwrap()
        .unwrap();
    assert_eq!(copied, "tab-menu-a.md");
    assert!(
        window.last_toast.borrow().is_none(),
        "copying the tab file name must not show a toast"
    );

    // Copy full path from the inactive saved tab.
    window.last_toast.take();
    assert!(window.open_tab_menu_at(header_x, header_y));
    wait_for(|| window.tab_popover.is_visible());
    window
        .window
        .lookup_action("copy-tab-full-path")
        .unwrap()
        .activate(None);
    window.tab_popover.popdown();
    wait_for(|| !window.tab_popover.is_visible());
    wait_for(editor_focused);
    let copied = gtk::glib::MainContext::default()
        .block_on(window.window.clipboard().read_text_future())
        .unwrap()
        .unwrap();
    assert_eq!(copied, canonical_a);
    assert!(
        window.last_toast.borrow().is_none(),
        "copying the tab full path must not show a toast"
    );

    let show_tab_menu = || {
        assert!(window.open_tab_menu_for(&tab_a, header_x, header_y));
        wait_for(|| window.tab_popover.is_visible());
    };
    let hide_tab_menu = || {
        window.tab_popover.popdown();
        wait_for(|| !window.tab_popover.is_visible());
    };
    let open_folder = window
        .window
        .lookup_action("open-tab-folder-in-sidebar")
        .unwrap();
    let parent = dir.canonicalize().unwrap();
    let canonical_path_a = path_a.canonicalize().unwrap();
    let tree_focused = || {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| window.explorer.is_tree_widget(&focus))
    };
    let selected_a = || window.explorer.selected_paths_for_test() == [canonical_path_a.clone()];
    assert!(!window.explorer.root.is_visible());
    show_tab_menu();
    assert!(open_folder.is_enabled());
    open_folder.activate(None);
    assert!(window.explorer.root.is_visible());
    assert_eq!(
        window.explorer.root_folder().as_deref(),
        Some(parent.as_path())
    );
    assert!(!open_folder.is_enabled());
    hide_tab_menu();
    wait_for(|| tree_focused() && selected_a());
    assert_eq!(window.active_tab().id, tab_untitled.id);
    window
        .explorer
        .focus_path_or_first_row(&dir.join("tab-menu-missing.md"));
    assert!(tree_focused());
    assert_eq!(window.explorer.selected_positions_for_test(), [0]);

    let model = window.explorer.selection_model().unwrap();
    window.set_explorer_visible(false);
    show_tab_menu();
    assert!(open_folder.is_enabled());
    open_folder.activate(None);
    assert!(window.explorer.root.is_visible());
    assert_eq!(window.explorer.selection_model().unwrap(), model);
    hide_tab_menu();
    wait_for(|| tree_focused() && selected_a());

    let other_folder = dir.join("tab-menu-other-folder");
    std::fs::create_dir(&other_folder).unwrap();
    window.set_explorer_folder(&other_folder);
    show_tab_menu();
    assert!(open_folder.is_enabled());
    open_folder.activate(None);
    assert_eq!(
        window.explorer.root_folder().as_deref(),
        Some(parent.as_path())
    );
    assert_eq!(window.active_tab().id, tab_untitled.id);
    hide_tab_menu();
    wait_for(|| tree_focused() && selected_a());
    window.set_explorer_visible(false);

    // An untitled tab and a dirty saved tab don't offer anything to close.
    tab_b.editor_buffer.set_text("dirty b\n");
    assert!(tab_b.flags.dirty.get());
    show_tab_menu();
    let close_other = window
        .window
        .lookup_action("close-other-saved-tabs")
        .unwrap();
    assert!(!close_other.is_enabled());
    assert!(
        context_menu_model_button(window.tab_popover.upcast_ref(), "Close other saved tabs")
            .is_none()
    );
    hide_tab_menu();

    // Only the other clean, file-backed tab closes; the untitled tab stays.
    let path_c = dir.join("tab-menu-c.md");
    std::fs::write(&path_c, "c\n").unwrap();
    window.tab_view.set_selected_page(tab_a.page());
    AppWindow::open_path(&window, &path_c);
    let tab_c = window.active_tab();
    assert_ne!(tab_c.id, tab_a.id);
    let has_tab_menu_item =
        |label| context_menu_model_button(window.tab_popover.upcast_ref(), label).is_some();
    show_tab_menu();
    assert!(close_other.is_enabled());
    assert!(has_tab_menu_item("Close other saved tabs"));
    hide_tab_menu();

    // Pending review changes only affect the label when they would prevent
    // closing an otherwise clean tab.
    window.tab_view.set_selected_page(tab_b.page());
    store
        .write_for_canonical(&path_b.canonicalize().unwrap(), tab_b.doc.borrow().text())
        .unwrap();
    window.enter_diff();
    window.focus_relative(1);
    window.accept_focused();
    assert!(tab_b.has_accepted_diff());
    show_tab_menu();
    assert!(has_tab_menu_item("Close other saved tabs"));
    hide_tab_menu();

    window.persist(None).unwrap();
    assert!(!tab_b.flags.dirty.get());
    show_tab_menu();
    assert!(has_tab_menu_item(
        "Close other saved tabs without unconfirmed changes"
    ));
    assert!(!has_tab_menu_item("Close other saved tabs"));
    close_other.activate(None);
    hide_tab_menu();
    assert_eq!(window.tab_view.n_pages(), 3);
    assert!(window.tab_by_id(tab_a.id).is_some());
    assert!(window.tab_by_id(tab_b.id).is_some());
    assert!(tab_b.has_accepted_diff());
    assert!(window.tab_by_id(tab_untitled.id).is_some());
    assert!(window.tab_by_id(tab_c.id).is_none());

    // Alt+right-click and Alt+Menu in Diff Mode open the active tab header menu
    // anchored with its top-left corner at the pointer or caret (matching
    // standard context menus) and clear Alt-held transient UI.
    let tab_menu_shortcut =
        named_key_controller(window.tab_view.upcast_ref(), "based-tab-menu-shortcut");
    let press_shortcut = |key: gdk::Key, mods: gdk::ModifierType| {
        tab_menu_shortcut.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods])
    };
    let center_in_tab_view = |widget: &gtk::Widget| {
        let bounds = widget.compute_bounds(&window.tab_view).unwrap();
        (
            f64::from(bounds.x() + bounds.width() / 2.0),
            f64::from(bounds.y() + bounds.height() / 2.0),
        )
    };
    assert!(tab_b.diff_active());
    let diff_left = tab_b.diff_page().unwrap().left_view.clone();
    wait_for(|| {
        diff_left
            .compute_bounds(&window.tab_view)
            .is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
    });
    let (diff_x, diff_y) = center_in_tab_view(diff_left.upcast_ref());
    window.alt_keys.set((true, false));
    assert!(window.open_active_tab_menu_at_view_point(diff_x, diff_y));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(tab_b.id));
    assert!(
        find_widget_with_class(window.tab_popover.upcast_ref(), "based-tab-menu-check-row")
            .is_none()
    );
    assert_eq!(window.alt_keys.get(), (false, false));
    assert!(!window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
    let (has_rect, rect) = window.tab_popover.pointing_to();
    assert!(has_rect);
    let expected_diff_pt = window
        .tab_view
        .compute_point(
            &window.toolbar_view,
            &gtk::graphene::Point::new(diff_x as f32, diff_y as f32),
        )
        .unwrap();
    assert_eq!(rect.x(), expected_diff_pt.x().round() as i32);
    assert_eq!(rect.y(), expected_diff_pt.y().round() as i32);
    hide_tab_menu();

    diff_left.grab_focus();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(diff_left.clone().upcast::<gtk::Widget>())
    });
    assert!(!press_shortcut(gdk::Key::Menu, gdk::ModifierType::empty()));
    assert!(!window.tab_popover.is_visible());
    window.alt_keys.set((true, false));
    assert!(press_shortcut(gdk::Key::Menu, gdk::ModifierType::ALT_MASK));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(tab_b.id));
    assert!(
        find_widget_with_class(window.tab_popover.upcast_ref(), "based-tab-menu-check-row")
            .is_none()
    );
    assert_eq!(window.alt_keys.get(), (false, false));
    assert!(!window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
    hide_tab_menu();

    // Right-clicking a tab header restores the standard arrowed popover alignment.
    show_tab_menu();
    assert!(window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Fill);
    hide_tab_menu();

    // Alt+right-click and Alt+Menu work in the editor view, ignore the status
    // bar / Find bar, and work in Markdown Preview while clearing the Alt-held
    // tab-history overlay.
    window.tab_view.set_selected_page(tab_a.page());
    wait_for(|| {
        tab_a
            .editor_view
            .compute_bounds(&window.tab_view)
            .is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
    });
    let (ed_x, ed_y) = center_in_tab_view(tab_a.editor_view.upcast_ref());
    assert!(window.open_active_tab_menu_at_view_point(ed_x, ed_y));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(tab_a.id));
    assert!(
        find_widget_with_class(window.tab_popover.upcast_ref(), "based-tab-menu-check-row")
            .is_none()
    );
    assert!(!window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
    hide_tab_menu();

    tab_a.editor_view.grab_focus();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(tab_a.editor_view.clone().upcast::<gtk::Widget>())
    });
    assert!(press_shortcut(gdk::Key::Menu, gdk::ModifierType::ALT_MASK));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(tab_a.id));
    assert!(
        find_widget_with_class(window.tab_popover.upcast_ref(), "based-tab-menu-check-row")
            .is_none()
    );
    assert!(!window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
    hide_tab_menu();

    // Alt+Menu is ignored when focus is in the Find bar rather than the view.
    window.window.lookup_action("find").unwrap().activate(None);
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window).is_some_and(|w| {
            w == tab_a.search_entry.clone().upcast::<gtk::Widget>()
                || w.is_ancestor(&tab_a.search_entry)
        })
    });
    assert!(!press_shortcut(gdk::Key::Menu, gdk::ModifierType::ALT_MASK));
    assert!(!window.tab_popover.is_visible());
    tab_a.search_bar.set_search_mode(false);

    let (status_x, status_y) = center_in_tab_view(tab_a.status.root.upcast_ref());
    assert!(!window.open_active_tab_menu_at_view_point(status_x, status_y));
    assert!(!window.tab_popover.is_visible());

    window
        .window
        .lookup_action("markdown-preview")
        .unwrap()
        .activate(None);
    assert!(tab_a.markdown_active());
    let md_view = tab_a.markdown.borrow().as_ref().unwrap().view.clone();
    wait_for(|| {
        md_view
            .compute_bounds(&window.tab_view)
            .is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
    });
    let (md_x, md_y) = center_in_tab_view(md_view.upcast_ref());
    window.alt_keys.set((true, false));
    window.update_tab_history_overlay_visibility();
    assert!(window.open_active_tab_menu_at_view_point(md_x, md_y));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(tab_a.id));
    assert_eq!(window.alt_keys.get(), (false, false));
    assert!(!window.tab_history_overlay.revealer.reveals_child());
    assert!(!window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
    hide_tab_menu();

    md_view.grab_focus();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(md_view.clone().upcast::<gtk::Widget>())
    });
    window.alt_keys.set((true, false));
    window.update_tab_history_overlay_visibility();
    assert!(press_shortcut(gdk::Key::Menu, gdk::ModifierType::ALT_MASK));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(tab_a.id));
    assert_eq!(window.alt_keys.get(), (false, false));
    assert!(!window.tab_history_overlay.revealer.reveals_child());
    assert!(!window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
    hide_tab_menu();

    // Read-only context menus in Markdown Preview and Diff Mode replace
    // GtkSourceView's default menu (omitting Change Case) with Copy / Select All.
    assert!(md_view.extra_menu().is_none());
    let md_menu = tab_a
        .markdown
        .borrow()
        .as_ref()
        .unwrap()
        .context_menu
        .clone();
    let md_menu_shortcut =
        named_key_controller(md_view.upcast_ref(), "based-readonly-menu-shortcut");
    assert!(md_menu_shortcut.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Menu, &0u32, &gdk::ModifierType::empty()]
    ));
    wait_for(|| md_menu.is_visible());
    assert!(md_menu.has_css_class("based-menu-popover"));
    assert!(!md_menu.has_arrow());
    assert_eq!(md_menu.halign(), gtk::Align::Start);
    let md_copy = context_menu_model_button(md_menu.upcast_ref(), "Copy").unwrap();
    let md_select_all = context_menu_model_button(md_menu.upcast_ref(), "Select All").unwrap();
    assert!(context_menu_model_button(md_menu.upcast_ref(), "Change Case").is_none());
    assert!(!md_copy.is_sensitive());
    assert!(md_select_all.is_sensitive());
    assert!(md_select_all.is_focus());
    assert!(md_select_all.activate());
    md_menu.popdown();
    wait_for(|| !md_menu.is_visible());
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(md_view.clone().upcast::<gtk::Widget>())
    });
    assert!(md_view.buffer().has_selection());

    assert!(diff_left.extra_menu().is_none());
    window.tab_view.set_selected_page(tab_b.page());
    let diff_page = tab_b.diff_page().unwrap();
    let diff_right = diff_page.views()[1].clone();
    for (pane_view, pane_menu) in [
        (diff_left.clone(), diff_page.context_menus()[0].clone()),
        (diff_right.clone(), diff_page.context_menus()[1].clone()),
    ] {
        pane_view.grab_focus();
        wait_for(|| {
            gtk::prelude::GtkWindowExt::focus(&window.window)
                == Some(pane_view.clone().upcast::<gtk::Widget>())
        });
        let pane_shortcut =
            named_key_controller(pane_view.upcast_ref(), "based-readonly-menu-shortcut");
        assert!(pane_shortcut.emit_by_name::<bool>(
            "key-pressed",
            &[&gdk::Key::Menu, &0u32, &gdk::ModifierType::empty()]
        ));
        wait_for(|| pane_menu.is_visible());
        let select_all_first =
            context_menu_model_button(pane_menu.upcast_ref(), "Select All").unwrap();
        assert!(select_all_first.activate());
        pane_menu.popdown();
        wait_for(|| !pane_menu.is_visible());
        wait_for(|| {
            gtk::prelude::GtkWindowExt::focus(&window.window)
                == Some(pane_view.clone().upcast::<gtk::Widget>())
        });
        assert!(pane_view.buffer().has_selection());
        assert!(pane_shortcut.emit_by_name::<bool>(
            "key-pressed",
            &[&gdk::Key::Menu, &0u32, &gdk::ModifierType::empty()]
        ));
        wait_for(|| pane_menu.is_visible());
        let diff_copy = context_menu_model_button(pane_menu.upcast_ref(), "Copy").unwrap();
        let diff_select_all =
            context_menu_model_button(pane_menu.upcast_ref(), "Select All").unwrap();
        assert!(context_menu_model_button(pane_menu.upcast_ref(), "Change Case").is_none());
        assert!(diff_copy.is_sensitive());
        assert!(!diff_select_all.is_sensitive());
        assert!(diff_copy.is_focus());
        pane_menu.popdown();
        wait_for(|| !pane_menu.is_visible());
        wait_for(|| {
            gtk::prelude::GtkWindowExt::focus(&window.window)
                == Some(pane_view.clone().upcast::<gtk::Widget>())
        });
    }

    window.window.destroy();
}

fn open_location_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let current = dir.join("open-location-current.md");
    let target = dir.join("open-location-target.md");
    let invalid = dir.join("open-location-invalid.md");
    std::fs::write(&current, "current\n").unwrap();
    std::fs::write(&target, "target\n").unwrap();
    std::fs::write(&invalid, [0xff, 0xfe]).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    AppWindow::open_path(&window, &current);
    let target_canonical = target.canonicalize().unwrap();

    window.open_button.emit_clicked();
    assert!(window.open_popover.is_visible());
    let row = window
        .open_location_row
        .borrow()
        .clone()
        .expect("open location row");
    assert_eq!(row.browse.label().as_deref(), Some("Browse…"));
    assert!(row.browse.has_css_class("based-browse-button"));
    // The row carries no edge margins on top of the menu box's standard
    // 6px padding, so the field lines up with the recent-file rows.
    assert_eq!(
        (
            row.root.margin_top(),
            row.root.margin_bottom(),
            row.root.margin_start(),
            row.root.margin_end()
        ),
        (0, 0, 0, 0)
    );
    assert!(row.entry.text().is_empty());
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window).is_some_and(|focus| {
            focus == row.entry.clone().upcast::<gtk::Widget>() || focus.is_ancestor(&row.entry)
        })
    });

    let focused = |widget: &gtk::Widget| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| &focus == widget || focus.is_ancestor(widget))
    };
    let open_nav = named_key_controller(window.open_popover.upcast_ref(), "based-open-popover-nav");
    let press_open_nav = |key: gtk::gdk::Key| {
        open_nav.emit_by_name::<bool>(
            "key-pressed",
            &[&key, &0u32, &gtk::gdk::ModifierType::empty()],
        )
    };

    // An empty field treats Right as focus navigation; Left returns from Browse.
    assert!(press_open_nav(gtk::gdk::Key::Right));
    assert!(focused(row.browse.upcast_ref()));
    assert!(press_open_nav(gtk::gdk::Key::Left));
    assert!(focused(row.entry.upcast_ref()));

    // With text and caret before the end, Right is left to the entry so it moves
    // the caret; once the caret reaches the end, Right moves to Browse.
    row.entry.set_text("open-location-target.md");
    row.entry.set_position(0);
    assert!(!press_open_nav(gtk::gdk::Key::Right));
    assert!(focused(row.entry.upcast_ref()));
    row.entry.set_position(-1);
    assert!(press_open_nav(gtk::gdk::Key::Right));
    assert!(focused(row.browse.upcast_ref()));
    assert!(press_open_nav(gtk::gdk::Key::Left));
    assert!(focused(row.entry.upcast_ref()));

    // Down/Up and Left/Right both cycle through the scratchpad swatches,
    // matching the tab header context menu.
    let scratchpads = window.open_scratchpad_row.get().unwrap();
    let first_swatch = scratchpads.first_child().unwrap();
    let second_swatch = first_swatch.next_sibling().unwrap();
    assert!(press_open_nav(gtk::gdk::Key::Down));
    assert!(focused(&first_swatch));
    assert!(press_open_nav(gtk::gdk::Key::Down));
    assert!(focused(&second_swatch));
    assert!(press_open_nav(gtk::gdk::Key::Up));
    assert!(focused(&first_swatch));
    assert!(press_open_nav(gtk::gdk::Key::Right));
    assert!(focused(&second_swatch));
    assert!(press_open_nav(gtk::gdk::Key::Left));
    assert!(focused(&first_swatch));
    assert!(press_open_nav(gtk::gdk::Key::Up));
    assert!(focused(row.entry.upcast_ref()));

    row.entry.emit_by_name::<()>("activate", &[]);
    wait_for(|| !window.open_popover.is_visible());
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(target_canonical.as_path())
    );
    assert_eq!(window.current_text(), "target\n");

    // A missing typed path flashes the field red, keeps the menu open, and
    // still reports nothing before the dirty document's save prompt.
    window.active_tab().editor_buffer.insert_at_cursor("dirty");
    assert!(window.active_tab().flags.dirty.get());
    window.open_button.emit_clicked();
    assert!(window.open_popover.is_visible());
    let row = window.open_location_row.borrow().clone().unwrap();
    row.entry.set_text("open-location-missing.md");
    row.entry.emit_by_name::<()>("activate", &[]);
    assert!(window.open_popover.is_visible());
    assert!(row.entry.has_css_class("based-open-location-error"));
    assert!(window.window.visible_dialog().is_none());
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(target_canonical.as_path())
    );
    assert_eq!(window.current_text(), "dirtytarget\n");
    assert!(window.active_tab().flags.dirty.get());
    wait_for(|| !row.entry.has_css_class("based-open-location-error"));
    window.open_popover.popdown();

    // Content failures still explain themselves before the save prompt.
    window.open_button.emit_clicked();
    assert!(window.open_popover.is_visible());
    let row = window.open_location_row.borrow().clone().unwrap();
    row.entry.set_text("open-location-invalid.md");
    row.entry.emit_by_name::<()>("activate", &[]);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(dialog.heading().as_deref(), Some("Could not open file"));
    assert_eq!(
        dialog.body().as_str(),
        "The file is not valid UTF-8, so it cannot be opened in Based."
    );
    dialog.close();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(target_canonical.as_path())
    );
    assert!(window.active_tab().flags.dirty.get());

    // A valid typed path opens/focuses its tab without prompting, leaving the
    // dirty tab intact.
    let dirty_tab = window.active_tab();
    window.open_popover.popdown();
    window.open_button.emit_clicked();
    assert!(window.open_popover.is_visible());
    let row = window.open_location_row.borrow().clone().unwrap();
    row.entry.set_text("open-location-current.md");
    row.entry.emit_by_name::<()>("activate", &[]);
    assert!(window.window.visible_dialog().is_none());
    let current_canonical = current.canonicalize().unwrap();
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(current_canonical.as_path())
    );
    assert_eq!(
        dirty_tab.doc.borrow().path(),
        Some(target_canonical.as_path())
    );
    assert!(dirty_tab.flags.dirty.get());
    window.window.destroy();

    // With no recent paths the menu still shows the path row and scratchpads.
    let empty = AppWindow::with_parts(
        app,
        store.clone(),
        crate::core::trash::TrashStore::at(dir.join("trash")),
        false,
        RecentDocuments::at(dir.join("open-location-empty-recent")),
        dir.join("scratchpads"),
        None,
    );
    empty.window.present();
    empty.open_button.emit_clicked();
    assert!(empty.open_popover.is_visible());
    let model = empty.open_popover.menu_model().expect("open menu model");
    assert_eq!(model.n_items(), 2);
    assert!(empty.open_location_row.borrow().is_some());

    // Pressing Menu, Alt+Menu, or Shift+F10 while focus is inside an open
    // popover closes the popover rather than letting its embedded GtkEntry
    // open GTK's default text context menu on top of it. The controller must
    // be attached directly to the popover itself (GtkPopover is a GtkNative
    // whose popup surface stops key propagation at the popover boundary).
    let dismiss_ctrl = named_key_controller(
        empty.open_popover.upcast_ref(),
        "based-popover-menu-key-dismiss",
    );
    let press_dismiss = |key: gdk::Key, mods: gdk::ModifierType| {
        dismiss_ctrl.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods])
    };
    let row = empty.open_location_row.borrow().clone().unwrap();
    row.entry.grab_focus();
    wait_for(|| crate::ui::widget_is_focused(row.entry.upcast_ref()));
    assert!(!press_dismiss(
        gdk::Key::Menu,
        gdk::ModifierType::CONTROL_MASK
    ));
    assert!(empty.open_popover.is_visible());
    assert!(press_dismiss(gdk::Key::Menu, gdk::ModifierType::empty()));
    wait_for(|| !empty.open_popover.is_visible());

    empty.open_button.emit_clicked();
    assert!(empty.open_popover.is_visible());
    let row = empty.open_location_row.borrow().clone().unwrap();
    row.entry.grab_focus();
    wait_for(|| crate::ui::widget_is_focused(row.entry.upcast_ref()));
    assert!(press_dismiss(gdk::Key::Menu, gdk::ModifierType::ALT_MASK));
    wait_for(|| !empty.open_popover.is_visible());

    empty.open_button.emit_clicked();
    assert!(empty.open_popover.is_visible());
    let row = empty.open_location_row.borrow().clone().unwrap();
    row.entry.grab_focus();
    wait_for(|| crate::ui::widget_is_focused(row.entry.upcast_ref()));
    assert!(press_dismiss(gdk::Key::F10, gdk::ModifierType::SHIFT_MASK));
    wait_for(|| !empty.open_popover.is_visible());

    // When the popover is closed, the controller does not consume the keys.
    assert!(!press_dismiss(gdk::Key::Menu, gdk::ModifierType::empty()));
    assert!(!press_dismiss(gdk::Key::Menu, gdk::ModifierType::ALT_MASK));
    assert!(!press_dismiss(gdk::Key::F10, gdk::ModifierType::SHIFT_MASK));

    empty.window.destroy();
}

fn scratchpad_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use std::os::unix::fs::PermissionsExt;

    let window = AppWindow::with_store(app, store.clone());
    window
        .apply_behavior(Behavior {
            scratchpad_autosave: ScratchpadAutosave::OneSecond,
            ..Behavior::default()
        })
        .unwrap();
    window.window.present();
    let blue = Scratchpad::Blue.path(&window.scratchpad_root);
    let red = Scratchpad::Red.path(&window.scratchpad_root);
    assert!(!window.scratchpad_root.exists());

    let click_swatch = |index| {
        window.open_button.emit_clicked();
        let row = window.open_scratchpad_row.get().unwrap();
        assert!(row.is_mapped());
        let buttons: Vec<_> = std::iter::successors(row.first_child(), gtk::Widget::next_sibling)
            .map(|widget| widget.downcast::<gtk::Button>().unwrap())
            .collect();
        assert_eq!(buttons.len(), Scratchpad::ALL.len());
        assert!(buttons.iter().all(|button| button.tooltip_text().is_none()));
        let button: &gtk::Button = &buttons[index];
        assert!(button.is_focusable());
        button.emit_clicked();
        wait_for(|| !window.open_popover.is_visible());
    };

    click_swatch(3);
    let tab = window.active_tab();
    assert_eq!(tab.scratchpad.get(), Some(Scratchpad::Blue));
    assert!(tab.page().title().is_empty());
    let tab_tooltip = tab.page().tooltip();
    assert_eq!(tab_tooltip.as_deref().unwrap_or_default(), "");
    assert!(tab.page().icon().is_some());
    let root = window.tab_bar.clone().upcast::<gtk::Widget>();
    let tab_widget = super::find_tab_widget(&root, tab.page()).unwrap();
    assert!(!tab_widget.has_tooltip());
    assert_eq!(window.title_label.text(), "○  Blue Tab");
    assert_eq!(window.window.title().as_deref(), Some("○  Blue Tab"));
    assert!(!tab.is_empty_untitled());
    assert!(!window.lookup_simple_action("rename").unwrap().is_enabled());
    assert!(!window.lookup_simple_action("reload").unwrap().is_enabled());
    window.enter_diff();
    assert!(!tab.diff_active());

    tab.flags
        .with_inserted_line_endings(|| tab.editor_buffer.insert_at_cursor("café\r\nnotes"));
    assert!(tab.flags.dirty.get());
    assert!(tab.page().title().is_empty());
    assert_eq!(window.title_label.text(), "●  Blue Tab");
    assert_eq!(window.window.title().as_deref(), Some("●  Blue Tab"));
    wait_for(|| !tab.flags.dirty.get() && blue.exists());
    assert!(!tab.status_state.has_edit());
    assert_eq!(window.title_label.text(), "○  Blue Tab");
    assert_eq!(std::fs::read_to_string(&blue).unwrap(), "café\r\nnotes");

    // A read-only scratchpad keeps its colour swatch in the tab (the page
    // icon is set elsewhere) but shows the padlock in the header bar, with
    // the usual one space before the following ○ marker.
    window.set_read_only_for(&tab, true);
    assert!(tab.page().icon().is_some());
    assert!(window.title_icon.get_visible());
    assert_eq!(
        window.title_icon.icon_name().as_deref(),
        Some("system-lock-screen-symbolic")
    );
    assert_eq!(window.title_label.text(), " ○  Blue Tab");
    assert_eq!(
        window.window.title().as_deref(),
        Some("○  Blue Tab (Read-Only)")
    );
    window.set_read_only_for(&tab, false);
    assert!(!window.title_icon.get_visible());
    assert_eq!(window.title_label.text(), "○  Blue Tab");
    for (path, mode) in [(&window.scratchpad_root, 0o700), (&blue, 0o600)] {
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, mode);
    }
    window.trash_explorer_entry(&blue);
    assert!(blue.exists());
    window.window.visible_dialog().unwrap().force_close();
    window.rename_explorer_folder(&window.scratchpad_root, "moved-scratchpads");
    assert!(blue.exists());
    window.window.visible_dialog().unwrap().force_close();

    click_swatch(0);
    let red_tab = window.active_tab();
    let red_base = "another note\n".repeat(32);
    red_tab.editor_buffer.insert_at_cursor(&red_base);
    window.last_toast.borrow_mut().take();
    window.save_then_for(&red_tab, None);
    assert!(window.last_toast.borrow().is_none());
    assert_eq!(window.tab_view.n_pages(), 2);
    click_swatch(3);
    assert!(Rc::ptr_eq(&tab, &window.active_tab()));
    assert_eq!(window.tab_view.n_pages(), 2);

    // A failed close preserves the draft and backing file. Exporting the
    // draft produces an independent file and leaves the scratchpad open.
    std::fs::write(&blue, "external edit").unwrap();
    tab.editor_buffer.insert_at_cursor("!");
    window.request_close_active_tab();
    let error = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        error.heading().as_deref(),
        Some("Could not save scratchpad")
    );
    error.close();
    wait_for(|| window.window.visible_dialog().is_none());
    assert!(tab.flags.dirty.get());
    assert_eq!(std::fs::read_to_string(&blue).unwrap(), "external edit");
    let copy = dir.join("scratchpad-copy.txt");
    window.save_as_path_for(&tab, &copy, None);
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "café\r\nnotes!");
    assert_eq!(tab.scratchpad.get(), Some(Scratchpad::Blue));
    assert!(tab.flags.dirty.get());
    assert!(tab.status_state.has_edit());

    std::fs::write(&blue, "café\r\nnotes").unwrap();
    window.request_close_active_tab();
    assert_eq!(std::fs::read_to_string(&blue).unwrap(), "café\r\nnotes!");
    assert_eq!(window.tab_view.n_pages(), 1);
    red_tab.editor_buffer.insert_at_cursor("!");
    wait_for(|| !red_tab.flags.dirty.get());
    assert_eq!(std::fs::read_to_string(&red).unwrap(), red_base);
    assert!(red.with_extension("journal").exists());
    red_tab.editor_buffer.insert_at_cursor("?");
    window.request_close_window();

    let reopened = AppWindow::with_store(app, store.clone());
    assert!(reopened.active_tab().is_empty_untitled());
    reopened.open_scratchpad(Scratchpad::Red);
    assert_eq!(
        reopened.active_tab().current_text(),
        format!("{red_base}!?")
    );
    reopened.request_close_active_tab();
    reopened.open_scratchpad(Scratchpad::Blue);
    assert_eq!(reopened.active_tab().current_text(), "café\r\nnotes!");
    reopened.active_tab().editor_buffer.set_text("");
    reopened.request_close_active_tab();
    assert_eq!(std::fs::read_to_string(&blue).unwrap(), "");
    assert!(reopened.active_tab().is_empty_untitled());
    assert!(reopened.active_tab().page().icon().is_none());
    reopened.window.destroy();
}

fn pinned_script_status_scenario(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    let status = super::pinned_script_status("Wait 10 Seconds");
    let row_btn = gtk::Button::new();
    row_btn.set_child(Some(&status));
    let key = (PathBuf::from("/test/wait-10s.py"), "Wait".to_string());
    window.pinned_popover_rows.borrow_mut().insert(
        key.clone(),
        super::PinnedRowWidgets {
            row_btn: row_btn.clone(),
            status: status.clone(),
        },
    );
    let running = status.child_by_name("running").unwrap();
    let running_label = running.first_child().unwrap();
    assert!(!running_label.has_css_class("success"));
    assert!(running_label.has_css_class("dim-label"));
    let cancel_icon = running.last_child().unwrap();
    assert!(cancel_icon.has_css_class("error"));
    let cancel_icon = cancel_icon.downcast::<gtk::Image>().unwrap();
    assert_eq!(
        cancel_icon.icon_name().as_deref(),
        Some("action-unavailable-symbolic")
    );
    assert!(cancel_icon.has_css_class("based-running-cancel-icon"));

    let add_running_preset = |id: u64, preset_key: &(PathBuf, String)| {
        window.running_bg_scripts.borrow_mut().push(
            super::script_actions::BackgroundScriptRun::dummy_running_preset(
                id,
                preset_key.0.clone(),
                preset_key.1.clone(),
            ),
        );
    };
    let finish_running_preset = |preset_key: &(PathBuf, String)| {
        let canon = crate::core::script_state::canonical_script_key(&preset_key.0);
        window.running_bg_scripts.borrow_mut().retain(|run| {
            run.display_name_for_test() != preset_key.1
                || crate::core::script_state::canonical_script_key(&run.script_path_for_test())
                    != canon
        });
        window.sync_pinned_row(preset_key);
        window.refresh_pinned_scripts();
    };

    add_running_preset(1, &key);
    window.sync_pinned_row(&key);
    assert_eq!(status.visible_child_name().as_deref(), Some("running"));
    // Finishing while the popover stays open keeps a "Running…" row frozen
    // so it cannot silently flip into a launch row.
    finish_running_preset(&key);
    assert_eq!(status.visible_child_name().as_deref(), Some("running"));
    assert!(row_btn.is_sensitive());

    // Clicking a "Running…" row whose script already finished while the popover
    // stayed open must dismiss the popover without launching a new run.
    let tab = window.active_tab();
    let gear = tab.status.scripts_button().unwrap();
    let other_key = (PathBuf::from("/test/other.py"), "Other".to_string());
    add_running_preset(2, &key);
    add_running_preset(3, &other_key);
    window.refresh_pinned_scripts();
    window.open_pinned_scripts_popover(gear);
    let refresh_btn = window
        .open_pinned_popover
        .borrow()
        .as_ref()
        .expect("open popover tracked")
        .refresh_btn
        .clone();
    assert_eq!(refresh_btn.opacity(), 0.0);
    assert!(!refresh_btn.is_sensitive());
    assert!(!refresh_btn.is_focusable());
    let pop_status = {
        let rows = window.pinned_popover_rows.borrow();
        rows.get(&key)
            .expect("running row present in popover")
            .status
            .clone()
    };
    assert_eq!(pop_status.visible_child_name().as_deref(), Some("running"));
    finish_running_preset(&key);
    assert_eq!(
        pop_status.visible_child_name().as_deref(),
        Some("running"),
        "row must stay visually frozen while popover remains open"
    );
    assert_eq!(
        refresh_btn.opacity(),
        1.0,
        "refresh icon must appear once live state diverges from open popover"
    );
    assert!(refresh_btn.is_sensitive());
    assert!(refresh_btn.is_focusable());

    // Clicking the header refresh icon rebuilds the popover in place and clears
    // the stale indicator without closing the popover.
    refresh_btn.emit_clicked();
    {
        let rows = window.pinned_popover_rows.borrow();
        assert!(
            !rows.contains_key(&key),
            "finished unpinned script must be removed after in-place refresh"
        );
        assert!(rows.contains_key(&other_key));
    }
    let refreshed_btn = window
        .open_pinned_popover
        .borrow()
        .as_ref()
        .expect("popover must stay open after in-place refresh")
        .refresh_btn
        .clone();
    assert_eq!(refreshed_btn.opacity(), 0.0);
    assert!(!refreshed_btn.is_sensitive());

    // Finish the remaining script while open (with a third placeholder keeping
    // the gear visible) and verify clicking its frozen Running… row dismisses
    // the popover without falling through to run_pinned_preset.
    let third_key = (PathBuf::from("/test/third.py"), "Third".to_string());
    add_running_preset(4, &third_key);
    let other_row_btn = window
        .pinned_popover_rows
        .borrow()
        .get(&other_key)
        .expect("other running row present")
        .row_btn
        .clone();
    finish_running_preset(&other_key);
    assert_eq!(refreshed_btn.opacity(), 1.0);
    window.last_toast.borrow_mut().take();
    other_row_btn.emit_clicked();
    wait_for(|| window.pinned_popover_rows.borrow().is_empty());
    assert!(window.open_pinned_popover.borrow().is_none());
    assert!(
        window.last_toast.borrow().is_none(),
        "clicking a finished Running… row must not fall through to run_pinned_preset"
    );
    finish_running_preset(&third_key);

    // Verify popover keyboard navigation (Up/Down wrap, Left/Right near-aliases,
    // Delete and right-click on pending stderr rows).
    let stderr1 = Rc::new(std::cell::RefCell::new(
        super::script_actions::BackgroundRunShared::dummy_for_test(101, "Stderr One"),
    ));
    let stderr2 = Rc::new(std::cell::RefCell::new(
        super::script_actions::BackgroundRunShared::dummy_for_test(102, "Stderr Two"),
    ));
    window.register_pending_stderr(&stderr1);
    window.register_pending_stderr(&stderr2);
    add_running_preset(5, &key);
    window.refresh_pinned_scripts();
    window.open_pinned_scripts_popover(gear);

    let script_row_btn = window
        .pinned_popover_rows
        .borrow()
        .get(&key)
        .expect("script row present")
        .row_btn
        .clone();
    let list_box = script_row_btn
        .parent()
        .and_downcast::<gtk::Box>()
        .expect("popover list box");
    let content = script_row_btn
        .ancestor(gtk::Popover::static_type())
        .and_downcast::<gtk::Popover>()
        .and_then(|pop| pop.child())
        .and_downcast::<gtk::Box>()
        .expect("popover content box");
    let nav_keys = {
        let ctrls = content.observe_controllers();
        (0..ctrls.n_items())
            .filter_map(|i| ctrls.item(i)?.downcast::<gtk::EventControllerKey>().ok())
            .find(|c| c.name().as_deref() == Some("based-pinned-popover-nav"))
            .expect("popover nav controller")
    };
    let send_nav = |key: gdk::Key| -> bool {
        nav_keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()])
    };
    let filter_entry = content
        .last_child()
        .and_downcast::<gtk::Entry>()
        .expect("filter entry");
    // Locate stderr_box (1st child of list_box inside the scrolled window).
    let stderr_box = list_box
        .first_child()
        .and_downcast::<gtk::Box>()
        .expect("stderr box");
    let stderr_row1 = stderr_box
        .first_child()
        .and_downcast::<gtk::Overlay>()
        .unwrap();
    let stderr_row1_btn = stderr_row1.child().and_downcast::<gtk::Button>().unwrap();
    let stderr_row1_dismiss = stderr_row1
        .last_child()
        .and_downcast::<gtk::Button>()
        .unwrap();
    let stderr_row2 = stderr_row1
        .next_sibling()
        .and_downcast::<gtk::Overlay>()
        .unwrap();
    let stderr_row2_btn = stderr_row2.child().and_downcast::<gtk::Button>().unwrap();

    let entry_focused =
        || filter_entry.is_focus() || filter_entry.delegate().is_some_and(|d| d.is_focus());
    wait_for(entry_focused);
    // The gap between the lowest list row and the Filter entry must not
    // change across a type/backspace cycle (no first-keystroke shrink), and
    // the scroller must not hold slack below a short filtered list.
    let scroller = list_box
        .parent()
        .and_then(|viewport| viewport.parent())
        .and_downcast::<gtk::ScrolledWindow>()
        .expect("pinned list scroller");
    let empty_label = list_box
        .last_child()
        .and_downcast::<gtk::Label>()
        .expect("no-matching label");
    let gap_below = |widget: &gtk::Widget| -> Option<f32> {
        let entry_bounds = filter_entry.compute_bounds(&content)?;
        let row_bounds = widget.compute_bounds(&content)?;
        Some(entry_bounds.y() - (row_bounds.y() + row_bounds.height()))
    };
    wait_for(|| {
        scroller.height() > 0
            && scroller.height() == list_box.height()
            && gap_below(script_row_btn.upcast_ref()).is_some_and(|gap| gap > 0.0)
    });
    let initial_gap = gap_below(script_row_btn.upcast_ref()).expect("initial gap");
    // Use get_visible() (the row's own flag, set by the filter) rather than
    // is_visible(): the latter also requires every ancestor to be visible,
    // which fails while the popover is unmapped under X11 in the smoke test.
    filter_entry.set_text("wait");
    wait_for(|| {
        script_row_btn.get_visible()
            && gap_below(script_row_btn.upcast_ref())
                .is_some_and(|gap| (gap - initial_gap).abs() <= 2.0)
    });
    filter_entry.set_text("zzz");
    wait_for(|| {
        empty_label.get_visible()
            && scroller.height() > 0
            && scroller.height() == list_box.height()
            && gap_below(empty_label.upcast_ref()).is_some_and(|gap| gap > 0.0)
    });
    filter_entry.set_text("");
    wait_for(|| {
        script_row_btn.get_visible()
            && !empty_label.get_visible()
            && gap_below(script_row_btn.upcast_ref())
                .is_some_and(|gap| (gap - initial_gap).abs() <= 2.0)
    });
    // Down from Filter wraps to first stderr row; Up wraps back to Filter.
    assert!(send_nav(gdk::Key::Down));
    assert!(stderr_row1_btn.is_focus());
    assert!(send_nav(gdk::Key::Up));
    assert!(entry_focused());
    // Left from empty Filter steps to script row; Right returns to Filter.
    assert!(send_nav(gdk::Key::Left));
    assert!(script_row_btn.is_focus());
    assert!(send_nav(gdk::Key::Right));
    assert!(entry_focused());
    // On a stderr row, Right moves to its dismiss button and Left returns.
    assert!(send_nav(gdk::Key::Down));
    assert!(stderr_row1_btn.is_focus());
    assert!(send_nav(gdk::Key::Right));
    assert!(stderr_row1_dismiss.is_focus());
    assert!(send_nav(gdk::Key::Left));
    assert!(stderr_row1_btn.is_focus());
    // Delete dismisses stderr row 1 and moves focus to stderr row 2.
    assert!(send_nav(gdk::Key::Delete));
    assert!(!stderr_row1.get_visible());
    assert_eq!(window.pending_stderr_runs.borrow().len(), 1);
    assert!(stderr_row2_btn.is_focus());
    // Right-click on stderr row 2 dismisses it as well.
    let stderr2_right_click = {
        let ctrls = stderr_row2.observe_controllers();
        (0..ctrls.n_items())
            .filter_map(|i| ctrls.item(i)?.downcast::<gtk::GestureClick>().ok())
            .find(|g| g.button() == gdk::BUTTON_SECONDARY)
            .expect("stderr row right-click gesture")
    };
    stderr2_right_click.emit_by_name::<()>("released", &[&1i32, &4.0f64, &4.0f64]);
    assert!(!stderr_row2.get_visible());
    assert!(window.pending_stderr_runs.borrow().is_empty());

    // F5 does nothing while fresh, then refreshes in place once stale.
    let pop = content
        .ancestor(gtk::Popover::static_type())
        .and_downcast::<gtk::Popover>()
        .expect("popover ancestor");
    assert!(!send_nav(gdk::Key::F5));
    add_running_preset(6, &other_key);
    finish_running_preset(&key);
    assert!(send_nav(gdk::Key::F5));
    assert!(window.open_pinned_popover.borrow().is_some());
    assert!(!window.pinned_popover_rows.borrow().contains_key(&key));
    assert!(window.pinned_popover_rows.borrow().contains_key(&other_key));

    // Close popover and clean up test state.
    pop.popdown();
    wait_for(|| window.open_pinned_popover.borrow().is_none());
    finish_running_preset(&other_key);

    // Exercise the same action as F9 without reading or writing the user's
    // installed scripts or Run Script state.
    window.window.remove_action("run-script");
    let action = gio::SimpleAction::new("run-script", None);
    let opened = Rc::new(std::cell::Cell::new(0));
    let activations = opened.clone();
    action.connect_activate(move |_, _| activations.set(activations.get() + 1));
    window.window.add_action(&action);

    tab.status.set_pinned_scripts_visible(true);
    let controllers = gear.observe_controllers();
    let right_click = (0..controllers.n_items())
        .filter_map(|index| {
            controllers
                .item(index)?
                .downcast::<gtk::GestureClick>()
                .ok()
        })
        .find(|gesture| gesture.button() == gtk::gdk::BUTTON_SECONDARY)
        .unwrap();
    gear.emit_clicked();
    assert_eq!(opened.get(), 0, "left-click must not invoke Run Script");
    right_click.emit_by_name::<()>("pressed", &[&1i32, &4.0f64, &4.0f64]);
    assert_eq!(opened.get(), 1);
    tab.status.set_pinned_scripts_running(true);
    right_click.emit_by_name::<()>("pressed", &[&1i32, &4.0f64, &4.0f64]);
    assert_eq!(opened.get(), 2);

    window.window.destroy();
}

fn behavior_session_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let data_dir = dir.join("behavior-test");
    let scratchpads = data_dir.join("scratchpads");
    let session_dir = data_dir.join("session");
    let settings_path = data_dir.join("behavior");
    let file = dir.join("remembered.txt");
    let with_tabs = dir.join("remembered-with-tabs.txt");
    let notes_md = dir.join("remembered.md");
    let missing = dir.join("remembered-missing.txt");
    let folder = dir.join("remembered-folder");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(&file, "last saved").unwrap();
    std::fs::write(&with_tabs, "original text").unwrap();
    std::fs::write(&notes_md, "# Remembered\n").unwrap();
    std::fs::write(&missing, "will disappear").unwrap();
    let make_window = || {
        AppWindow::with_parts(
            app,
            store.clone(),
            crate::core::trash::TrashStore::at(data_dir.join("trash")),
            false,
            RecentDocuments::disabled(),
            scratchpads.clone(),
            Some(data_dir.clone()),
        )
    };
    let window = make_window();
    assert_eq!(window.behavior.borrow().clone(), Behavior::default());
    window.window.present();
    window.open_path_in_tab(&file, false);
    let original = window.active_tab();
    let existing_diff = window.ensure_diff_for_test();
    window.open_scratchpad(Scratchpad::Blue);
    let pad = window.active_tab();
    pad.editor_buffer.insert_at_cursor("notes\twith tabs");
    assert!(pad.scratchpad_save_timer.borrow().is_some());

    window
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    let settings_dialog = window.window.visible_dialog().unwrap();
    let stack = app_data_stack(&settings_dialog);
    stack.set_visible_child_name("behavior");
    let page = stack.child_by_name("behavior").unwrap();
    let rows = widgets(&page);
    let restore = find_response_button(&page, "Restore Defaults").unwrap();
    assert!(!restore.is_sensitive());
    let remember_session = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::SwitchRow>().ok())
        .find(|row| row.title() == "Remember session state")
        .unwrap();
    assert!(remember_session.is_active());
    remember_session.set_active(false);
    assert!(!Behavior::load(&settings_path).remember_session);
    remember_session.set_active(true);
    assert!(Behavior::load(&settings_path).remember_session);
    let remember_recent = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::SwitchRow>().ok())
        .find(|row| row.title() == "Remember recent files and folders")
        .unwrap();
    assert!(remember_recent.is_active());
    remember_recent.set_active(false);
    assert!(!Behavior::load(&settings_path).remember_recent);
    remember_recent.set_active(true);
    let auto_indent = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::SwitchRow>().ok())
        .find(|row| row.title() == "Auto Indentation")
        .unwrap();
    assert!(auto_indent.is_active());
    assert!(original.editor_view.is_auto_indent());
    auto_indent.set_active(false);
    assert!(!original.editor_view.is_auto_indent());
    assert!(!pad.editor_view.is_auto_indent());
    let tab_width = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::SpinRow>().ok())
        .find(|row| row.title() == "Tab Width")
        .unwrap();
    assert_eq!(tab_width.value(), 2.0);
    tab_width.set_value(8.0);
    assert_eq!(original.editor_view.tab_width(), 8);
    assert_eq!(pad.editor_view.tab_width(), 8);
    assert!(
        existing_diff
            .views()
            .iter()
            .all(|view| view.tab_width() == 8)
    );
    assert!(!Behavior::load(&settings_path).auto_indentation);
    assert_eq!(Behavior::load(&settings_path).tab_width, 8);
    let spell_check = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::ActionRow>().ok())
        .find(|row| row.title() == "Spell Check Language")
        .unwrap();
    let spell_popover = widgets(spell_check.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Popover>().ok())
        .expect("Spell Check Language popover");
    let spell_suffix = widgets(spell_check.upcast_ref())
        .into_iter()
        .find(|widget| widget.has_css_class("suffixes") && widget.is::<gtk::Box>())
        .and_then(|suffixes| suffixes.first_child())
        .expect("tooltip suffix box");
    let find_spell_button = |name: &str| {
        widgets(spell_popover.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|btn| {
                widgets(btn.upcast_ref())
                    .into_iter()
                    .filter_map(|w| w.downcast::<gtk::Label>().ok())
                    .any(|label| label.text() == name)
            })
    };
    let spell_inline_text = || {
        widgets(spell_suffix.upcast_ref())
            .into_iter()
            .find_map(|w| w.downcast::<gtk::Label>().ok())
            .map(|label| label.text().to_string())
    };
    assert_eq!(spell_inline_text().as_deref(), Some("Off"));
    assert!(find_spell_button("Off").is_some());
    let personal_dict_row = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::ActionRow>().ok())
        .find(|row| row.title() == "Personal Dictionary")
        .expect("Personal Dictionary row");
    let edit_dict_btn = widgets(personal_dict_row.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Button>().ok())
        .expect("Personal Dictionary Edit button");
    assert!(!edit_dict_btn.is_sensitive());
    let languages = crate::ui::spelling::languages();
    let english = languages
        .iter()
        .find(|language| language.code == "en_US")
        .expect("English (United States) dictionary installed");
    find_spell_button(&english.name).unwrap().emit_clicked();
    assert_eq!(
        Behavior::load(&settings_path)
            .spell_check_language
            .as_deref(),
        Some("en_US")
    );
    assert!(window.spelling.borrow().is_enabled());
    assert!(edit_dict_btn.is_sensitive());
    find_spell_button("Off").unwrap().emit_clicked();
    assert_eq!(Behavior::load(&settings_path).spell_check_language, None);
    assert!(!window.spelling.borrow().is_enabled());
    assert!(!edit_dict_btn.is_sensitive());
    find_spell_button(&english.name).unwrap().emit_clicked();
    assert!(edit_dict_btn.is_sensitive());
    let spaces = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::SpinRow>().ok())
        .find(|row| row.title() == "Spaces per Indent")
        .unwrap();
    assert_eq!(spaces.value(), 2.0);
    spaces.set_value(3.0);
    assert_eq!(Behavior::load(&settings_path).spaces_per_indent, 3);
    assert_eq!(pad.editor_view.tab_width(), 8);
    let character = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::ComboRow>().ok())
        .find(|row| row.title() == "Indentation Character")
        .unwrap();
    assert_eq!(character.selected(), 0);
    character.set_selected(1);
    assert!(!pad.editor_view.is_insert_spaces_instead_of_tabs());
    assert_eq!(
        Behavior::load(&settings_path).indentation_character,
        crate::core::indent::IndentStyle::Tabs
    );
    let autosave = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::ComboRow>().ok())
        .find(|row| row.title() == "Scratchpad autosave")
        .unwrap();
    assert_eq!(autosave.selected(), 1);
    autosave.set_selected(2);
    assert_eq!(
        Behavior::load(&settings_path).scratchpad_autosave,
        ScratchpadAutosave::SixtySeconds
    );
    autosave.set_selected(3);
    assert!(pad.scratchpad_save_timer.borrow().is_none());
    assert!(!Scratchpad::Blue.path(&scratchpads).exists());
    assert!(!session_dir.exists());
    assert!(restore.is_sensitive());
    find_response_button(&page, "Close").unwrap().emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());

    window.open_path_in_tab(&with_tabs, false);
    window.open_path_in_tab(&notes_md, false);
    let md_tab = window.tab_for_open_path(&notes_md).unwrap();
    window.set_read_only_for(&md_tab, true);
    window.set_word_wrap_for(&md_tab, false);
    window.enter_markdown_preview_for(&md_tab);
    window.open_path_in_tab(&missing, false);
    window.new_tab_and_select();
    window.set_explorer_folder(&folder);
    window.paned.set_position(312);
    window.set_explorer_visible(false);
    window.tab_view.set_selected_page(pad.page());
    original.editor_buffer.insert_at_cursor("discard this");
    window.request_close_window();
    let prompt = window.window.visible_dialog().unwrap();
    find_response_button(prompt.upcast_ref(), "Discard Changes")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.close_state.get().is_close_allowed());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "last saved");
    let layout = SessionLayout::load(&session_dir).unwrap();
    assert_eq!(
        layout.tabs,
        [
            SessionTab::File {
                path: file.clone(),
                view: TabViewState::default(),
            },
            SessionTab::Scratchpad {
                pad: Scratchpad::Blue,
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: with_tabs.clone(),
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: notes_md.clone(),
                view: TabViewState {
                    read_only: true,
                    word_wrap: false,
                    markdown_preview: true,
                },
            },
            SessionTab::File {
                path: missing.clone(),
                view: TabViewState::default(),
            },
        ]
    );
    assert_eq!(layout.active, Some(1));
    assert_eq!(layout.sidebar.as_ref().unwrap().width, 312);

    std::fs::write(&with_tabs, "target:\n\tliteral\ttab\n").unwrap();
    std::fs::remove_file(&missing).unwrap();
    let reopened = make_window();
    reopened.restore_session(false);
    reopened.materialize_selected();
    reopened.window.present();
    assert_eq!(reopened.tab_view.n_pages(), 4);
    assert_eq!(reopened.tabs.borrow().len(), 1);
    assert_eq!(reopened.shells.borrow().len(), 3);
    assert_eq!(
        reopened.active_tab().scratchpad.get(),
        Some(Scratchpad::Blue)
    );
    assert_eq!(reopened.active_tab().current_text(), "notes\twith tabs");
    assert!(reopened.active_tab().editor_view.is_editable());
    let md_shell = reopened.shell_for_canonical_path(&notes_md).unwrap();
    reopened.tab_view.set_selected_page(&md_shell.page);
    let restored_md = reopened.tab_for_open_path(&notes_md).unwrap();
    assert!(restored_md.flags.read_only.get());
    assert!(!restored_md.word_wrap.get());
    assert!(restored_md.markdown_active());
    let tabs_shell = reopened.shell_for_canonical_path(&with_tabs).unwrap();
    reopened.tab_view.set_selected_page(&tabs_shell.page);
    let restored_tab = reopened.tab_for_open_path(&with_tabs).unwrap();
    assert!(restored_tab.editor_view.is_editable());
    assert!(!restored_tab.editor_view.is_insert_spaces_instead_of_tabs());
    assert!(!restored_tab.editor_view.is_auto_indent());
    assert_eq!(restored_tab.editor_view.tab_width(), 8);
    assert!(
        reopened
            .ensure_diff_page(&restored_tab)
            .views()
            .iter()
            .all(|view| view.tab_width() == 8)
    );
    assert_eq!(restored_tab.current_text(), "target:\n\tliteral\ttab\n");
    assert_eq!(reopened.explorer.root_folder(), Some(folder));
    assert!(!reopened.explorer.root.is_visible());
    assert!(reopened.explorer.is_listing_pending());
    assert_eq!(reopened.paned.position(), 312);
    assert_eq!(
        reopened.behavior.borrow().clone().scratchpad_autosave,
        ScratchpadAutosave::OnClose
    );

    reopened
        .new_tab_and_select()
        .editor_buffer
        .insert_at_cursor("don't remember this draft");
    reopened.request_close_window();
    let prompt = reopened.window.visible_dialog().unwrap();
    find_response_button(prompt.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    wait_for(|| reopened.window.visible_dialog().is_none());
    assert_eq!(SessionLayout::load(&session_dir).unwrap(), layout);
    reopened.window.destroy();

    let explicit_folder = make_window();
    explicit_folder.restore_session(true);
    explicit_folder.materialize_selected();
    assert!(explicit_folder.explorer.root_folder().is_none());
    assert_eq!(explicit_folder.paned.position(), 312);
    explicit_folder
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    let dialog = explicit_folder.window.visible_dialog().unwrap();
    let stack = app_data_stack(&dialog);
    assert_eq!(stack.visible_child_name().as_deref(), Some("appearance"));
    let focused_tab = dialog
        .focus()
        .and_then(|w| w.downcast::<gtk::ToggleButton>().ok())
        .unwrap();
    assert!(focused_tab.is_active());
    let focused_label = widgets(focused_tab.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Label>().ok())
        .map(|l| l.text().to_string());
    assert_eq!(focused_label.as_deref(), Some("Appearance"));
    stack.set_visible_child_name("behavior");
    let page = stack.child_by_name("behavior").unwrap();
    let restore = find_response_button(&page, "Restore Defaults").unwrap();
    assert!(restore.is_sensitive());
    restore.emit_clicked();
    assert!(!restore.is_sensitive());
    assert_eq!(
        explicit_folder.behavior.borrow().clone(),
        Behavior::default()
    );
    assert_eq!(Behavior::load(&settings_path), Behavior::default());
    assert_eq!(SessionLayout::load(&session_dir).unwrap(), layout);
    assert!(explicit_folder.active_tab().editor_view.is_auto_indent());
    assert_eq!(explicit_folder.active_tab().editor_view.tab_width(), 2);
    find_response_button(&page, "Close").unwrap().emit_clicked();
    wait_for(|| explicit_folder.window.visible_dialog().is_none());
    explicit_folder
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    let dialog = explicit_folder.window.visible_dialog().unwrap();
    let stack = app_data_stack(&dialog);
    assert_eq!(stack.visible_child_name().as_deref(), Some("behavior"));
    let focused_tab = dialog
        .focus()
        .and_then(|w| w.downcast::<gtk::ToggleButton>().ok())
        .unwrap();
    assert!(focused_tab.is_active());
    let focused_label = widgets(focused_tab.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Label>().ok())
        .map(|l| l.text().to_string());
    assert_eq!(focused_label.as_deref(), Some("Behavior"));
    let page = stack.child_by_name("behavior").unwrap();
    assert!(
        !find_response_button(&page, "Restore Defaults")
            .unwrap()
            .is_sensitive()
    );
    explicit_folder.window.destroy();
}

fn recent_toggle_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let data_dir = dir.join("recent-toggle");
    std::fs::create_dir_all(&data_dir).unwrap();
    let recent_state = data_dir.join("recent");
    let folders_state = data_dir.join("recent-folders");
    let first_file = dir.join("recent-toggle-first.txt");
    let second_file = dir.join("recent-toggle-second.txt");
    let third_file = dir.join("recent-toggle-third.txt");
    for path in [&first_file, &second_file, &third_file] {
        std::fs::write(path, "text\n").unwrap();
    }
    let folder_a = dir.join("recent-toggle-a");
    let folder_b = dir.join("recent-toggle-b");
    let folder_child = folder_a.join("child");
    std::fs::create_dir_all(&folder_child).unwrap();
    std::fs::write(folder_child.join("nested.txt"), "nested\n").unwrap();
    std::fs::create_dir_all(&folder_b).unwrap();
    let first = first_file.canonicalize().unwrap();
    let third = third_file.canonicalize().unwrap();
    let folder_a = folder_a.canonicalize().unwrap();
    let folder_b = folder_b.canonicalize().unwrap();

    let window = AppWindow::with_parts(
        app,
        store.clone(),
        crate::core::trash::TrashStore::at(data_dir.join("trash")),
        false,
        RecentDocuments::at(recent_state.clone()),
        data_dir.join("scratchpads"),
        Some(data_dir.clone()),
    );
    window
        .explorer
        .set_recent_folders_for_test(RecentDocuments::at(folders_state.clone()));
    window.window.present();
    assert!(window.behavior.borrow().clone().remember_recent);

    AppWindow::open_path(&window, &first_file);
    window.set_explorer_folder(&folder_a);
    assert_eq!(window.recent_entries(), vec![first.clone()]);
    assert_eq!(
        window.explorer.existing_recent_folders(),
        vec![folder_a.clone()]
    );
    let folder_child = folder_child.canonicalize().unwrap();
    window.explorer.activate_for_test(0);
    assert_eq!(window.explorer.root_folder(), Some(folder_child.clone()));
    assert_eq!(
        window.explorer.existing_recent_folders(),
        vec![folder_a.clone()]
    );
    for _ in 0..2 {
        window
            .window
            .lookup_action("parent-folder")
            .unwrap()
            .activate(None);
    }
    assert_eq!(
        window.explorer.existing_recent_folders(),
        vec![folder_a.clone()]
    );
    window.open_button.emit_clicked();
    assert_eq!(window.open_recent_rows.borrow().len(), 1);
    window.open_popover.popdown();

    let settings = window.behavior.borrow().clone();
    window
        .apply_behavior(Behavior {
            remember_recent: false,
            ..settings
        })
        .unwrap();
    assert!(!recent_state.exists());
    assert!(!folders_state.exists());
    assert!(window.recent_entries().is_empty());
    assert!(window.explorer.existing_recent_folders().is_empty());

    // Opening files and folders while disabled neither records them nor
    // recreates the deleted state files.
    AppWindow::open_path(&window, &second_file);
    window.set_explorer_folder(&folder_b);
    assert!(!recent_state.exists());
    assert!(!folders_state.exists());
    window.open_button.emit_clicked();
    assert!(window.open_recent_rows.borrow().is_empty());
    window.open_popover.popdown();

    // Re-enabling starts from an empty history and resumes recording.
    let settings = window.behavior.borrow().clone();
    window
        .apply_behavior(Behavior {
            remember_recent: true,
            ..settings
        })
        .unwrap();
    assert!(window.recent_entries().is_empty());
    assert!(window.explorer.existing_recent_folders().is_empty());
    AppWindow::open_path(&window, &third_file);
    window.set_explorer_folder(&folder_a);
    assert_eq!(window.recent.pruned_entries(), vec![third]);
    assert_eq!(window.explorer.existing_recent_folders(), vec![folder_a]);
    window.window.destroy();

    // A persisted off setting clears existing state at startup.
    let startup_dir = dir.join("recent-toggle-startup");
    std::fs::create_dir_all(&startup_dir).unwrap();
    let startup_state = startup_dir.join("recent");
    RecentDocuments::at(startup_state.clone()).record(&first);
    assert!(startup_state.exists());
    Behavior {
        remember_recent: false,
        ..Behavior::default()
    }
    .save(&startup_dir.join("behavior"))
    .unwrap();
    let startup = AppWindow::with_parts(
        app,
        store.clone(),
        crate::core::trash::TrashStore::at(startup_dir.join("trash")),
        false,
        RecentDocuments::at(startup_state.clone()),
        startup_dir.join("scratchpads"),
        Some(startup_dir),
    );
    assert!(!startup_state.exists());
    assert!(startup.recent_entries().is_empty());
    startup.window.destroy();

    // A state path that cannot be removed reports the cleanup failure.
    let blocked_dir = dir.join("recent-toggle-blocked");
    std::fs::create_dir_all(&blocked_dir).unwrap();
    let blocked_state = blocked_dir.join("recent");
    std::fs::create_dir_all(&blocked_state).unwrap();
    let blocked = AppWindow::with_parts(
        app,
        store.clone(),
        crate::core::trash::TrashStore::at(blocked_dir.join("trash")),
        false,
        RecentDocuments::at(blocked_state),
        blocked_dir.join("scratchpads"),
        Some(blocked_dir),
    );
    let err = blocked
        .apply_behavior(Behavior {
            remember_recent: false,
            ..Behavior::default()
        })
        .unwrap_err();
    assert!(
        err.to_string()
            .starts_with("could not clear recent history:")
    );
    assert!(!blocked.behavior.borrow().clone().remember_recent);
    assert!(blocked.recent_entries().is_empty());
    blocked.window.destroy();
}

fn recent_menu_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let state = dir.join("recent-state");
    let first_file = dir.join("recent-first.txt");
    let second_file = dir.join("recent-second.txt");
    std::fs::write(&first_file, "first\n").unwrap();
    std::fs::write(&second_file, "second\n").unwrap();

    let window = AppWindow::with_parts(
        app,
        store.clone(),
        crate::core::trash::TrashStore::at(dir.join("trash")),
        false,
        RecentDocuments::at(state.clone()),
        dir.join("scratchpads"),
        None,
    );
    window.window.present();
    AppWindow::open_path(&window, &first_file);
    AppWindow::open_path(&window, &second_file);
    let first = first_file.canonicalize().unwrap();
    let second = second_file.canonicalize().unwrap();

    assert_eq!(
        window.recent.pruned_entries(),
        vec![second.clone(), first.clone()]
    );
    assert_eq!(
        std::fs::read_to_string(&state).unwrap(),
        format!("{}\n{}\n", second.display(), first.display())
    );

    // Clicking the button opens the menu when there are recent paths. The
    // button's shortcut tooltip is suppressed while the menu is showing.
    assert_eq!(
        window.open_button.tooltip_text().as_deref(),
        Some("Open File (Alt+O)")
    );
    window.open_button.emit_clicked();
    assert!(window.open_popover.is_visible());
    assert!(window.open_button.tooltip_text().is_none());
    let model = window.open_popover.menu_model().expect("open menu model");
    assert_eq!(model.n_items(), 3);
    let label = |menu: &gio::MenuModel, index: i32| {
        menu.item_attribute_value(index, gio::MENU_ATTRIBUTE_LABEL, None)
            .and_then(|value| value.get::<String>())
    };
    assert_eq!(label(&model, 0).as_deref(), Some("Open location"));
    assert_eq!(
        model
            .item_attribute_value(0, "custom", None)
            .and_then(|value| value.get::<String>())
            .as_deref(),
        Some("open-location")
    );
    let recents = model.item_link(1, gio::MENU_LINK_SECTION).unwrap();
    assert_eq!(recents.n_items(), 2);
    assert_eq!(label(&recents, 0).as_deref(), Some("recent-second.txt"));
    assert_eq!(label(&recents, 1).as_deref(), Some("recent-first.txt"));
    let custom = |menu: &gio::MenuModel, index: i32| {
        menu.item_attribute_value(index, "custom", None)
            .and_then(|value| value.get::<String>())
    };
    assert_eq!(custom(&recents, 0).as_deref(), Some("recent-0"));
    assert_eq!(custom(&recents, 1).as_deref(), Some("recent-1"));

    let rows = window.open_recent_rows.borrow().clone();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].root.parent().is_some());
    let content = rows[0]
        .open
        .child()
        .unwrap()
        .downcast::<gtk::Box>()
        .unwrap();
    assert_eq!(content.orientation(), gtk::Orientation::Vertical);
    let name_label = content
        .first_child()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(name_label.label().as_str(), "recent-second.txt");
    assert!(name_label.attributes().is_some());
    assert!(rows[0].open.tooltip_text().is_none());
    assert!(rows[0].trash.tooltip_text().is_none());
    let directory_label = content
        .last_child()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(
        directory_label.label().as_str(),
        format!("{}/", second.parent().unwrap().to_string_lossy())
    );
    assert!(directory_label.has_css_class("dim-label"));
    assert!(directory_label.has_css_class("caption"));
    assert_eq!(
        rows[0].trash.icon_name().as_deref(),
        Some("window-close-symbolic")
    );
    assert!(rows[0].trash.has_css_class("circular"));
    assert_eq!(
        rows[0].root.child().as_ref(),
        Some(rows[0].open.upcast_ref::<gtk::Widget>())
    );
    assert_eq!(
        rows[0].root.last_child().as_ref(),
        Some(rows[0].trash.upcast_ref::<gtk::Widget>())
    );
    // Delete on a focused recent row hides it via its overlay button.
    let open_nav = named_key_controller(window.open_popover.upcast_ref(), "based-open-popover-nav");
    assert!(open_nav.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Down,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    assert!(rows[0].open.is_focus());
    assert!(open_nav.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Right,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    assert!(rows[0].trash.is_focus());
    assert!(open_nav.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Left,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    assert!(rows[0].open.is_focus());
    window.open_popover.popdown();
    assert_eq!(
        window.open_button.tooltip_text().as_deref(),
        Some("Open File (Alt+O)")
    );

    // Reopening the menu replaces the custom rows instead of reusing stale
    // ones.
    window.open_button.emit_clicked();
    assert!(window.open_button.tooltip_text().is_none());
    let rows = window.open_recent_rows.borrow().clone();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.root.parent().is_some()));
    window.open_popover.popdown();
    assert_eq!(
        window.open_button.tooltip_text().as_deref(),
        Some("Open File (Alt+O)")
    );

    // Clicking a two-line recent row goes through the normal open flow and
    // moves the path to the front of the list.
    let first_row = rows[1].open.clone();
    first_row.emit_clicked();

    // Alt+O (`win.open-menu`) toggles the Open File popover open and closed.
    let open_menu_action = window.window.lookup_action("open-menu").unwrap();
    open_menu_action.activate(None);
    assert!(window.open_popover.is_visible());
    open_menu_action.activate(None);
    assert!(!window.open_popover.is_visible());
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(first.as_path())
    );
    assert_eq!(
        window.recent.pruned_entries(),
        vec![first.clone(), second.clone()]
    );

    // Opening a recent file switches to its tab without prompting, leaving the
    // dirty draft intact in its own tab.
    let first_tab = window.active_tab();
    first_tab
        .editor_buffer
        .place_cursor(&first_tab.editor_buffer.end_iter());
    first_tab.editor_buffer.insert_at_cursor("dirty");
    let parameter = second.to_str().unwrap().to_variant();
    window
        .window
        .lookup_action("open-recent")
        .unwrap()
        .activate(Some(&parameter));
    assert!(window.window.visible_dialog().is_none());
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(second.as_path())
    );
    assert!(first_tab.flags.dirty.get());

    // Switch back to `first` for Save As and Rename checks below.
    let parameter_first = first.to_str().unwrap().to_variant();
    window
        .window
        .lookup_action("open-recent")
        .unwrap()
        .activate(Some(&parameter_first));
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(first.as_path())
    );

    // Save As and Rename or Move record the new canonical path; the stale old
    // path is pruned when the list is next used.
    let third_file = dir.join("recent-third.txt");
    window.persist(Some(&third_file)).unwrap();
    let third = third_file.canonicalize().unwrap();
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(third.as_path())
    );
    assert_eq!(
        window.recent.pruned_entries(),
        vec![third.clone(), first.clone(), second.clone()]
    );

    window.rename_file("recent-renamed.txt");
    let renamed = dir.join("recent-renamed.txt").canonicalize().unwrap();
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(renamed.as_path())
    );
    assert_eq!(
        window.recent.pruned_entries(),
        vec![renamed.clone(), first.clone(), second.clone()]
    );

    // A missing file disappears the next time the list is used.
    std::fs::remove_file(&second_file).unwrap();
    assert_eq!(
        window.recent.pruned_entries(),
        vec![renamed.clone(), first.clone()]
    );
    assert_eq!(
        std::fs::read_to_string(&state).unwrap(),
        format!("{}\n{}\n", renamed.display(), first.display())
    );

    assert!(
        window.window.lookup_action("clear-recent").is_none(),
        "Clear Recent was removed"
    );

    window.window.destroy();
}

fn recent_trash_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let state = dir.join("recent-trash-state");
    let first_file = dir.join("recent-trash-first.txt");
    let second_file = dir.join("recent-trash-second.txt");
    std::fs::write(&first_file, "first\n").unwrap();
    std::fs::write(&second_file, "second\n").unwrap();

    let window = AppWindow::with_parts(
        app,
        store.clone(),
        crate::core::trash::TrashStore::at(dir.join("trash")),
        false,
        RecentDocuments::at(state.clone()),
        dir.join("scratchpads"),
        None,
    );
    window.window.present();
    AppWindow::open_path(&window, &first_file);
    AppWindow::open_path(&window, &second_file);
    let first = first_file.canonicalize().unwrap();
    let second = second_file.canonicalize().unwrap();
    assert_eq!(
        window.recent.pruned_entries(),
        vec![second.clone(), first.clone()]
    );

    window.open_button.emit_clicked();
    let rows = window.open_recent_rows.borrow().clone();
    assert_eq!(rows.len(), 2);

    rows[0].trash.emit_clicked();
    assert_eq!(window.recent.pruned_entries(), vec![first.clone()]);
    assert_eq!(
        std::fs::read_to_string(&state).unwrap(),
        format!("{}\n", first.display())
    );
    assert!(window.open_popover.is_visible());
    let rows = window.open_recent_rows.borrow().clone();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].open.is_focusable());

    rows[0].trash.emit_clicked();
    assert!(window.open_popover.is_visible());
    assert!(window.open_recent_rows.borrow().is_empty());
    assert!(window.recent.pruned_entries().is_empty());
    assert!(!state.exists());

    window.window.destroy();
}

fn per_tab_diff_mode_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path1 = dir.join("per-tab-diff-1.txt");
    let path2 = dir.join("per-tab-diff-2.txt");
    std::fs::write(&path1, "base\n").unwrap();
    std::fs::write(&path2, "other\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path1);
    window.window.present();
    // DiffPage is lazily instantiated: not built until Diff Mode is entered.
    assert!(window.active_tab().diff_page().is_none());
    let diff_indicator = window
        .active_tab()
        .status
        .baseline_diff_label()
        .unwrap()
        .clone();
    assert!(!diff_indicator.is_visible());
    window.create_baseline();
    assert!(!diff_indicator.is_visible());
    window.set_editor_text("changed\n");
    window.persist(None).unwrap();
    assert!(
        !window.active_tab().page().title().starts_with("▲"),
        "a baseline difference alone must not put ▲ in the tab title"
    );
    assert!(diff_indicator.is_visible());
    assert_eq!(diff_indicator.text(), "▲");
    assert_eq!(
        diff_indicator.tooltip_text().as_deref(),
        Some("Compare with baseline")
    );
    click_trailing_dot(&diff_indicator);
    assert!(window.active_tab().diff_active());
    assert!(window.active_tab().diff_page().is_some());
    window.focus_relative(1);
    window.accept_focused();
    assert!(window.has_accepted_diff());
    assert_eq!(window.active_tab().page().title(), "▲  per-tab-diff-1.txt");

    // Save As and Rename are disabled on the Diff Mode tab, while New and Open
    // remain enabled so the user can open additional tabs.
    for name in ["save-as", "rename", "reload"] {
        assert!(
            !window.window.lookup_action(name).unwrap().is_enabled(),
            "{name} must be disabled in Diff Mode"
        );
    }
    for name in ["new", "open", "open-recent"] {
        assert!(
            window.window.lookup_action(name).unwrap().is_enabled(),
            "{name} must stay enabled in Diff Mode"
        );
    }
    assert!(window.open_button.is_sensitive());
    assert!(window.new_button.is_sensitive());

    // Open Tab 2 while Tab 1 remains in Diff Mode.
    let tab1 = window.active_tab();
    AppWindow::open_path(&window, &path2);
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_eq!(tab1.page().title(), "▲  per-tab-diff-1.txt");
    assert!(!window.diff_active());
    assert!(window.active_tab().diff_page().is_none());
    for name in ["save-as", "rename", "reload"] {
        assert!(window.window.lookup_action(name).unwrap().is_enabled());
    }

    // Switching back to Tab 1 restores Diff Mode and disables Save As/Rename/Reload.
    window.tab_view.set_selected_page(tab1.page());
    assert!(window.diff_active());
    assert!(window.has_accepted_diff());
    for name in ["save-as", "rename", "reload"] {
        assert!(!window.window.lookup_action(name).unwrap().is_enabled());
    }

    // Leaving Diff Mode restores Save As, Rename, and Reload.
    window.undo_accept();
    assert_eq!(tab1.page().title(), "⇄  per-tab-diff-1.txt");
    window.exit_diff();
    assert!(!window.diff_active());
    assert_eq!(tab1.page().title(), "per-tab-diff-1.txt");
    for name in ["save-as", "rename", "reload"] {
        assert!(window.window.lookup_action(name).unwrap().is_enabled());
    }

    tab1.editor_buffer.set_text("unsaved change\n");
    window.settle_dirty();
    assert_eq!(tab1.page().title(), "●  per-tab-diff-1.txt");
    window.enter_diff();
    window.focus_relative(1);
    window.accept_focused();
    assert_eq!(tab1.page().title(), "▲ ●  per-tab-diff-1.txt");
    window.persist(None).unwrap();
    assert_eq!(tab1.page().title(), "▲  per-tab-diff-1.txt");
    window.undo_accept();
    window.exit_diff();

    // Closing the last tab (even when file-backed with a baseline) resets it
    // in place to a clean untitled tab without recreating it, clearing its undo
    // stack and updating the header action button from Review Changes back to
    // Save As.
    let tab2 = window.tabs.borrow()[1].clone();
    window.tab_view.close_page(tab2.page());
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.diff_button.label().as_deref(), Some(REVIEW_LABEL));
    window.tab_view.close_page(tab1.page());
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.active_tab().id, tab1.id);
    assert_eq!(window.current_text(), "");
    assert!(window.active_tab().canonical_path().is_none());
    assert!(!window.active_tab().editor_history_availability().0);
    assert_eq!(window.diff_button.label().as_deref(), Some(SAVE_AS_LABEL));

    // Closing the sole untitled tab keeps the same tab in place: a no-op when
    // already empty, and clears content in place when confirmed after edits.
    let sole_id = window.active_tab().id;
    window.tab_view.close_page(window.active_tab().page());
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.active_tab().id, sole_id);

    window
        .active_tab()
        .editor_buffer
        .insert_at_cursor("scratch");
    assert!(window.active_tab().flags.dirty.get());
    window.tab_view.close_page(window.active_tab().page());
    window.finish_close_tab(sole_id, true);
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.active_tab().id, sole_id);
    assert_eq!(window.current_text(), "");
    assert!(!window.active_tab().flags.dirty.get());
    assert!(!window.active_tab().editor_history_availability().0);
    window.window.destroy();
}

fn explorer_keyboard_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let parent = dir.join("explorer-keyboard");
    let root = parent.join("explorer-root");
    let sub = root.join("alpha");
    std::fs::create_dir_all(&sub).unwrap();
    let f_top = root.join("top.md");
    let f_sub = sub.join("nested.md");
    let f_hidden = root.join(".secret");
    std::fs::write(&f_top, "top file\n").unwrap();
    std::fs::write(&f_sub, "nested file\n").unwrap();
    std::fs::write(&f_hidden, "hidden\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);
    let canonical_root = root.canonicalize().unwrap();
    window.set_explorer_folder(&root);

    // The Up button and window-wide Ctrl+Alt+Up move to the parent folder,
    // leaving keyboard focus in the editor.
    let dir_canon = parent.canonicalize().unwrap();
    window.explorer.up_button.emit_clicked();
    assert_eq!(window.explorer.root_folder(), Some(dir_canon.clone()));
    window.set_explorer_folder(&root);
    let editor = window.active_tab().editor_view.clone();
    editor.grab_focus();
    wait_for(|| editor.is_focus());
    window.set_explorer_folder(&sub);
    window
        .window
        .lookup_action("parent-folder")
        .unwrap()
        .activate(None);
    assert_eq!(window.explorer.root_folder(), Some(canonical_root.clone()));
    assert_eq!(window.explorer.folder_button_text(), "explorer-root/");
    assert!(editor.is_focus());
    assert!(window.explorer.selected_paths_for_test().is_empty());

    let model = window.explorer.tree_model().unwrap();
    // Directory `alpha` first, then `top.md` (`.secret` hidden).
    assert_eq!(model.n_items(), 2);

    // Activating a directory row makes it the sidebar root instead of
    // expanding it, selects its first child so keyboard focus has a visible
    // selection shading, and keeps focus in the tree.
    window.explorer.activate_for_test(0);
    assert_eq!(window.explorer.folder_button_text(), "alpha/");
    assert_eq!(window.explorer.tree_model().unwrap().n_items(), 1);
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        [f_sub.canonicalize().unwrap()]
    );
    assert!(
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| window.explorer.is_tree_widget(&focus))
    );

    // Moving up while a row has focus returns focus to the folder just left,
    // selecting it in the parent listing. This applies to both Ctrl+Alt+Up and
    // a pointer click on the Up button, which does not take focus on click.
    let tree_focused = || {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| window.explorer.is_tree_widget(&focus))
    };
    let alpha_selected =
        || window.explorer.selected_paths_for_test() == [sub.canonicalize().unwrap()];
    window
        .window
        .lookup_action("parent-folder")
        .unwrap()
        .activate(None);
    assert_eq!(window.explorer.root_folder(), Some(canonical_root.clone()));
    assert!(tree_focused());
    assert!(alpha_selected());

    window.explorer.activate_for_test(0);
    window.explorer.up_button.emit_clicked();
    assert_eq!(window.explorer.root_folder(), Some(canonical_root.clone()));
    assert!(tree_focused());
    assert!(alpha_selected());

    // If the Up button itself has keyboard focus, it keeps it and no row is
    // selected in the newly loaded parent listing.
    window.explorer.activate_for_test(0);
    window.explorer.up_button.grab_focus();
    wait_for(|| window.explorer.up_button.is_focus());
    window.explorer.up_button.emit_clicked();
    assert_eq!(window.explorer.root_folder(), Some(canonical_root.clone()));
    assert!(window.explorer.up_button.is_focus());
    assert!(window.explorer.selected_paths_for_test().is_empty());

    window.set_explorer_folder(&root);
    assert_eq!(window.explorer.folder_button_text(), "explorer-root/");

    // Left collapses an expanded folder, then selects its parent row within
    // the listing, and finally moves the root up while selecting the folder
    // just left. Backspace is an alias at every stage.
    let tree_keys = named_key_controller(
        window.explorer.list_view_for_test().upcast_ref(),
        "based-explorer-tree-keys",
    );
    let press_tree_key = |key: gdk::Key| {
        tree_keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()])
    };
    window.explorer.select_path_for_test(&sub);
    window.explorer.focus_tree();
    assert!(press_tree_key(gdk::Key::Right));
    assert_eq!(window.explorer.tree_model().unwrap().n_items(), 3);
    assert!(alpha_selected());
    assert!(press_tree_key(gdk::Key::Right));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        [f_sub.canonicalize().unwrap()]
    );
    assert!(press_tree_key(gdk::Key::Left));
    assert_eq!(window.explorer.tree_model().unwrap().n_items(), 3);
    assert!(alpha_selected());
    assert!(press_tree_key(gdk::Key::Left));
    assert_eq!(window.explorer.tree_model().unwrap().n_items(), 2);
    assert_eq!(window.explorer.root_folder(), Some(canonical_root.clone()));
    assert!(alpha_selected());

    window.explorer.select_path_for_test(&sub);
    assert!(press_tree_key(gdk::Key::Right));
    window.explorer.select_path_for_test(&f_sub);
    assert!(press_tree_key(gdk::Key::Left));
    assert_eq!(window.explorer.root_folder(), Some(canonical_root.clone()));
    assert_eq!(window.explorer.tree_model().unwrap().n_items(), 3);
    assert!(alpha_selected());

    assert!(press_tree_key(gdk::Key::BackSpace));
    assert_eq!(window.explorer.tree_model().unwrap().n_items(), 2);
    assert_eq!(window.explorer.root_folder(), Some(canonical_root.clone()));
    assert!(alpha_selected());

    assert!(press_tree_key(gdk::Key::Left));
    assert_eq!(window.explorer.root_folder(), Some(dir_canon.clone()));
    assert!(tree_focused());
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![canonical_root.clone()]
    );

    window.set_explorer_folder(&root);
    window.explorer.select_path_for_test(&f_top);
    window.explorer.focus_tree();
    assert!(press_tree_key(gdk::Key::BackSpace));
    assert_eq!(window.explorer.root_folder(), Some(dir_canon.clone()));
    assert!(tree_focused());
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![canonical_root.clone()]
    );

    // At the filesystem root there is no parent to move to, and a
    // multi-selection does not trigger the single-row fallback.
    window.set_explorer_folder(Path::new("/"));
    window.explorer.select_path_for_test(Path::new("/etc"));
    window.explorer.focus_tree();
    assert!(!press_tree_key(gdk::Key::Left));
    assert_eq!(window.explorer.root_folder(), Some(PathBuf::from("/")));

    window.set_explorer_folder(&root);
    window.explorer.select_path_for_test(&sub);
    window.explorer.add_path_to_selection_for_test(&f_top);
    window.explorer.focus_tree();
    assert!(!press_tree_key(gdk::Key::Left));
    assert_eq!(window.explorer.root_folder(), Some(canonical_root.clone()));
    assert_eq!(window.explorer.selected_positions_for_test().len(), 2);
    window.set_explorer_folder(&root);

    // The tree is one tab stop: Tab leaves for the next status-bar button and
    // Shift+Tab returns through the list to the preceding top-bar button
    // without changing selection.
    window.explorer.select_path_for_test(&sub);
    window.explorer.list_view_for_test().grab_focus();
    wait_for(|| window.explorer.list_view_for_test().is_focus());
    assert!(press_tree_key(gdk::Key::Tab));
    let tab_focus = gtk::prelude::GtkWindowExt::focus(&window.window)
        .map(|focus| focus.type_().name().to_string());
    assert!(
        window.explorer.diffs_button.is_focus(),
        "Tab focused {tab_focus:?}"
    );
    assert!(alpha_selected());
    let panel_keys = named_key_controller(
        window.explorer.root.upcast_ref(),
        "based-explorer-panel-keys",
    );
    assert!(panel_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gdk::Key::ISO_Left_Tab,
            &0u32,
            &gdk::ModifierType::SHIFT_MASK,
        ],
    ));
    wait_for(|| window.explorer.list_view_for_test().is_focus());
    assert!(tree_keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gdk::Key::ISO_Left_Tab,
            &0u32,
            &gdk::ModifierType::SHIFT_MASK,
        ],
    ));
    assert!(window.explorer.up_button.is_focus());
    window.explorer.list_view_for_test().grab_focus();

    // Right descends into an expanded folder and walks across siblings within
    // the same parent folder, stopping at that folder's boundary.
    let right_dir = dir.join("explorer-right-nav");
    let right_folder = right_dir.join("folder");
    let right_empty = right_dir.join("empty");
    std::fs::create_dir_all(&right_folder).unwrap();
    std::fs::create_dir_all(&right_empty).unwrap();
    let right_a = right_folder.join("a.md");
    let right_b = right_folder.join("b.md");
    let right_top = right_dir.join("top.md");
    let right_z = right_dir.join("z.md");
    for path in [&right_a, &right_b, &right_top, &right_z] {
        std::fs::write(path, "text\n").unwrap();
    }
    let right_dir = right_dir.canonicalize().unwrap();
    let right_folder = right_folder.canonicalize().unwrap();
    let right_empty = right_empty.canonicalize().unwrap();
    let right_a = right_a.canonicalize().unwrap();
    let right_b = right_b.canonicalize().unwrap();
    let right_top = right_top.canonicalize().unwrap();
    let right_z = right_z.canonicalize().unwrap();
    window.set_explorer_folder(&right_dir);
    window.explorer.select_path_for_test(&right_folder);
    window.explorer.focus_tree();
    assert!(press_tree_key(gdk::Key::Right));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![right_folder.clone()]
    );
    assert!(press_tree_key(gdk::Key::Right));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![right_a.clone()]
    );
    assert!(press_tree_key(gdk::Key::Right));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![right_b.clone()]
    );
    assert!(press_tree_key(gdk::Key::Right));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![right_b.clone()]
    );
    window.explorer.select_path_for_test(&right_top);
    window.explorer.focus_tree();
    assert!(press_tree_key(gdk::Key::Right));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![right_z.clone()]
    );
    assert!(press_tree_key(gdk::Key::Right));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![right_z.clone()]
    );

    // Leaving an empty folder with Left or Backspace returns to its parent
    // and selects the folder just left.
    window.explorer.select_path_for_test(&right_empty);
    window.explorer.focus_tree();
    assert!(press_tree_key(gdk::Key::Return));
    assert_eq!(window.explorer.root_folder(), Some(right_empty.clone()));
    assert!(window.explorer.selected_paths_for_test().is_empty());
    assert!(tree_focused());
    assert!(press_tree_key(gdk::Key::Left));
    assert_eq!(window.explorer.root_folder(), Some(right_dir.clone()));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![right_empty.clone()]
    );
    assert!(tree_focused());
    assert!(press_tree_key(gdk::Key::Return));
    assert_eq!(window.explorer.root_folder(), Some(right_empty.clone()));
    assert!(window.explorer.selected_paths_for_test().is_empty());
    assert!(press_tree_key(gdk::Key::BackSpace));
    assert_eq!(window.explorer.root_folder(), Some(right_dir.clone()));
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        vec![right_empty.clone()]
    );
    assert!(tree_focused());

    window.set_explorer_folder(&root);
    gtk::test_widget_wait_for_draw(&window.window);

    window.window.destroy();
}

fn explorer_panel_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let root = dir.join("explorer-root");
    let sub = root.join("alpha");
    std::fs::create_dir_all(&sub).unwrap();
    let f_top = root.join("top.md");
    let f_sub = sub.join("nested.md");
    let f_hidden = root.join(".secret");
    std::fs::write(&f_top, "top file\n").unwrap();
    std::fs::write(&f_sub, "nested file\n").unwrap();
    std::fs::write(&f_hidden, "hidden\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();

    // Explorer starts collapsed and never expands without a folder.
    assert!(!window.explorer.root.is_visible());
    window.set_explorer_visible(true);
    assert!(!window.explorer.root.is_visible());
    assert!(
        !window
            .window
            .lookup_action("parent-folder")
            .unwrap()
            .is_enabled()
    );

    // Opening a folder expands the panel, shows the folder name button and
    // status bar eye toggle, and loads direct children lazily.
    window.set_explorer_folder(&root);
    let canonical_root = root.canonicalize().unwrap();
    assert!(window.explorer.root.is_visible());
    assert_eq!(
        window.explorer.up_button.action_name().as_deref(),
        Some("win.parent-folder")
    );
    assert!(
        window
            .window
            .lookup_action("parent-folder")
            .unwrap()
            .is_enabled()
    );

    // The editor status bar (with Run script hidden, idle, or spinning) and
    // Diff Mode pane bars must stay the same height as the sidebar status bar.
    let sidebar_bar = window.explorer.diffs_button.parent().unwrap();
    let tab = window.active_tab();
    let bar_h = |w: &gtk::Widget| w.measure(gtk::Orientation::Vertical, -1).1;
    let expected_h = bar_h(&sidebar_bar);
    for (visible, running) in [(false, false), (true, false), (true, true)] {
        tab.status.set_pinned_scripts_visible(visible);
        tab.status.set_pinned_scripts_running(running);
        assert_eq!(bar_h(tab.status.root.upcast_ref()), expected_h);
    }
    tab.status.set_pinned_scripts_running(false);
    tab.status.set_pinned_scripts_visible(false);
    assert_eq!(
        bar_h(crate::ui::status_bar::StatusBar::pane().root.upcast_ref()),
        expected_h
    );
    assert_eq!(window.default_folder(), canonical_root);
    assert_eq!(window.explorer.folder_button_text(), "explorer-root/");
    assert_eq!(window.explorer.diffs_text(), "△");
    assert!(!window.explorer.diffs_is_dirty());
    assert_eq!(
        window.explorer.diffs_button.tooltip_text().as_deref(),
        Some("No baselines")
    );
    let search_button = window.explorer.search_popover.parent().unwrap();
    assert_eq!(search_button.tooltip_text().as_deref(), Some("Search"));
    assert_eq!(
        window.explorer.trash_button.tooltip_text().as_deref(),
        Some("Trash")
    );
    for (button, popover) in [
        (
            window.explorer.diffs_button.clone().upcast::<gtk::Widget>(),
            &window.explorer.diffs_popover,
        ),
        (search_button, &window.explorer.search_popover),
        (
            window.explorer.trash_button.clone().upcast::<gtk::Widget>(),
            &window.explorer.trash_popover,
        ),
    ] {
        assert!(button.has_tooltip());
        assert!(popover.has_css_class("based-trim-popover"));
        popover.popup();
        assert!(popover.is_visible());
        assert!(!button.has_tooltip());
        popover.popdown();
        assert!(!popover.is_visible());
        assert!(button.has_tooltip());
    }

    // F2 (win.rename) with keyboard focus in the sidebar tree renames the
    // selected sidebar item, not the active tab (here untitled, so the tab
    // path would open Save As instead), and closing the dialog returns
    // focus to the tree.
    window.explorer.select_path_for_test(&f_top);
    window.explorer.focus_tree();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| window.explorer.is_tree_widget(&focus))
    });
    window
        .window
        .lookup_action("rename")
        .unwrap()
        .activate(None);
    wait_for(|| window.window.visible_dialog().is_some());
    let rename_dialog = window.window.visible_dialog().unwrap();
    let rename_entry = widgets(rename_dialog.upcast_ref())
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Entry>().ok())
        .expect("rename dialog entry");
    assert_eq!(rename_entry.text().as_str(), "top.md");
    rename_dialog.close();
    wait_for(|| {
        window.window.visible_dialog().is_none()
            && gtk::prelude::GtkWindowExt::focus(&window.window)
                .is_some_and(|focus| window.explorer.is_tree_widget(&focus))
    });
    assert_eq!(
        window.explorer.hidden_toggle_button.icon_name().as_deref(),
        Some("view-conceal-symbolic")
    );

    // Clicking the folder name button opens the breadcrumb + footer popover
    // with no child-subdirectory row; clicking the parent breadcrumb
    // navigates back up.
    assert!(
        window
            .explorer
            .folder_popover
            .has_css_class("based-trim-popover")
    );
    window.explorer.folder_popover.set_autohide(false);
    window.explorer.folder_button.emit_clicked();
    assert!(window.explorer.folder_popover.is_visible());
    let popover_child = window.explorer.folder_popover.child().unwrap();
    assert!(find_widget_with_class(&popover_child, "explorer-other-folder-button").is_some());
    assert!(find_widget_with_class(&popover_child, "explorer-subdir-button").is_none());
    assert!(find_widget_with_class(&popover_child, "folder-subdirs-fade-left").is_none());
    assert!(find_widget_with_class(&popover_child, "folder-subdirs-fade-right").is_none());
    window.explorer.folder_popover.popdown();

    window.set_explorer_folder(&sub);
    assert_eq!(window.explorer.folder_button_text(), "alpha/");
    assert_eq!(window.explorer.tree_model().unwrap().n_items(), 1);
    window.explorer.select_path_for_test(&f_sub);
    window.explorer.focus_tree();

    window.explorer.folder_button.emit_clicked();
    assert!(window.explorer.folder_popover.is_visible());
    let popover_child = window.explorer.folder_popover.child().unwrap();
    let parent_btn = find_response_button(&popover_child, "explorer-root").unwrap();
    parent_btn.emit_clicked();
    assert!(!window.explorer.folder_popover.is_visible());
    assert_eq!(window.explorer.folder_button_text(), "explorer-root/");
    assert_eq!(
        window.explorer.selected_paths_for_test(),
        [sub.canonicalize().unwrap()]
    );
    assert!(
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| window.explorer.is_tree_widget(&focus))
    );

    // When focus was outside the tree before the popover opened, choosing a
    // breadcrumb does not select a row in the target folder.
    window.set_explorer_folder(&sub);
    let crumb_editor = window.active_tab().editor_view.clone();
    crumb_editor.grab_focus();
    wait_for(|| crumb_editor.is_focus());
    window.explorer.folder_button.emit_clicked();
    assert!(window.explorer.folder_popover.is_visible());
    let popover_child = window.explorer.folder_popover.child().unwrap();
    let parent_btn = find_response_button(&popover_child, "explorer-root").unwrap();
    parent_btn.emit_clicked();
    assert_eq!(window.explorer.folder_button_text(), "explorer-root/");
    assert!(window.explorer.selected_paths_for_test().is_empty());
    wait_for(|| crumb_editor.is_focus());

    // Space expands/collapses the selected directory without changing the
    // sidebar root.
    window.explorer.select_path_for_test(&sub);
    assert!(window.explorer.activate_selected_with_space());
    assert_eq!(window.explorer.folder_button_text(), "explorer-root/");
    let model = window.explorer.tree_model().unwrap();
    assert_eq!(model.n_items(), 3);
    assert!(window.explorer.activate_selected_with_space());
    assert_eq!(model.n_items(), 2);
    assert!(window.explorer.activate_selected_with_space());
    assert_eq!(model.n_items(), 3);

    // Activating `nested.md` (pos 1) opens it in a tab (reusing empty untitled tab).
    window.explorer.activate_for_test(1);
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.current_text(), "nested file\n");

    // Activating `top.md` (pos 2) opens a second tab.
    window.explorer.activate_for_test(2);
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_eq!(window.current_text(), "top file\n");

    // Activating `nested.md` again focuses its existing tab without opening a 3rd tab.
    window.explorer.activate_for_test(1);
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_eq!(window.current_text(), "nested file\n");

    // Toggling Hidden Files via the status bar eye button updates the eye icon
    // and reveals `.secret` while keeping `alpha` expanded
    // (`alpha`, `nested.md`, `.secret`, `top.md`).
    window.explorer.hidden_toggle_button.emit_clicked();
    assert_eq!(
        window.explorer.hidden_toggle_button.icon_name().as_deref(),
        Some("view-reveal-symbolic")
    );
    let model = window.explorer.tree_model().unwrap();
    assert_eq!(model.n_items(), 4);

    // Auto-refresh picks up newly added files while preserving expanded folders.
    std::fs::write(root.join("added.md"), "added\n").unwrap();
    window.explorer.poll_changes_for_test();
    let model = window.explorer.tree_model().unwrap();
    assert_eq!(model.n_items(), 5);

    // Status bar diffs counter recursively counts all baselined files under the
    // Explorer folder (including hidden files even when hidden files are concealed),
    // and clicking it opens a popover to jump directly to any diffed file.
    window.explorer.hidden_toggle_button.emit_clicked();
    wait_for(|| !window.explorer.diff_refresh_pending());
    let canon_sub = f_sub.canonicalize().unwrap();
    let canon_hidden = f_hidden.canonicalize().unwrap();
    store
        .write_for_canonical(&canon_sub, "nested file\n")
        .unwrap();
    window.explorer.poll_changes_for_test();
    wait_for(|| window.explorer.diffs_text() == "▲");
    assert!(!window.explorer.diffs_is_dirty());
    assert_eq!(
        window.explorer.diffs_button.tooltip_text().as_deref(),
        Some("Baselines synced")
    );

    store
        .write_for_canonical(&canon_sub, "nested original\n")
        .unwrap();
    store
        .write_for_canonical(&canon_hidden, "hidden original\n")
        .unwrap();
    window.explorer.poll_changes_for_test();
    wait_for(|| window.explorer.diffs_text() == "▲ × 2");
    assert!(window.explorer.diffs_is_dirty());

    window.explorer.diffs_popover.set_autohide(false);
    window.window.set_focus_visible(false);
    window.explorer.diffs_button.emit_clicked();
    wait_for(|| window.explorer.diffs_popover.is_visible());
    assert!(
        window
            .explorer
            .diffs_popover
            .has_css_class("based-menu-popover")
    );
    let diffs_items = crate::ui::enabled_popover_menu_items(&window.explorer.diffs_popover);
    assert_eq!(diffs_items.len(), 2);
    assert!(window.explorer.diffs_popover.has_arrow());
    wait_for(|| diffs_items[0].height() > 0);
    assert_eq!(diffs_items[0].height(), 32);
    let diffs_header = find_widget_with_class(
        &window.explorer.diffs_popover.child().unwrap(),
        "based-popover-header",
    )
    .expect("diffs popover header")
    .downcast::<gtk::Label>()
    .unwrap();
    assert_eq!(diffs_header.text(), "UNSYNCED BASELINES");
    assert_eq!(diffs_header.margin_bottom(), 4);
    assert_header_separator_gaps(
        diffs_header.upcast_ref(),
        &diffs_header.next_sibling().expect("diffs separator"),
        &diffs_items[0],
        window.explorer.diffs_popover.upcast_ref(),
    );
    assert!(!diffs_header.is_focusable());
    assert_eq!(diffs_header.halign(), gtk::Align::Start);
    assert_eq!(diffs_header.ellipsize(), gtk::pango::EllipsizeMode::None);
    assert!(
        window
            .explorer
            .diffs_popover
            .has_css_class("based-trim-popover")
    );
    assert!(diffs_items[0].is_focus());
    assert!(window.window.gets_focus_visible());
    let diffs_keys = named_key_controller(
        window.explorer.diffs_popover.upcast_ref(),
        "based-diffs-menu-keys",
    );
    assert!(diffs_keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Down, &0u32, &gdk::ModifierType::empty()],
    ));
    assert!(diffs_items[1].is_focus());
    assert!(diffs_keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Home, &0u32, &gdk::ModifierType::empty()],
    ));
    assert!(diffs_items[0].is_focus());
    let diffs_child = window.explorer.diffs_popover.child().unwrap();
    let diff_btn = find_widget_with_class(&diffs_child, "explorer-diff-item")
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    diff_btn.emit_clicked();
    assert!(!window.explorer.diffs_popover.is_visible());
    assert_eq!(window.current_text(), "hidden\n");

    // A pending scan for the parent must not repopulate the indicator after
    // switching to the child. The child scan uses unsaved open-tab text.
    let nested = window.tab_for_canonical_path(&canon_sub).unwrap();
    nested.editor_buffer.set_text("nested original\n");
    window.explorer.refresh_diffs();
    window.set_explorer_folder(&sub);
    wait_for(|| !window.explorer.diff_refresh_pending() && window.explorer.diffs_text() == "▲");
    window.set_explorer_folder(&root);

    // Progressive Escape cascade in the Folder Sidebar:
    // 1) cancel pending Cut, 2) exit checkmark / multi-selection mode,
    // 3) return focus to the active editor (keeping the sidebar open).
    let find_key_controller = |widget: &gtk::Widget, name: &str| {
        let controllers = widget.observe_controllers();
        (0..controllers.n_items())
            .filter_map(|index| controllers.item(index))
            .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
            .find(|controller| controller.name().as_deref() == Some(name))
            .expect("expected key controller")
    };
    let tree_keys = find_key_controller(
        window.explorer.list_view_for_test().upcast_ref(),
        "based-explorer-tree-keys",
    );
    let panel_keys = find_key_controller(
        window.explorer.root.upcast_ref(),
        "based-explorer-panel-keys",
    );
    let press_escape = |controller: &gtk::EventControllerKey| {
        controller.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::Escape,
                &0u32,
                &gtk::gdk::ModifierType::empty(),
            ],
        )
    };

    let editor_is_focused = || {
        gtk::prelude::GtkWindowExt::focus(&window.window).as_ref()
            == Some(window.active_tab().editor_view.upcast_ref::<gtk::Widget>())
    };

    window.explorer.focus_tree();
    window.explorer.select_path_for_test(&sub);
    window.explorer.add_path_to_selection_for_test(&f_top);
    assert!(window.explorer.is_check_mode_for_test());
    assert_eq!(window.explorer.selected_positions_for_test().len(), 2);
    assert!(window.explorer.cut_selected());
    assert!(window.explorer.has_cut_clipboard_for_test());

    // 1st Esc: cancels pending Cut only.
    assert!(press_escape(&tree_keys));
    assert!(!window.explorer.has_cut_clipboard_for_test());
    assert!(window.explorer.is_check_mode_for_test());
    assert_eq!(window.explorer.selected_positions_for_test().len(), 2);
    assert!(!editor_is_focused());

    // 2nd Esc: exits checkmark mode and collapses multi-selection to one row.
    assert!(press_escape(&tree_keys));
    assert!(!window.explorer.is_check_mode_for_test());
    assert_eq!(window.explorer.selected_positions_for_test().len(), 1);
    assert!(!editor_is_focused());

    // 3rd Esc: clears the remaining selection and returns keyboard focus to
    // the active editor without hiding the sidebar.
    assert!(press_escape(&tree_keys));
    wait_for(editor_is_focused);
    assert!(window.explorer.root.is_visible());
    assert!(window.explorer.selected_positions_for_test().is_empty());

    // Single-item checkmark mode: 1st Esc exits checkmark mode, 2nd Esc clears
    // selection and focuses the editor.
    window.explorer.focus_tree();
    window.explorer.click_row_icon_for_test(&f_top, false);
    assert!(window.explorer.is_check_mode_for_test());
    assert_eq!(window.explorer.selected_positions_for_test().len(), 1);
    assert!(press_escape(&tree_keys));
    assert!(!window.explorer.is_check_mode_for_test());
    assert_eq!(window.explorer.selected_positions_for_test().len(), 1);
    assert!(!editor_is_focused());
    assert!(press_escape(&tree_keys));
    wait_for(editor_is_focused);
    assert!(window.explorer.selected_positions_for_test().is_empty());

    // Moving focus away to the editor (e.g. clicking into the document) clears
    // the sidebar selection and checkmark mode once focus settles.
    window.explorer.focus_tree();
    window.explorer.select_path_for_test(&sub);
    window.explorer.add_path_to_selection_for_test(&f_top);
    assert!(window.explorer.is_check_mode_for_test());
    assert_eq!(window.explorer.selected_positions_for_test().len(), 2);
    window.active_tab().editor_view.grab_focus();
    wait_for(|| {
        editor_is_focused()
            && window.explorer.selected_positions_for_test().is_empty()
            && !window.explorer.is_check_mode_for_test()
    });

    // Panel-level Esc from a sidebar chrome button returns focus to the editor.
    window.explorer.folder_button.grab_focus();
    assert!(!editor_is_focused());
    assert!(press_escape(&panel_keys));
    wait_for(editor_is_focused);

    // `win.close-explorer` hides the panel; toggling `win.toggle-explorer`
    // (Ctrl+B) re-opens and hides it directly.
    window
        .window
        .lookup_action("close-explorer")
        .unwrap()
        .activate(None);
    assert!(!window.explorer.root.is_visible());
    window
        .window
        .lookup_action("toggle-explorer")
        .unwrap()
        .activate(None);
    assert!(window.explorer.root.is_visible());
    window
        .window
        .lookup_action("toggle-explorer")
        .unwrap()
        .activate(None);
    assert!(!window.explorer.root.is_visible());

    window.window.destroy();

    // When no folder is open yet and remembered recent folders still exist on
    // disk, the Open Folder dialog presents the path entry, Browse… button,
    // and recent folders; clicking a recent folder opens it in the sidebar.
    let recent_window = AppWindow::with_store(app, store.clone());
    recent_window.window.present();
    let recent_state = dir.join("explorer-recent-folders-dialog");
    let recent_store = crate::core::recent::RecentDocuments::at(recent_state);
    let gone = dir.join("deleted-recent-folder");
    std::fs::create_dir(&gone).unwrap();
    recent_store.record(&gone);
    recent_store.record(&canonical_root);
    std::fs::remove_dir(&gone).unwrap();
    recent_window
        .explorer
        .set_recent_folders_for_test(recent_store);
    assert_eq!(
        recent_window.explorer.existing_recent_folders(),
        vec![canonical_root.clone()]
    );
    assert!(recent_window.explorer.folder_button.has_tooltip());

    let dialog = recent_window.open_recent_folders_dialog();
    let dialog_root = dialog.child().unwrap();
    let browse_btn = find_widget_with_class(&dialog_root, "explorer-other-folder-button").unwrap();
    assert!(browse_btn.tooltip_text().is_none());
    assert!(browse_btn.has_css_class("based-browse-button"));
    let recent_btn = find_widget_with_class(&dialog_root, "explorer-recent-folder-button")
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    let recent_overlay = recent_btn
        .parent()
        .and_downcast::<gtk::Overlay>()
        .expect("recent folder row is an overlay");
    let recent_hide = recent_overlay
        .last_child()
        .and_downcast::<gtk::Button>()
        .expect("recent folder hide button");
    assert_eq!(
        recent_hide.icon_name().as_deref(),
        Some("window-close-symbolic")
    );
    assert!(recent_hide.has_css_class("circular"));

    // Keyboard navigation works in the Ctrl+B recent-folders dialog: Down moves
    // from the path entry to the first recent folder, Right to its hide button,
    // and Up wraps back to the path entry.
    let dialog_nav = widgets(&dialog_root)
        .into_iter()
        .find_map(|w| {
            let ctrls = w.observe_controllers();
            (0..ctrls.n_items())
                .filter_map(|i| ctrls.item(i))
                .filter_map(|o| o.downcast::<gtk::EventControllerKey>().ok())
                .find(|c| c.name().as_deref() == Some("based-recent-folders-dialog-nav"))
        })
        .expect("recent-folders dialog nav controller");
    let press_dialog_nav = |key: gtk::gdk::Key| {
        dialog_nav.emit_by_name::<bool>(
            "key-pressed",
            &[&key, &0u32, &gtk::gdk::ModifierType::empty()],
        )
    };
    let dialog_entry = widgets(&dialog_root)
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Entry>().ok())
        .expect("recent-folders dialog path entry");
    wait_for(|| crate::ui::widget_is_focused(dialog_entry.upcast_ref()));
    assert!(press_dialog_nav(gtk::gdk::Key::Down));
    assert!(recent_btn.is_focus());
    assert!(press_dialog_nav(gtk::gdk::Key::Right));
    assert!(recent_hide.is_focus());
    assert!(press_dialog_nav(gtk::gdk::Key::Left));
    assert!(recent_btn.is_focus());

    recent_btn.emit_clicked();
    assert!(recent_window.explorer.root.is_visible());
    assert_eq!(
        recent_window.explorer.folder_button_text(),
        "explorer-root/"
    );

    // Alt+B (`win.folder-menu`) reveals the hidden sidebar and toggles the
    // Folder popover when a folder is already set.
    recent_window.set_explorer_visible(false);
    assert!(!recent_window.explorer.root.is_visible());
    let folder_menu_action = recent_window.window.lookup_action("folder-menu").unwrap();
    folder_menu_action.activate(None);
    assert!(recent_window.explorer.root.is_visible());
    wait_for(|| recent_window.explorer.folder_popover.is_visible());
    folder_menu_action.activate(None);
    assert!(!recent_window.explorer.folder_popover.is_visible());

    // Ctrl+Alt+B (`win.recent-folders-dialog`) force-opens the Open Folder
    // dialog even when a folder is already set, filtering out the current root.
    let recent_dialog_action = recent_window
        .window
        .lookup_action("recent-folders-dialog")
        .unwrap();
    recent_dialog_action.activate(None);
    let forced_dialog = recent_window
        .window
        .visible_dialog()
        .expect("Ctrl+Alt+B opens recent folders dialog");
    let forced_root = forced_dialog.child().unwrap();
    assert!(find_widget_with_class(&forced_root, "explorer-recent-folder-button").is_none());
    forced_dialog.close();
    wait_for(|| recent_window.window.visible_dialog().is_none());

    recent_window.window.destroy();

    // Opening a folder before the window is presented still leaves the Up
    // button active once the sidebar appears.
    let startup_window = AppWindow::with_store(app, store.clone());
    startup_window.set_explorer_folder(&root);
    assert!(
        startup_window
            .window
            .lookup_action("parent-folder")
            .unwrap()
            .is_enabled()
    );
    startup_window.window.present();
    wait_for(|| startup_window.explorer.up_button.is_mapped());
    assert!(startup_window.explorer.up_button.is_sensitive());
    startup_window.window.destroy();
}

fn external_change_in_diff_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use crate::core::pending::ExternalCheck;
    use std::time::SystemTime;

    fn response_button(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
        if let Some(button) = widget.downcast_ref::<gtk::Button>()
            && button.label().as_deref() == Some(label)
        {
            return Some(button.clone());
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            if let Some(button) = response_button(&widget, label) {
                return Some(button);
            }
            child = widget.next_sibling();
        }
        None
    }

    let path = dir.join("external-change-in-diff.txt");
    let baseline = "original\n";
    let live = "reviewed text\n";
    let disk = "external replacement\n";
    std::fs::write(&path, baseline).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text(live);
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    window.accept_focused();
    assert!(window.has_accepted_diff());
    window.window.present();

    std::fs::write(&path, disk).unwrap();
    // Force a distinct remembered time, independent of filesystem resolution.
    window
        .active_tab()
        .doc
        .borrow_mut()
        .set_last_mtime(Some(SystemTime::UNIX_EPOCH));
    // Use the focus check without depending on the compositor activating a
    // test window (which is not guaranteed under ChromeOS).
    window.check_external(ExternalCheck::Focus);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert!(dialog.body().contains("unconfirmed review changes"));
    assert!(!dialog.can_close());
    assert!(!dialog.has_response("cancel"));
    assert!(dialog.has_response("keep"));
    assert!(dialog.has_response("reload"));
    assert!(!dialog.close());
    assert!(window.active_tab().flags.external_dialog_open.get());
    assert!(window.diff_active());
    assert!(window.has_accepted_diff());
    assert_eq!(window.current_text(), live);
    response_button(dialog.upcast_ref(), "Keep Current Text")
        .unwrap()
        .emit_clicked();
    wait_for(|| !window.active_tab().flags.external_dialog_open.get());
    assert!(window.diff_active());
    assert!(window.has_accepted_diff());
    assert_eq!(window.current_text(), live);
    assert!(window.active_tab().doc.borrow().disk_timestamp_changed());

    // The same disk change must prompt again after Keep, without a new write.
    window.check_external(ExternalCheck::Focus);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    response_button(dialog.upcast_ref(), "Reload from Disk")
        .unwrap()
        .emit_clicked();
    wait_for(|| !window.active_tab().flags.external_dialog_open.get());
    assert!(!window.diff_active());
    assert!(window.active_tab().diff_state.borrow().is_none());
    assert_eq!(window.current_text(), disk);
    assert!(!window.active_tab().flags.dirty.get());
    let canonical = window
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    assert_eq!(
        store.read_for_canonical(&canonical).unwrap().as_deref(),
        Some(baseline)
    );
    // Keep also continues a pending request to enter Diff Mode.
    std::fs::write(&path, "another external change\n").unwrap();
    window
        .active_tab()
        .doc
        .borrow_mut()
        .set_last_mtime(Some(SystemTime::UNIX_EPOCH));
    window.enter_diff();
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    response_button(dialog.upcast_ref(), "Keep Current Text")
        .unwrap()
        .emit_clicked();
    wait_for(|| !window.active_tab().flags.external_dialog_open.get());
    assert!(window.diff_active());
    assert_eq!(window.current_text(), disk);
    assert!(window.active_tab().doc.borrow().disk_timestamp_changed());
    window.window.destroy();
}

fn theme_scenario(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    let hunk_red = |window: &AppWindow| {
        window
            .diff()
            .left_view
            .buffer()
            .tag_table()
            .lookup("based-hunk")
            .unwrap()
            .property::<Option<gtk::gdk::RGBA>>("background-rgba")
            .unwrap()
            .red()
    };
    let _ = window.ensure_diff_for_test();
    for selected in theme::catalog() {
        theme::apply(selected.clone());
        assert_eq!(
            window.active_tab().editor_buffer.style_scheme(),
            selected.scheme
        );
        window.diff().assert_theme_smoke(&selected);
        let future = AppWindow::with_store(app, store.clone());
        assert_eq!(
            future.active_tab().editor_buffer.style_scheme(),
            selected.scheme
        );
        future.ensure_diff_for_test().assert_theme_smoke(&selected);
        future.window.destroy();
    }
    let dark = theme::by_id("dark").unwrap();
    let light = theme::by_id("light").unwrap();

    theme::apply(light.clone());
    assert_eq!(theme::current().id, "light");
    assert_eq!(
        adw::StyleManager::default().color_scheme(),
        adw::ColorScheme::ForceLight
    );
    assert!((hunk_red(&window) - light.palette.hunk.background[0]).abs() < 0.01);

    theme::apply(dark.clone());
    assert_eq!(theme::current().id, dark.id);
    assert_eq!(
        adw::StyleManager::default().color_scheme(),
        adw::ColorScheme::ForceDark
    );
    assert!((hunk_red(&window) - dark.palette.hunk.background[0]).abs() < 0.01);
    // The hidden shortcuts cycle in both directions, wrap, and ignore repeats.
    let controllers = window.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-theme-keys"))
        .unwrap();
    use gtk::gdk::{Key, ModifierType};
    let press = |key: Key, modifiers: ModifierType| {
        keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &modifiers])
    };
    let release =
        |key: Key| keys.emit_by_name::<()>("key-released", &[&key, &0u32, &ModifierType::ALT_MASK]);
    let forward = ModifierType::ALT_MASK;
    let backward = forward | ModifierType::SHIFT_MASK;
    assert!(!press(Key::Alt_R, forward));
    assert!(press(Key::t, forward));
    assert_eq!(theme::current().id, "light");
    assert!(
        window
            .last_toast
            .borrow()
            .as_ref()
            .unwrap()
            .title()
            .unwrap()
            .contains("Based Light")
    );
    assert!(press(Key::t, forward));
    assert_eq!(theme::current().id, "light");
    release(Key::t);
    assert!(press(Key::t, forward));
    assert_eq!(theme::current().id, "cola-n-cream");
    release(Key::t);
    assert!(press(Key::t, forward));
    assert_eq!(theme::current().id, "dark");
    release(Key::t);
    assert!(press(Key::T, backward));
    assert_eq!(theme::current().id, "cola-n-cream");
    release(Key::T);
    theme::apply(dark.clone());
    window.window.destroy();
}

fn focused_line_number_color_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let users = dir.join("grape-catalog");
    let bundle = users.join("grape-bubblegum");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(
        bundle.join("theme.conf"),
        include_str!("../../../examples/themes/grape-bubblegum/theme.conf"),
    )
    .unwrap();
    std::fs::write(
        bundle.join("scheme.xml"),
        include_str!("../../../examples/themes/grape-bubblegum/scheme.xml"),
    )
    .unwrap();
    let catalog =
        crate::ui::theme_catalog::Catalog::load(&users, &dir.join("grape-catalog-styles"));
    let grape = catalog
        .by_id("grape-bubblegum")
        .expect("Grape Bubblegum theme");
    theme::apply(grape.clone());
    assert_eq!(grape.palette.line_number, "#a4a1ad");
    assert_eq!(grape.palette.line_number_strong, "#f8f8f2");
    assert!(
        grape.palette.line_number_strong_bold,
        "an unset current-line-number bold is bold, matching the editor"
    );
    assert_eq!(
        grape.palette.gutter_fallback.as_deref(),
        Some("rgba(248, 248, 242, 0.50)")
    );

    let path = dir.join("grape-line-numbers.txt");
    std::fs::write(&path, "a\nB\nC\nD\nE\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("a\nX\nC\nD\nE\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    gtk::test_widget_wait_for_draw(&window.window);

    assert_eq!(window.diff().full_line_number_strong(false), Some((1, 2)));
    assert_eq!(window.diff().full_line_number_strong(true), Some((1, 2)));
    // The gutter's derived 50% opacity must not dim the custom renderer's
    // already-opaque markup colours a second time.
    assert_eq!(window.diff().line_number_color_alpha(false), 1.0);
    assert_eq!(window.diff().line_number_color_alpha(true), 1.0);

    let strong = window.diff().line_number_markup_for_test(false, 1);
    assert!(strong.contains(r##"foreground="#f8f8f2""##), "{strong}");
    assert!(strong.contains(r##"weight="bold""##), "{strong}");
    let normal = window.diff().line_number_markup_for_test(false, 0);
    assert!(normal.contains(r##"foreground="#a4a1ad""##), "{normal}");
    assert!(!normal.contains(r##"weight="bold""##), "{normal}");

    window.window.destroy();
    theme::apply(theme::by_id("dark").unwrap());
}

fn search_replace_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let editor = AppWindow::with_store(app, store.clone());
    let editor_tab = editor.active_tab();
    let buffer = &editor_tab.editor_buffer;
    // Ordinary typing must not implicitly open Find when editor focus is lost.
    assert!(
        editor
            .active_tab()
            .search_bar
            .key_capture_widget()
            .is_none()
    );
    editor.window.present();
    gtk::prelude::GtkWindowExt::set_focus(&editor.window, None::<&gtk::Widget>);
    assert!(gtk::prelude::GtkWindowExt::focus(&editor.window).is_none());
    let before = editor.current_text();
    AppWindow::finish_open_dialog(&editor, None);
    assert_eq!(
        gtk::prelude::GtkWindowExt::focus(&editor.window),
        Some(
            editor
                .active_tab()
                .editor_view
                .clone()
                .upcast::<gtk::Widget>()
        )
    );
    assert_eq!(editor.current_text(), before);
    assert!(!editor.active_tab().search_bar.is_search_mode());
    let replace = editor.window.lookup_action("replace").unwrap();
    let one = editor.window.lookup_action("replace-one").unwrap();
    let all = editor.window.lookup_action("replace-all").unwrap();
    assert!(replace.is_enabled());
    assert!(!all.is_enabled());
    replace.activate(None);
    assert!(editor.active_tab().search_bar.is_search_mode());

    // Escape closes the whole bar and restores editor focus from every focus
    // target in the window: the replace entry, a search control, the search
    // entry and the editor itself.
    editor.window.present();
    let controllers = editor.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-search-keys"))
        .expect("search key controller");
    assert_eq!(keys.propagation_phase(), gtk::PropagationPhase::Bubble);
    let escape = || {
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[
                &gtk::gdk::Key::Escape,
                &0u32,
                &gtk::gdk::ModifierType::empty(),
            ],
        )
    };
    assert!(!keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gtk::gdk::Key::a, &0u32, &gtk::gdk::ModifierType::empty()],
    ));
    assert!(editor.active_tab().search_bar.is_search_mode());

    for target in [
        editor
            .active_tab()
            .search_controls
            .replacement
            .clone()
            .upcast::<gtk::Widget>(),
        editor
            .active_tab()
            .search_controls
            .match_case
            .clone()
            .upcast::<gtk::Widget>(),
        editor
            .active_tab()
            .search_entry
            .clone()
            .upcast::<gtk::Widget>(),
        editor
            .active_tab()
            .editor_view
            .clone()
            .upcast::<gtk::Widget>(),
    ] {
        target.grab_focus();
        assert!(escape());
        assert!(!editor.active_tab().search_bar.is_search_mode());
        assert_eq!(
            gtk::prelude::GtkWindowExt::focus(&editor.window),
            Some(
                editor
                    .active_tab()
                    .editor_view
                    .clone()
                    .upcast::<gtk::Widget>()
            )
        );
        replace.activate(None);
        assert!(editor.active_tab().search_bar.is_search_mode());
    }

    // With the bar closed, Escape is left to the focused widget.
    editor.active_tab().search_bar.set_search_mode(false);
    editor.active_tab().editor_view.grab_focus();
    assert!(!escape());
    assert!(!editor.active_tab().search_bar.is_search_mode());

    replace.activate(None);
    assert!(editor.active_tab().search_bar.is_search_mode());

    editor.set_editor_text("Cat cat CAT\né 猫 é\n");
    editor.active_tab().search_entry.set_text("cat");
    editor
        .active_tab()
        .search_entry
        .emit_by_name::<()>("search-changed", &[]);
    editor
        .active_tab()
        .search_controls
        .replacement
        .set_text("dog");
    assert!(one.is_enabled());
    assert_eq!(editor.selection_offsets(), Some((0, 3)));
    one.activate(None);
    assert_eq!(editor.current_text(), "dog cat CAT\né 猫 é\n");
    assert_eq!(editor.selection_offsets(), Some((4, 7)));
    undo_editor(&editor);
    assert_eq!(editor.current_text(), "Cat cat CAT\né 猫 é\n");

    // Replace All is one undo step, case-insensitive by default.
    all.activate(None);
    assert_eq!(editor.current_text(), "dog dog dog\né 猫 é\n");
    undo_editor(&editor);
    assert_eq!(editor.current_text(), "Cat cat CAT\né 猫 é\n");
    editor
        .active_tab()
        .search_controls
        .match_case
        .set_active(true);
    all.activate(None);
    assert_eq!(editor.current_text(), "Cat dog CAT\né 猫 é\n");
    undo_editor(&editor);

    // Character offsets, literal tabs and replacement containing the query.
    editor.active_tab().search_entry.set_text("é");
    editor
        .active_tab()
        .search_controls
        .replacement
        .set_text("é\t猫");
    all.activate(None);
    assert_eq!(editor.current_text(), "Cat cat CAT\né\t猫 猫 é\t猫\n");
    editor.active_tab().search_entry.set_text("\t猫");
    editor
        .active_tab()
        .search_controls
        .replacement
        .set_text("\t犬");
    buffer.select_range(&buffer.iter_at_offset(13), &buffer.iter_at_offset(15));
    one.activate(None);
    assert_eq!(editor.current_text(), "Cat cat CAT\né\t犬 猫 é\t猫\n");
    undo_editor(&editor);
    undo_editor(&editor);
    assert_eq!(editor.current_text(), "Cat cat CAT\né 猫 é\n");

    // Empty replacement deletes; a non-match selection is never replaced.
    editor.active_tab().search_entry.set_text("é");
    editor.active_tab().search_controls.replacement.set_text("");
    all.activate(None);
    assert_eq!(editor.current_text(), "Cat cat CAT\n 猫 \n");
    undo_editor(&editor);
    buffer.select_range(&buffer.iter_at_offset(0), &buffer.iter_at_offset(3));
    one.activate(None);
    assert_eq!(editor.current_text(), "Cat cat CAT\né 猫 é\n");
    assert_eq!(editor.selection_offsets(), Some((12, 13)));

    // Literal matching, non-overlapping matches and no-match no-ops.
    editor.set_editor_text(".* .* aaaa\r\n");
    editor.active_tab().search_entry.set_text(".*");
    editor
        .active_tab()
        .search_controls
        .replacement
        .set_text("x");
    all.activate(None);
    assert_eq!(editor.current_text(), "x x aaaa\r\n");
    undo_editor(&editor);
    editor.active_tab().search_entry.set_text("aa");
    editor
        .active_tab()
        .search_controls
        .replacement
        .set_text("aaa");
    all.activate(None);
    assert_eq!(editor.current_text(), ".* .* aaaaaa\r\n");
    undo_editor(&editor);
    editor.active_tab().search_entry.set_text("missing");
    editor.active_tab().flags.dirty.set(false);
    all.activate(None);
    assert_eq!(editor.current_text(), ".* .* aaaa\r\n");
    assert!(!editor.active_tab().flags.dirty.get());

    // Find still wraps and shares Match Case with Replace.
    editor.active_tab().search_entry.set_text(".*");
    buffer.place_cursor(&buffer.end_iter());
    editor
        .active_tab()
        .search_entry
        .emit_by_name::<()>("activate", &[]);
    assert_eq!(editor.selection_offsets(), Some((0, 2)));
    editor
        .active_tab()
        .search_entry
        .emit_by_name::<()>("activate", &[]);
    assert_eq!(editor.selection_offsets(), Some((3, 5)));
    editor
        .active_tab()
        .search_entry
        .emit_by_name::<()>("activate", &[]);
    assert_eq!(editor.selection_offsets(), Some((0, 2)));

    // Previous/Next navigation works bidirectionally and even when the search
    // bar is closed (F3 / Shift+F3).
    let find_action = editor
        .window
        .lookup_action("find")
        .unwrap()
        .downcast::<gtk::gio::SimpleAction>()
        .unwrap();
    let find_next = editor
        .window
        .lookup_action("find-next")
        .unwrap()
        .downcast::<gtk::gio::SimpleAction>()
        .unwrap();
    let find_prev = editor
        .window
        .lookup_action("find-previous")
        .unwrap()
        .downcast::<gtk::gio::SimpleAction>()
        .unwrap();
    find_prev.activate(None);
    assert_eq!(editor.selection_offsets(), Some((3, 5)));
    editor.active_tab().search_bar.set_search_mode(false);
    find_next.activate(None);
    assert_eq!(editor.selection_offsets(), Some((0, 2)));
    find_prev.activate(None);
    assert_eq!(editor.selection_offsets(), Some((3, 5)));

    // Selection pre-population on Ctrl+F (single-line only) and cursor-anchored
    // incremental search.
    editor.set_editor_text("cat scatter cat\nsecond line\n");
    editor
        .active_tab()
        .search_controls
        .match_case
        .set_active(false);
    editor
        .active_tab()
        .search_controls
        .whole_word
        .set_active(false);
    buffer.select_range(&buffer.iter_at_offset(12), &buffer.iter_at_offset(15));
    find_action.activate(None);
    assert_eq!(editor.active_tab().search_entry.text().as_str(), "cat");
    assert_eq!(
        editor.active_tab().search_entry.selection_bounds(),
        Some((0, 3))
    );
    // Multi-line selection leaves the existing query intact.
    buffer.select_range(&buffer.iter_at_offset(0), &buffer.iter_at_offset(20));
    find_action.activate(None);
    assert_eq!(editor.active_tab().search_entry.text().as_str(), "cat");

    // Incremental search starts from the cursor anchor rather than line 1.
    editor.active_tab().search_bar.set_search_mode(false);
    buffer.place_cursor(&buffer.iter_at_offset(10));
    find_action.activate(None);
    editor.active_tab().search_entry.set_text("cat");
    editor
        .active_tab()
        .search_entry
        .emit_by_name::<()>("search-changed", &[]);
    assert_eq!(editor.selection_offsets(), Some((12, 15)));

    // Whole Word matches "cat" but skips "scatter".
    editor
        .active_tab()
        .search_controls
        .whole_word
        .set_active(true);
    buffer.place_cursor(&buffer.start_iter());
    find_next.activate(None);
    assert_eq!(editor.selection_offsets(), Some((0, 3)));
    find_next.activate(None);
    assert_eq!(editor.selection_offsets(), Some((12, 15)));
    editor
        .active_tab()
        .search_controls
        .whole_word
        .set_active(false);

    // Live match count and zero-match disabling after the async scan settles.
    wait_for(|| {
        editor.active_tab().search_controls.match_count.is_visible()
            && editor
                .active_tab()
                .search_controls
                .match_count
                .text()
                .as_str()
                == "3 of 3"
    });

    editor.active_tab().search_entry.set_text("not-present");
    wait_for(|| {
        editor
            .active_tab()
            .search_controls
            .match_count
            .text()
            .as_str()
            == "No matches"
    });
    assert!(!one.is_enabled());
    assert!(!all.is_enabled());
    assert!(!find_next.is_enabled());
    assert!(!find_prev.is_enabled());

    // Smart Ctrl+H focuses the Replace field when Find is already open with a
    // query and no new selection was pre-populated.
    editor.active_tab().search_entry.set_text("cat");
    buffer.place_cursor(&buffer.start_iter());
    replace.activate(None);
    assert!(
        editor
            .active_tab()
            .search_controls
            .replace_toggle
            .is_active()
    );
    let focus = gtk::prelude::GtkWindowExt::focus(&editor.window).unwrap();
    assert!(
        focus == editor.active_tab().search_controls.replacement
            || focus.is_ancestor(&editor.active_tab().search_controls.replacement)
    );

    editor.set_editor_text(".* .* aaaa\r\n");
    editor.active_tab().search_entry.set_text(".*");
    editor
        .active_tab()
        .search_controls
        .match_case
        .set_active(true);
    wait_for(|| {
        editor
            .active_tab()
            .search_controls
            .match_count
            .text()
            .as_str()
            .contains('2')
    });

    editor.set_read_only(true);
    assert!(!replace.is_enabled());
    assert!(!one.is_enabled());
    assert!(!all.is_enabled());
    assert!(editor.window.lookup_action("find").unwrap().is_enabled());
    all.activate(None);
    assert_eq!(editor.current_text(), ".* .* aaaa\r\n");
    editor.set_read_only(false);
    assert!(all.is_enabled());
    editor.active_tab().search_entry.set_text("");
    editor
        .active_tab()
        .search_entry
        .emit_by_name::<()>("search-changed", &[]);
    assert!(!one.is_enabled());
    assert!(!all.is_enabled());

    let path = dir.join("replace.md");
    std::fs::write(&path, "baseline\n").unwrap();
    AppWindow::open_path(&editor, &path);
    editor.create_baseline();
    editor.set_editor_text("changed\n");
    editor.active_tab().search_entry.set_text("changed");
    editor.enter_diff();
    assert!(editor.diff_active());
    assert!(!replace.is_enabled());
    assert!(!all.is_enabled());
    assert!(!editor.active_tab().search_bar.is_search_mode());
    editor.exit_diff();
    assert!(replace.is_enabled());
    assert!(all.is_enabled());
    editor.window.destroy();
}

fn review_button_follows_text_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("review-revert.txt");
    std::fs::write(&path, "baseline\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    wait_for(|| !window.diff_button.is_sensitive());

    // Edit and undo before the queued dirty check runs: Review must fall back
    // to disabled once the text matches the baseline again.
    let buffer = window.active_tab().editor_buffer.clone();
    let mut inserted = buffer.start_iter();
    buffer.insert(&mut inserted, "x");
    assert!(window.diff_button.is_sensitive(), "an edit enables Review");
    let mut start = buffer.start_iter();
    let mut end = buffer.iter_at_offset(1);
    buffer.delete(&mut start, &mut end);
    assert_eq!(window.current_text(), "baseline\n");
    wait_for(|| !window.diff_button.is_sensitive());
    window.window.destroy();
}

fn status_menu_first_open_scenario(app: &adw::Application, store: &BaselineStore) {
    fn click_label(label: &gtk::Label) {
        let controllers = label.observe_controllers();
        let click = (0..controllers.n_items())
            .filter_map(|i| controllers.item(i))
            .find_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
            .expect("status-bar field click gesture");
        click.emit_by_name::<()>("released", &[&1i32, &0.0f64, &0.0f64]);
    }

    fn assert_fully_sized(window: &gtk::Window, popover: &gtk::Popover, what: &str) {
        gtk::test_widget_wait_for_draw(window);
        let mut found = false;
        for widget in widgets(popover.upcast_ref()) {
            if let Ok(scroller) = widget.downcast::<gtk::ScrolledWindow>() {
                found = true;
                let vadj = scroller.vadjustment();
                assert!(scroller.height() > 0, "{what} scroller not allocated");
                assert!(
                    vadj.upper() <= vadj.page_size() + 0.5,
                    "{what} clipped on first open: upper={} page={}",
                    vadj.upper(),
                    vadj.page_size()
                );
            }
        }
        assert!(found, "{what} popover should contain a scroller");
    }

    fn assert_anchored_to_label(popover: &gtk::Popover, label: &gtk::Label, what: &str) {
        let parent = popover
            .parent()
            .unwrap_or_else(|| panic!("{what} popover has no parent"));
        assert!(
            parent.layout_manager().is_some(),
            "{what} parent should have a GtkLayoutManager"
        );
        let bounds = label
            .compute_bounds(&parent)
            .unwrap_or_else(|| panic!("{what} label bounds unavailable in popover parent"));
        let (has_rect, rect) = popover.pointing_to();
        assert!(has_rect, "{what} popover should have pointing_to set");
        let expected_x = bounds.x().round() as i32;
        let expected_y = bounds.y().round() as i32;
        let expected_w = bounds.width().round().max(1.0) as i32;
        let expected_h = bounds.height().round().max(1.0) as i32;
        assert!(
            (rect.x() - expected_x).abs() <= 1
                && (rect.y() - expected_y).abs() <= 1
                && (rect.width() - expected_w).abs() <= 1
                && (rect.height() - expected_h).abs() <= 1,
            "{what} pointing_to {rect:?} does not match label bounds ({expected_x}, {expected_y}, {expected_w}, {expected_h})"
        );
    }

    let window = AppWindow::with_store(app, store.clone());
    window.set_editor_text("first\nsecond\n");
    window.window.present();
    wait_for(|| window.window.is_mapped());
    let tab = window.active_tab();
    assert!(!tab.status.has_any_lazy_popover());

    // The MODE popover is built on first click; its multi-section header
    // separator must not be clipped by a short first allocation, it must stay
    // anchored to the mode label, and reopening must match its first height.
    let mode_label = tab.status.mode_label().unwrap().clone();
    wait_for(|| mode_label.is_mapped());
    gtk::test_widget_wait_for_draw(&window.window);
    let mode_bounds_before = mode_label
        .compute_bounds(&tab.status.root)
        .expect("MODE label bounds before open");
    click_label(&mode_label);
    let mode_popover = tab.status.mode_popover().clone();
    wait_for(|| mode_popover.is_mapped());
    assert_fully_sized(
        window.window.upcast_ref(),
        mode_popover.upcast_ref(),
        "MODE",
    );
    assert_anchored_to_label(mode_popover.upcast_ref(), &mode_label, "MODE");
    let mode_bounds_during = mode_label
        .compute_bounds(&tab.status.root)
        .expect("MODE label bounds during open");
    assert!(
        (mode_bounds_during.x() - mode_bounds_before.x()).abs() <= 1.0
            && (mode_bounds_during.width() - mode_bounds_before.width()).abs() <= 1.0,
        "MODE label shifted when popover opened: before={mode_bounds_before:?} during={mode_bounds_during:?}"
    );
    let mode_first_height = mode_popover.height();
    assert!(mode_first_height > 0);
    mode_popover.popdown();
    wait_for(|| !mode_popover.is_visible());

    click_label(&mode_label);
    wait_for(|| mode_popover.is_mapped());
    assert_fully_sized(
        window.window.upcast_ref(),
        mode_popover.upcast_ref(),
        "MODE reopen",
    );
    assert_anchored_to_label(mode_popover.upcast_ref(), &mode_label, "MODE reopen");
    assert_eq!(mode_popover.height(), mode_first_height);
    mode_popover.popdown();
    wait_for(|| !mode_popover.is_visible());

    // The EOL Conversion popover shares the same headed-menu construction,
    // matches height across opens, and refreshes pointing_to when the label's
    // width/position shifts inside the status bar.
    let eol_label = tab.status.ending_label().clone();
    wait_for(|| eol_label.is_sensitive());
    gtk::test_widget_wait_for_draw(&window.window);
    let eol_bounds_before = eol_label
        .compute_bounds(&tab.status.root)
        .expect("EOL label bounds before open");
    click_label(&eol_label);
    let eol_popover = tab
        .status
        .popovers()
        .into_iter()
        .find(|popover| popover != mode_popover.upcast_ref::<gtk::Popover>())
        .expect("EOL popover");
    wait_for(|| eol_popover.is_mapped());
    assert_fully_sized(window.window.upcast_ref(), &eol_popover, "EOL Conversion");
    assert_anchored_to_label(&eol_popover, &eol_label, "EOL Conversion");
    let eol_bounds_during = eol_label
        .compute_bounds(&tab.status.root)
        .expect("EOL label bounds during open");
    assert!(
        (eol_bounds_during.x() - eol_bounds_before.x()).abs() <= 1.0
            && (eol_bounds_during.width() - eol_bounds_before.width()).abs() <= 1.0,
        "EOL label shifted when popover opened: before={eol_bounds_before:?} during={eol_bounds_during:?}"
    );
    let eol_first_height = eol_popover.height();
    let eol_first_rect = eol_popover.pointing_to().1;
    eol_popover.popdown();
    wait_for(|| !eol_popover.is_visible());

    click_label(&eol_label);
    wait_for(|| eol_popover.is_mapped());
    assert_fully_sized(
        window.window.upcast_ref(),
        &eol_popover,
        "EOL Conversion reopen",
    );
    assert_anchored_to_label(&eol_popover, &eol_label, "EOL Conversion reopen");
    assert_eq!(eol_popover.height(), eol_first_height);
    eol_popover.popdown();
    wait_for(|| !eol_popover.is_visible());

    // Switch from "Unix (LF)" to wider "Windows (CRLF)" so the label's bounds
    // inside the status bar shift, then verify reopening re-anchors to it.
    window.set_editor_text("first\r\nsecond\r\n");
    window.update_status();
    wait_for(|| eol_label.text() == "Windows (CRLF)");
    gtk::test_widget_wait_for_draw(&window.window);
    click_label(&eol_label);
    wait_for(|| eol_popover.is_mapped());
    assert_fully_sized(
        window.window.upcast_ref(),
        &eol_popover,
        "EOL Conversion after label resize",
    );
    assert_anchored_to_label(
        &eol_popover,
        &eol_label,
        "EOL Conversion after label resize",
    );
    let eol_resized_rect = eol_popover.pointing_to().1;
    assert_ne!(
        eol_resized_rect, eol_first_rect,
        "EOL pointing_to should update when label width shifts"
    );
    eol_popover.popdown();
    wait_for(|| !eol_popover.is_visible());

    // The whitespace-indicator popover has dynamically shown/hidden rows and
    // must open at full natural height and resize cleanly while open without
    // losing visibility or clipping.
    window.set_editor_text("one \n \n");
    window.update_status();
    let ws_label = tab.status.trailing_label().unwrap().clone();
    wait_for(|| ws_label.is_mapped());
    gtk::test_widget_wait_for_draw(&window.window);
    let ws_bounds_before = ws_label
        .compute_bounds(&tab.status.root)
        .expect("Whitespace label bounds before open");
    click_status_indicator(&ws_label, gtk::gdk::BUTTON_SECONDARY);
    let ws_popover = tab.status.whitespace_popover().clone();
    wait_for(|| ws_popover.is_mapped());
    gtk::test_widget_wait_for_draw(&window.window);
    assert_anchored_to_label(&ws_popover, &ws_label, "Whitespace");
    let ws_bounds_during = ws_label
        .compute_bounds(&tab.status.root)
        .expect("Whitespace label bounds during open");
    assert!(
        (ws_bounds_during.x() - ws_bounds_before.x()).abs() <= 1.0
            && (ws_bounds_during.width() - ws_bounds_before.width()).abs() <= 1.0,
        "Whitespace indicator shifted when popover opened: before={ws_bounds_before:?} during={ws_bounds_during:?}"
    );
    let ws_child = ws_popover.child().expect("Whitespace popover child");
    let (_, ws_nat_two, _, _) = ws_child.measure(gtk::Orientation::Vertical, -1);
    let ws_two_height = ws_child.height() + ws_child.margin_top() + ws_child.margin_bottom();
    assert!(
        ws_two_height >= ws_nat_two && ws_child.height() > 0,
        "Whitespace popover clipped on first open: alloc={ws_two_height} nat={ws_nat_two}"
    );

    // Adding a third whitespace issue while open grows the popover cleanly.
    window.set_editor_text("\t one \n \n");
    window.update_status();
    gtk::test_widget_wait_for_draw(&window.window);
    assert!(ws_popover.is_visible() && ws_popover.is_mapped());
    let (_, ws_nat_three, _, _) = ws_child.measure(gtk::Orientation::Vertical, -1);
    let ws_three_height = ws_child.height() + ws_child.margin_top() + ws_child.margin_bottom();
    assert!(
        ws_three_height > ws_two_height && ws_three_height >= ws_nat_three,
        "Whitespace popover did not grow while open: before={ws_two_height} after={ws_three_height} nat={ws_nat_three}"
    );

    // Showing the baseline-diff ▲ beside the whitespace dot while the popover
    // is open shifts the dot right inside `indicators`; the popover must
    // re-anchor to the dot's new bounds.
    tab.status.set_baseline_diff(true);
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| ws_popover.pointing_to().1.x() > 0);
    assert_anchored_to_label(&ws_popover, &ws_label, "Whitespace after baseline-diff");
    tab.status.set_baseline_diff(false);
    ws_popover.popdown();
    wait_for(|| !ws_popover.is_visible());

    // ProcessLogErrorPopover is parented to GtkToggleButton (BinLayout) and
    // must size to full natural dimensions on first open and live text updates.
    tab.status.set_process_controls(true, false, false);
    tab.status.set_process_log_state(
        true,
        false,
        crate::ui::status_bar::ProcessLogSeverity::Error,
    );
    let controls = tab.status.process_controls().unwrap();
    wait_for(|| controls.log_button.is_mapped());
    tab.status.warn_process_log_error("Exited (1)");
    let log_popover = controls.log_error_popover().expect("log error popover");
    wait_for(|| log_popover.is_mapped());
    gtk::test_widget_wait_for_draw(&window.window);
    assert!(
        log_popover
            .parent()
            .and_then(|p| p.layout_manager())
            .is_some(),
        "ProcessLogErrorPopover parent should have a GtkLayoutManager"
    );
    let log_child = log_popover.child().expect("log error popover child");
    let (_, log_nat_w, _, _) = log_child.measure(gtk::Orientation::Horizontal, -1);
    let (_, log_nat_h, _, _) = log_child.measure(gtk::Orientation::Vertical, -1);
    let log_short_w = log_child.width() + log_child.margin_start() + log_child.margin_end();
    let log_short_h = log_child.height() + log_child.margin_top() + log_child.margin_bottom();
    assert!(
        log_short_w >= log_nat_w && log_short_h >= log_nat_h,
        "ProcessLogErrorPopover clipped on first open: alloc=({log_short_w}, {log_short_h}) nat=({log_nat_w}, {log_nat_h})"
    );
    tab.status
        .warn_process_log_error("Exited (127) — longer status text");
    gtk::test_widget_wait_for_draw(&window.window);
    assert!(log_popover.is_visible() && log_popover.is_mapped());
    let (_, log_nat_w2, _, _) = log_child.measure(gtk::Orientation::Horizontal, -1);
    let log_long_w = log_child.width() + log_child.margin_start() + log_child.margin_end();
    assert!(
        log_long_w > log_short_w && log_long_w >= log_nat_w2,
        "ProcessLogErrorPopover did not grow on longer text: before={log_short_w} after={log_long_w} nat={log_nat_w2}"
    );
    tab.status.dismiss_process_log_error();

    window.window.destroy();
}

fn read_only_warning_scenario(app: &adw::Application, store: &BaselineStore) {
    use crate::ui::status_bar::READ_ONLY_WARNING_CLASS;
    use gtk::gdk::{Key, ModifierType as Mod};
    use gtk::prelude::GtkWindowExt;

    let window = AppWindow::with_store(app, store.clone());
    assert!(!window.active_tab().status.has_any_lazy_popover());
    window.set_editor_text("plain text\n");
    window.set_read_only(true);
    assert!(!window.active_tab().status.has_any_lazy_popover());
    window.window.present();
    window.active_tab().editor_view.grab_focus();
    wait_for(|| {
        window.active_tab().editor_view.is_mapped()
            && GtkWindowExt::focus(&window.window).as_ref()
                == Some(window.active_tab().editor_view.upcast_ref())
    });
    let editor_focus = GtkWindowExt::focus(&window.window);
    let tab = window.active_tab();
    let popover = tab.status.mode_popover();
    let warning = tab.status.read_only_warning_popover().unwrap();
    let keys = named_key_controller(
        window.active_tab().editor_view.upcast_ref(),
        "based-read-only-keys",
    );
    let press = |key: Key, modifiers: Mod| {
        keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &modifiers])
    };
    let tab = window.active_tab();
    let buffer = &tab.editor_buffer;
    buffer.select_range(&buffer.start_iter(), &buffer.iter_at_offset(5));
    let selection = buffer.selection_bounds();

    assert!(!press(Key::Left, Mod::empty()));
    assert!(!press(Key::Left, Mod::SHIFT_MASK));
    assert!(!press(Key::Tab, Mod::empty()));
    assert!(!press(Key::c, Mod::CONTROL_MASK));
    window
        .active_tab()
        .editor_view
        .emit_by_name::<()>("copy-clipboard", &[]);
    assert!(!warning.is_visible());
    assert!(!popover.is_visible());

    let warning_anchor = warning.parent().unwrap();
    let anchor_width_before = warning_anchor.width();
    assert!(anchor_width_before > 0);
    assert!(press(Key::a, Mod::empty()));
    wait_for(|| warning.is_mapped());
    assert_eq!(warning_anchor.width(), anchor_width_before);
    assert!(!popover.is_visible());
    assert!(warning.has_css_class(READ_ONLY_WARNING_CLASS));
    // The dedicated warning popover omits the MODE header.
    assert!(find_widget_with_class(warning.upcast_ref(), "based-popover-header").is_none());
    let entry = find_widget_with_class(warning.upcast_ref(), "flat").unwrap();
    assert_eq!(entry.css_name(), "button");
    assert!(entry.has_css_class("based-tab-menu-check-row"));
    let entry_check = entry
        .first_child()
        .expect("warning row content")
        .first_child()
        .expect("warning row label")
        .next_sibling()
        .expect("warning row checkmark");
    assert!(entry_check.get_visible());
    assert!(!warning.is_autohide());
    assert!(window.read_only_warning_shield.is_visible());
    assert_eq!(GtkWindowExt::focus(&window.window), editor_focus);
    assert_eq!(window.current_text(), "plain text\n");
    assert_eq!(buffer.selection_bounds(), selection);
    assert!(press(Key::Return, Mod::empty()));
    assert!(!press(Key::Escape, Mod::empty()));
    assert!(!warning.is_visible());
    assert!(!window.read_only_warning_shield.is_visible());

    // Native editing actions also report the warning before mutating text.
    for signal in ["backspace", "cut-clipboard", "paste-clipboard"] {
        window
            .active_tab()
            .editor_view
            .emit_by_name::<()>(signal, &[]);
        assert!(warning.is_visible(), "{signal} did not open the warning");
        assert!(window.read_only_warning_shield.is_visible());
        assert_eq!(GtkWindowExt::focus(&window.window), editor_focus);
        assert_eq!(buffer.selection_bounds(), selection);
        warning.popdown();
    }
    window
        .active_tab()
        .editor_view
        .emit_by_name::<()>("delete-from-cursor", &[&gtk::DeleteType::Chars, &1i32]);
    assert!(warning.is_visible());
    wait_for(|| !warning.is_visible());
    assert!(!window.read_only_warning_shield.is_visible());
    assert_eq!(GtkWindowExt::focus(&window.window), editor_focus);
    assert_eq!(window.current_text(), "plain text\n");
    assert_eq!(buffer.selection_bounds(), selection);

    // While the warning is visible, a transparent, non-focusable overlay
    // shield covers the window, absorbing pointer hover/cursors/clicks
    // outside the warning popover and dismissing the warning on press.
    assert!(press(Key::a, Mod::empty()));
    wait_for(|| warning.is_visible());
    assert!(window.read_only_warning_shield.is_visible());
    assert!(!window.read_only_warning_shield.can_focus());
    assert!(!window.read_only_warning_shield.is_focusable());
    let shield_controllers = window.read_only_warning_shield.observe_controllers();
    let shield_click = (0..shield_controllers.n_items())
        .filter_map(|i| shield_controllers.item(i))
        .find_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .expect("read-only warning shield click gesture");
    shield_click.emit_by_name::<()>("pressed", &[&1i32, &5.0f64, &5.0f64]);
    assert!(!warning.is_visible());
    assert!(!window.read_only_warning_shield.is_visible());

    // Clicking the mode field while the warning shows hits the overlay
    // shield (dismissing the warning without opening the menu); clicking
    // again opens the normal menu, which suppresses the "Mode" tooltip
    // while visible.
    assert!(press(Key::z, Mod::CONTROL_MASK));
    let label = tab.status.mode_label().unwrap();
    assert_eq!(label.tooltip_text().as_deref(), Some("Mode"));
    assert!(!label.has_tooltip());
    assert!(window.read_only_warning_shield.is_visible());
    shield_click.emit_by_name::<()>("pressed", &[&1i32, &5.0f64, &5.0f64]);
    assert!(!warning.is_visible());
    assert!(!window.read_only_warning_shield.is_visible());
    assert!(!popover.is_visible());
    let controllers = label.observe_controllers();
    let click = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i))
        .find_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .unwrap();
    window.window.set_focus_visible(false);
    click.emit_by_name::<()>("released", &[&1i32, &0.0f64, &0.0f64]);
    assert!(popover.is_visible());
    assert!(!label.has_tooltip());
    assert!(popover.is_autohide());
    assert!(!popover.has_css_class(READ_ONLY_WARNING_CLASS));
    assert!(popover.has_css_class("based-menu-popover"));
    // The single item is a custom toggle row: **Read Only** label, then its
    // checkmark (visible while read-only), then the `Alt+R` hint, like
    // **Word Wrap** in the main menu.
    let mode_row = find_widget_with_class(popover.upcast_ref(), "based-tab-menu-check-row")
        .expect("Read Only toggle row");
    assert!(mode_row.is_focus());
    let row_title = mode_row
        .first_child()
        .expect("toggle row content")
        .first_child()
        .expect("Read Only label")
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(row_title.text(), "Read Only");
    let row_check = row_title
        .next_sibling()
        .expect("Read Only checkmark")
        .downcast::<gtk::Image>()
        .unwrap();
    assert_eq!(
        row_check.icon_name().as_deref(),
        Some("object-select-symbolic")
    );
    assert_eq!(row_check.opacity(), 1.0);
    let row_accel = row_check
        .next_sibling()
        .expect("Alt+R hint")
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(row_accel.text(), "Alt+R");
    // The mode popover is headed, and restoring the normal menu brings
    // back the **Markdown Preview** row alongside **Read Only**.
    let mode_header = find_widget_with_class(popover.upcast_ref(), "based-popover-header")
        .expect("mode popover header")
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(mode_header.text(), "MODE");
    assert_eq!(mode_header.margin_bottom(), 0);
    assert!(popover.has_css_class("based-status-headed-popover"));
    assert!(mode_header.get_visible());
    assert_eq!(crate::ui::enabled_popover_menu_items(popover).len(), 2);
    assert!(window.window.gets_focus_visible());
    // Custom toggle rows match native menu rows' height (see based.css);
    // compared against the EOL popover's model buttons below.
    wait_for(|| mode_row.height() > 0);
    let mode_row_height = mode_row.height();
    // Clicking the toggle row toggles Read Only, dismisses the popover,
    // and restores the tooltip.
    mode_row.downcast::<gtk::Button>().unwrap().emit_clicked();
    assert!(!popover.is_visible());
    assert!(label.has_tooltip());
    assert!(!tab.flags.read_only.get());
    // Activating the action with no parameter (the `Alt+R` accel path)
    // toggles the stateful action back on.
    assert!(
        gtk::prelude::WidgetExt::activate_action(&window.window, "win.read-only", None).is_ok()
    );
    assert!(tab.flags.read_only.get());
    window.set_read_only(false);
    assert!(!tab.flags.read_only.get());

    // On a Unix (LF) document, the EOL popover omits the no-op Unix (LF) option.
    let eol_popover = tab
        .status
        .popovers()
        .into_iter()
        .find(|p| p != popover.upcast_ref::<gtk::Popover>())
        .unwrap();
    let eol_label = tab.status.ending_label();
    assert!(eol_label.is_sensitive());
    assert_eq!(
        eol_label.tooltip_text().as_deref(),
        Some("Convert line endings")
    );
    assert!(eol_label.has_tooltip());
    let eol_controllers = eol_label.observe_controllers();
    let eol_click = (0..eol_controllers.n_items())
        .filter_map(|i| eol_controllers.item(i))
        .find_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .unwrap();
    eol_click.emit_by_name::<()>("released", &[&1i32, &0.0f64, &0.0f64]);
    assert!(eol_popover.is_visible());
    assert_eq!(crate::ui::enabled_popover_menu_items(&eol_popover).len(), 1);
    assert!(context_menu_model_button(eol_popover.upcast_ref(), "Windows (CRLF)").is_some());
    assert!(context_menu_model_button(eol_popover.upcast_ref(), "Unix (LF)").is_none());
    eol_popover.popdown();

    // With no line breaks at all, the EOL field is dimmed/disabled.
    window.set_editor_text("no breaks");
    wait_for(|| !eol_label.is_sensitive());

    // On a Mixed document, clicking the status-bar EOL label opens both choices
    // with focus, Up/Down navigation, and tooltip suppression while open.
    window.set_editor_text("plain\r\ntext\n");
    wait_for(|| eol_label.is_sensitive());
    window.window.set_focus_visible(false);
    eol_click.emit_by_name::<()>("released", &[&1i32, &0.0f64, &0.0f64]);
    assert!(eol_popover.is_visible());
    assert!(!eol_label.has_tooltip());
    assert!(eol_popover.has_css_class("based-menu-popover"));
    let crlf_item = context_menu_model_button(eol_popover.upcast_ref(), "Windows (CRLF)").unwrap();
    let lf_item = context_menu_model_button(eol_popover.upcast_ref(), "Unix (LF)").unwrap();
    let eol_header = find_widget_with_class(eol_popover.upcast_ref(), "based-popover-header")
        .expect("EOL popover header")
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(eol_header.text(), "EOL CONVERSION");
    assert_eq!(eol_header.margin_bottom(), 0);
    assert!(eol_popover.has_css_class("based-status-headed-popover"));
    assert!(!eol_header.is_focusable());
    assert_eq!(eol_header.halign(), gtk::Align::Start);
    assert_eq!(eol_header.ellipsize(), gtk::pango::EllipsizeMode::None);
    assert_eq!(crate::ui::enabled_popover_menu_items(&eol_popover).len(), 2);
    assert!(crlf_item.is_focus());
    assert!(window.window.gets_focus_visible());
    wait_for(|| crlf_item.height() == mode_row_height);
    assert_eq!(crlf_item.height(), mode_row_height);
    let eol_keys = named_key_controller(eol_popover.upcast_ref(), "based-status-menu-keys");
    assert!(eol_keys.emit_by_name::<bool>("key-pressed", &[&Key::Down, &0u32, &Mod::empty()],));
    assert!(lf_item.is_focus());
    eol_popover.popdown();
    assert!(eol_label.has_tooltip());
    assert!(!press(Key::a, Mod::empty()));
    assert!(!popover.is_visible());
    window.window.destroy();
}

fn literal_tabs_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use gtk::gdk::{Key, ModifierType as Mod};

    let original = "all:\n\t\techo ok\n";
    let edited = "all:\n\techo ok\n";
    let path = dir.join("Makefile");
    std::fs::write(&path, original).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    window.open_path_in_tab(&path, false);
    let tab = window.active_tab();
    assert!(window.window.visible_dialog().is_none());
    assert!(tab.editor_view.is_editable());
    assert!(!tab.flags.dirty.get());
    assert_eq!(tab.current_text(), original);
    assert!(tab.editor_view.is_insert_spaces_instead_of_tabs());
    window.create_baseline();
    window
        .apply_behavior(Behavior {
            indentation_character: crate::core::indent::IndentStyle::Tabs,
            ..Behavior::default()
        })
        .unwrap();
    assert!(!tab.editor_view.is_insert_spaces_instead_of_tabs());
    assert!(!tab.flags.dirty.get());

    let buffer = &tab.editor_buffer;
    buffer.place_cursor(&buffer.iter_at_line(1).unwrap());
    let keys = named_key_controller(tab.editor_view.upcast_ref(), "based-tab-editing-keys");
    let press =
        |key: Key, mods: Mod| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods]);
    assert!(press(Key::ISO_Left_Tab, Mod::SHIFT_MASK));
    assert_eq!(tab.current_text(), edited);
    assert!(press(Key::Tab, Mod::empty()));
    assert_eq!(tab.current_text(), original);
    undo_editor(&window);
    assert_eq!(tab.current_text(), edited);
    tab.editor_view.activate_action("text.redo", None).unwrap();
    assert_eq!(tab.current_text(), original);
    undo_editor(&window);
    window.save_then(None);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);

    window.enter_diff();
    let diff = window.diff();
    for view in diff.views() {
        assert_eq!(view.tab_width(), tab.editor_view.tab_width());
    }
    window.focus_relative(1);
    diff.inspect_button.emit_clicked();
    assert!(tab.is_inspecting());
    let live = diff.active_left_view().buffer();
    live.select_range(&live.start_iter(), &live.end_iter());
    assert!(
        crate::ui::diff_page::selected_text(&live)
            .unwrap()
            .contains("\techo ok")
    );
    window.accept_focused();
    assert!(window.has_accepted_diff());
    window.undo_accept();
    assert!(!window.has_accepted_diff());
    window.accept_focused();
    diff.exit_button.emit_clicked();
    assert_eq!(
        store
            .read_for_canonical(&path.canonicalize().unwrap())
            .unwrap()
            .as_deref(),
        Some(edited)
    );

    let changed = "all:\n\techo changed\n";
    std::fs::write(&path, changed).unwrap();
    window.open_path_in_tab(&path, true);
    assert!(window.window.visible_dialog().is_none());
    assert_eq!(tab.current_text(), changed);
    assert!(!tab.flags.dirty.get());
    assert!(!tab.editor_view.is_insert_spaces_instead_of_tabs());
    window.window.destroy();
}

fn editing_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    // Literal tabs survive insertion even when the Tab key is set to spaces.
    let editor = AppWindow::with_store(app, store.clone());
    let buffer = editor.active_tab().editor_buffer.clone();
    editor.set_editor_text("ab\ncd\n");
    buffer.place_cursor(&buffer.start_iter());
    buffer.insert_at_cursor("x\ty");
    assert_eq!(editor.current_text(), "x\tyab\ncd\n");

    buffer.place_cursor(&buffer.start_iter());
    editor.press_tab(false);
    assert_eq!(editor.current_text(), "  x\tyab\ncd\n");
    editor.active_tab().editor_view.set_overwrite(true);
    editor.press_tab(false);
    assert_eq!(editor.current_text(), "    \tyab\ncd\n");
    editor.active_tab().editor_view.set_overwrite(false);

    editor.set_editor_text("a\n\nb\n");
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    editor.press_tab(false);
    assert_eq!(editor.current_text(), "  a\n  \n  b\n");
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    editor.press_tab(true);
    assert_eq!(editor.current_text(), "a\n\nb\n");

    // Shift+Tab is strictly lossless: an empty middle line or partial single-line step aborts.
    editor.set_editor_text("  a\n\n  b\n");
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    editor.press_tab(true);
    assert_eq!(editor.current_text(), "  a\n\n  b\n");
    editor.set_editor_text(" a\n");
    buffer.place_cursor(&buffer.start_iter());
    editor.press_tab(true);
    assert_eq!(editor.current_text(), " a\n");

    // Multi-line Space / Shift+Space adjusts indentation by 1 space; single-line Space passes through.
    let keys = named_key_controller(
        editor.active_tab().editor_view.upcast_ref(),
        "based-tab-editing-keys",
    );
    let press = |key: gtk::gdk::Key, mods: gtk::gdk::ModifierType| {
        keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods])
    };
    editor.set_editor_text("a\n\nb\n");
    buffer.select_range(&buffer.start_iter(), &buffer.iter_at_offset(1));
    assert!(!press(
        gtk::gdk::Key::space,
        gtk::gdk::ModifierType::empty()
    ));
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    assert!(press(gtk::gdk::Key::space, gtk::gdk::ModifierType::empty()));
    assert_eq!(editor.current_text(), " a\n \n b\n");
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    assert!(press(
        gtk::gdk::Key::space,
        gtk::gdk::ModifierType::SHIFT_MASK
    ));
    assert_eq!(editor.current_text(), "a\n\nb\n");
    editor.set_editor_text(" a\n\n b\n");
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    assert!(press(
        gtk::gdk::Key::space,
        gtk::gdk::ModifierType::SHIFT_MASK
    ));
    assert_eq!(editor.current_text(), " a\n\n b\n");
    // Alt+Space / Alt+Shift+Space skip truly empty lines on multi-line selections.
    let alt = gtk::gdk::ModifierType::ALT_MASK;
    let alt_shift = alt | gtk::gdk::ModifierType::SHIFT_MASK;
    editor.set_editor_text("a\n\nb\n");
    buffer.select_range(&buffer.start_iter(), &buffer.iter_at_offset(1));
    assert!(!press(gtk::gdk::Key::space, alt));
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    assert!(press(gtk::gdk::Key::space, alt));
    assert_eq!(editor.current_text(), " a\n\n b\n");
    buffer.select_range(&buffer.start_iter(), &buffer.iter_at_offset(2));
    assert!(!press(gtk::gdk::Key::space, alt_shift));
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    assert!(press(gtk::gdk::Key::space, alt_shift));
    assert_eq!(editor.current_text(), "a\n\nb\n");
    // Unindented non-empty lines still block Alt+Shift+Space.
    editor.set_editor_text(" a\n\nb\n");
    buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
    assert!(press(gtk::gdk::Key::space, alt_shift));
    assert_eq!(editor.current_text(), " a\n\nb\n");

    // Immediate BackSpace erases all auto-inserted indentation at once.
    {
        let tab = editor.active_tab();
        editor.set_editor_text("    foo");
        buffer.place_cursor(&buffer.end_iter());
        assert!(!press(
            gtk::gdk::Key::Return,
            gtk::gdk::ModifierType::empty()
        ));
        assert!(tab.awaiting_auto_indent.get());
        let mut at = buffer.end_iter();
        buffer.begin_user_action();
        buffer.insert(&mut at, "\n    ");
        buffer.end_user_action();
        assert_eq!(tab.pending_auto_indent.get(), Some((8, 12)));
        assert!(press(
            gtk::gdk::Key::BackSpace,
            gtk::gdk::ModifierType::empty()
        ));
        assert_eq!(editor.current_text(), "    foo\n");
        assert_eq!(tab.pending_auto_indent.get(), None);
        // Pressing Enter again strips the blank line's auto-indent while keeping
        // the new line indented, and BackSpace still erases the new line's indent.
        assert!(!press(
            gtk::gdk::Key::Return,
            gtk::gdk::ModifierType::empty()
        ));
        let mut at = buffer.end_iter();
        buffer.begin_user_action();
        buffer.insert(&mut at, "\n    ");
        buffer.end_user_action();
        assert_eq!(tab.pending_auto_indent.get(), Some((9, 13)));
        assert!(press(
            gtk::gdk::Key::Return,
            gtk::gdk::ModifierType::empty()
        ));
        assert_eq!(editor.current_text(), "    foo\n\n\n    ");
        assert_eq!(tab.pending_auto_indent.get(), Some((10, 14)));
        assert!(press(
            gtk::gdk::Key::BackSpace,
            gtk::gdk::ModifierType::empty()
        ));
        assert_eq!(editor.current_text(), "    foo\n\n\n");
        assert_eq!(tab.pending_auto_indent.get(), None);
        // Any intervening keypress cancels pending auto-indent erasure.
        assert!(!press(
            gtk::gdk::Key::Return,
            gtk::gdk::ModifierType::empty()
        ));
        let mut at = buffer.end_iter();
        buffer.begin_user_action();
        buffer.insert(&mut at, "\n");
        buffer.insert(&mut at, "\t\t");
        buffer.end_user_action();
        assert_eq!(tab.pending_auto_indent.get(), Some((11, 13)));
        assert!(!press(gtk::gdk::Key::x, gtk::gdk::ModifierType::empty()));
        assert_eq!(tab.pending_auto_indent.get(), None);
        assert!(!press(
            gtk::gdk::Key::BackSpace,
            gtk::gdk::ModifierType::empty()
        ));
    }

    editor.set_editor_text("a\tb\n");
    assert_eq!(editor.current_text(), "a\tb\n");
    editor.set_read_only(true);
    assert!(!editor.active_tab().editor_view.is_editable());
    assert_eq!(editor.edit_mode(), EditMode::ReadOnly);
    editor.set_read_only(false);
    assert!(editor.active_tab().editor_view.is_editable());

    // The status-bar Read Only toggle locks and unlocks a tab-free document.
    let toggle = editor.window.lookup_action("read-only").unwrap();
    editor.set_editor_text("plain\n");
    assert_eq!(toggle.state().unwrap().get::<bool>(), Some(false));
    toggle.activate(None);
    assert!(!editor.active_tab().editor_view.is_editable());
    assert_eq!(toggle.state().unwrap().get::<bool>(), Some(true));
    toggle.activate(None);
    assert!(editor.active_tab().editor_view.is_editable());
    assert_eq!(toggle.state().unwrap().get::<bool>(), Some(false));

    editor.set_editor_text("a\tb\n");
    buffer.place_cursor(&buffer.iter_at_offset(2));
    toggle.activate(None);
    toggle.activate(None);
    assert!(editor.active_tab().editor_view.is_editable());
    assert!(editor.window.visible_dialog().is_none());
    assert_eq!(editor.current_text(), "a\tb\n");
    assert_eq!(buffer.cursor_position(), 2);
    assert!(!editor.active_tab().editor_history_availability().0);

    // EOL conversion: mixed text becomes uniform, as one undo step, and
    // a read-only document is refused.
    editor.set_editor_text("a\nb\r\nc\n");
    editor.convert_line_endings(LineEnding::CrLf);
    assert_eq!(editor.current_text(), "a\r\nb\r\nc\r\n");
    undo_editor(&editor);
    assert_eq!(editor.current_text(), "a\nb\r\nc\n");
    assert_eq!(
        editor.active_tab().doc.borrow().line_ending(),
        LineEnding::Mixed
    );
    editor
        .active_tab()
        .editor_view
        .activate_action("text.redo", None)
        .unwrap();
    assert_eq!(editor.current_text(), "a\r\nb\r\nc\r\n");
    assert_eq!(
        editor.active_tab().doc.borrow().line_ending(),
        LineEnding::CrLf
    );
    editor.set_editor_text("a\r\nb\r\nc\r\n");
    editor
        .active_tab()
        .doc
        .borrow_mut()
        .set_line_ending(LineEnding::CrLf);
    editor.convert_line_endings(LineEnding::Lf);
    assert_eq!(editor.current_text(), "a\nb\nc\n");
    undo_editor(&editor);
    assert_eq!(editor.current_text(), "a\r\nb\r\nc\r\n");
    assert_eq!(
        editor.active_tab().doc.borrow().line_ending(),
        LineEnding::CrLf
    );
    editor.convert_line_endings(LineEnding::Lf);
    assert_eq!(editor.current_text(), "a\nb\nc\n");
    editor.set_read_only(true);
    editor.convert_line_endings(LineEnding::CrLf);
    assert_eq!(editor.current_text(), "a\nb\nc\n");
    editor.set_read_only(false);

    // New line breaks follow the document. This covers Enter and pasted text.
    editor.set_editor_text("a\r\nb\r\n");
    editor
        .active_tab()
        .doc
        .borrow_mut()
        .set_line_ending(LineEnding::CrLf);
    buffer.place_cursor(&buffer.end_iter());
    buffer.insert_at_cursor("\n");
    assert_eq!(editor.current_text(), "a\r\nb\r\n\r\n");
    buffer.place_cursor(&buffer.end_iter());
    let clipboard = editor.window.clipboard();
    clipboard.set_text("x\t\ny");
    buffer.paste_clipboard(&clipboard, None, true);
    wait_for(|| editor.current_text() == "a\r\nb\r\n\r\nx\t\r\ny");
    editor.set_editor_text("a\nb\n");
    editor
        .active_tab()
        .doc
        .borrow_mut()
        .set_line_ending(LineEnding::Lf);
    buffer.place_cursor(&buffer.end_iter());
    buffer.insert_at_cursor("\r\n");
    assert_eq!(editor.current_text(), "a\nb\n\n");
    editor.convert_line_endings(LineEnding::CrLf);
    assert_eq!(editor.current_text(), "a\r\nb\r\n\r\n");
    buffer.place_cursor(&buffer.end_iter());
    buffer.insert_at_cursor("\n");
    assert_eq!(editor.current_text(), "a\r\nb\r\n\r\n\r\n");

    // Indentation editing: whole document, abort cases, read-only guard.
    let scaler = AppWindow::with_store(app, store.clone());
    scaler.set_editor_text("a\n  b\n    c\n");
    scaler.edit_indentation(IndentOperation::Halve);
    assert_eq!(scaler.current_text(), "a\n b\n  c\n");
    scaler.edit_indentation(IndentOperation::Double);
    assert_eq!(scaler.current_text(), "a\n  b\n    c\n");
    scaler.set_editor_text(" odd\n");
    scaler.edit_indentation(IndentOperation::Halve);
    assert_eq!(scaler.current_text(), " odd\n");
    scaler.set_editor_text("  a\n  b\n");
    scaler.set_read_only(true);
    scaler.edit_indentation(IndentOperation::Double);
    assert_eq!(scaler.current_text(), "  a\n  b\n");

    // Add Text from File: at the cursor, BOM stripped, line endings
    // matched, one undo step, inserted text selected, tabs converted,
    // and read-only documents refused.
    let inserter = AppWindow::with_store(app, store.clone());
    let ibuf = inserter.active_tab().editor_buffer.clone();
    let source = dir.join("insert-me.txt");
    inserter.set_editor_text("a\nb\n");
    std::fs::write(&source, "\u{feff}X\r\nY\r\n").unwrap();
    ibuf.place_cursor(&ibuf.iter_at_line(1).unwrap());
    inserter.insert_file(&source);
    assert_eq!(inserter.current_text(), "a\nX\nY\nb\n");
    let (start, end) = ibuf.selection_bounds().unwrap();
    assert_eq!(ibuf.text(&start, &end, true).as_str(), "X\nY\n");
    assert_eq!(ibuf.cursor_position(), end.offset());
    assert!(inserter.active_tab().flags.dirty.get());
    undo_editor(&inserter);
    assert_eq!(inserter.current_text(), "a\nb\n");

    // A document with no line breaks keeps the inserted file's endings.
    inserter.set_editor_text("abc");
    ibuf.place_cursor(&ibuf.end_iter());
    std::fs::write(&source, "X\r\nY\r\n").unwrap();
    inserter.insert_file(&source);
    assert_eq!(inserter.current_text(), "abcX\r\nY\r\n");
    undo_editor(&inserter);
    assert_eq!(inserter.current_text(), "abc");

    inserter.set_editor_text("keep SELECTED keep\n");
    ibuf.select_range(&ibuf.iter_at_offset(5), &ibuf.iter_at_offset(13));
    std::fs::write(&source, "é\t猫").unwrap();
    inserter.insert_file(&source);
    assert_eq!(inserter.current_text(), "keep é\t猫 keep\n");
    let (start, end) = ibuf.selection_bounds().unwrap();
    assert_eq!((start.offset(), end.offset()), (5, 8));
    assert_eq!(ibuf.text(&start, &end, true).as_str(), "é\t猫");
    assert_eq!(ibuf.cursor_position(), end.offset());
    undo_editor(&inserter);
    assert_eq!(inserter.current_text(), "keep SELECTED keep\n");

    // Insert Path's File… inserts the chosen absolute path like a paste,
    // replacing the selection in one undo step.
    inserter.set_editor_text("keep SELECTED keep\n");
    ibuf.select_range(&ibuf.iter_at_offset(5), &ibuf.iter_at_offset(13));
    inserter.insert_path(&source);
    let path_text = source.display().to_string();
    assert_eq!(inserter.current_text(), format!("keep {path_text} keep\n"));
    let (start, end) = ibuf.selection_bounds().unwrap();
    assert_eq!(ibuf.text(&start, &end, true).as_str(), path_text);
    assert!(inserter.active_tab().flags.dirty.get());
    undo_editor(&inserter);
    assert_eq!(inserter.current_text(), "keep SELECTED keep\n");

    // The same insertion works unchanged for a directory path.
    inserter.set_editor_text("keep");
    ibuf.place_cursor(&ibuf.end_iter());
    inserter.insert_path(dir);
    let dir_text = dir.display().to_string();
    assert_eq!(inserter.current_text(), format!("keep{dir_text}"));
    undo_editor(&inserter);
    assert_eq!(inserter.current_text(), "keep");

    let insert_path_action = inserter.window.lookup_action("insert-path").unwrap();
    let insert_folder_action = inserter.window.lookup_action("insert-folder-path").unwrap();
    assert!(insert_path_action.is_enabled());
    assert!(insert_folder_action.is_enabled());
    inserter.set_editor_text("same\n");
    inserter.set_read_only(true);
    assert!(!insert_path_action.is_enabled());
    assert!(!insert_folder_action.is_enabled());
    inserter.insert_path(&source);
    assert_eq!(inserter.current_text(), "same\n");
    inserter.insert_file(&source);
    assert_eq!(inserter.current_text(), "same\n");
    inserter.set_read_only(false);
    assert!(insert_path_action.is_enabled());
    assert!(insert_folder_action.is_enabled());

    inserter.window.destroy();
    scaler.window.destroy();
    editor.window.destroy();
}

fn click_trailing_dot(dot: &gtk::Label) {
    click_status_indicator(dot, gtk::gdk::BUTTON_PRIMARY);
}

fn click_status_indicator(dot: &gtk::Label, button: u32) {
    let controllers = dot.observe_controllers();
    let gesture = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .find(|gesture| gesture.button() == button)
        .expect("the dot has a click controller");
    let args: [&dyn gtk::glib::value::ToValue; 3] = [&1i32, &0f64, &0f64];
    gesture.emit_by_name::<()>("released", &args);
}

fn mixed_whitespace_scenario(app: &adw::Application, store: &BaselineStore) {
    use gtk::gdk::{Key, ModifierType as Mod};

    let window = AppWindow::with_store(app, store.clone());
    let original = window.active_tab();
    let indicator = original.status.trailing_label().unwrap();
    let menu = original.status.whitespace_popover();
    assert!(menu.has_css_class("based-trim-popover"));
    window.window.present();
    wait_for(|| indicator.is_mapped());
    window.set_editor_text("é \tgo\n");
    window.update_status();
    assert_eq!(indicator.text(), "◪");
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed whitespace")
    );

    let keys = named_key_controller(window.window.upcast_ref(), "based-alt-indicator");
    let press = |key: Key| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &Mod::ALT_MASK]);
    let release =
        |key: Key| keys.emit_by_name::<()>("key-released", &[&key, &0u32, &Mod::ALT_MASK]);
    assert!(!press(Key::Alt_L));
    assert!(!menu.get_visible());
    release(Key::Alt_L);
    click_status_indicator(indicator, gtk::gdk::BUTTON_SECONDARY);
    assert!(!menu.get_visible());

    // One buried action switches the indicator without opening the popover.
    window.set_editor_text("\t é \tgo");
    window.update_status();
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed indentation")
    );
    // Right-click can show even a single buried find, and Alt release keeps
    // this menu open. Escape, outside click, and a second right-click close it.
    let right_click = || click_status_indicator(indicator, gtk::gdk::BUTTON_SECONDARY);
    right_click();
    assert!(menu.get_visible());
    assert!(!indicator.has_tooltip());
    let visible_actions = || {
        widgets(&menu.clone().upcast())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
            .filter(|row| row.get_visible())
            .collect::<Vec<_>>()
    };
    assert_eq!(visible_actions().len(), 2);
    visible_actions()[1].emit_clicked();
    assert!(menu.get_visible());
    assert!(!press(Key::Alt_L));
    release(Key::Alt_L);
    assert!(menu.get_visible());
    assert!(!indicator.has_tooltip());
    assert!(press(Key::Escape));
    assert!(!menu.get_visible());
    assert!(indicator.has_tooltip());
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed indentation")
    );
    right_click();
    right_click();
    assert!(!menu.get_visible());
    right_click();
    let controllers = window.window.observe_controllers();
    let outside = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .find(|gesture| gesture.name().as_deref() == Some("based-whitespace-outside-click"))
        .unwrap();
    outside.emit_by_name::<()>("pressed", &[&1i32, &5f64, &5f64]);
    assert!(!menu.get_visible());
    assert!(indicator.has_tooltip());
    let buffer = &original.editor_buffer;
    buffer.place_cursor(&buffer.start_iter());
    click_trailing_dot(indicator);
    assert_eq!(original.selection_offsets(), Some((0, 2)));
    assert!(!press(Key::Alt_L));
    assert!(!menu.get_visible());
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed whitespace")
    );
    click_trailing_dot(indicator);
    assert_eq!(original.selection_offsets(), Some((3, 5)));
    release(Key::Alt_L);
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed indentation")
    );

    // All four conditions coexist; holding Alt swaps the dot to the
    // next-highest-priority find without opening the popover, while
    // right-click opens the popover listing each applicable action.
    let text = "\t é \tgo\t \n \n";
    window.set_editor_text(text);
    window.set_read_only(true);
    window.update_status();
    buffer.place_cursor(&buffer.iter_at_offset(2));
    assert!(!press(Key::Alt_L));
    assert!(!menu.get_visible());
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed whitespace")
    );
    assert!(!press(Key::Alt_R));
    release(Key::Alt_L);
    assert!(!menu.get_visible());
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed whitespace")
    );
    release(Key::Alt_R);
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed indentation")
    );

    right_click();
    assert!(menu.get_visible());
    assert!(!indicator.has_tooltip());
    let rows: Vec<_> = widgets(&menu.clone().upcast())
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .filter(|row| row.get_visible())
        .collect();
    assert_eq!(
        rows.iter()
            .map(|row| {
                let content = row.child().unwrap();
                let glyph = content
                    .first_child()
                    .unwrap()
                    .downcast::<gtk::Label>()
                    .unwrap();
                let text = glyph
                    .next_sibling()
                    .unwrap()
                    .downcast::<gtk::Label>()
                    .unwrap();
                assert_eq!(text.xalign(), 0.0);
                format!("{} {}", glyph.text(), text.text())
            })
            .collect::<Vec<_>>(),
        [
            "◪ Find mixed indentation",
            "◪ Find mixed whitespace",
            "■ Find non-empty blank line",
            "■ Find trailing whitespace"
        ]
    );
    rows[1].emit_clicked();
    assert!(menu.get_visible());
    assert_eq!(original.selection_offsets(), Some((3, 5)));
    rows[1].emit_clicked();
    assert!(menu.get_visible());
    assert_eq!(original.selection_offsets(), Some((7, 9)));
    assert_eq!(original.current_text(), text);
    assert!(press(Key::Escape));
    assert!(!menu.get_visible());
    assert!(indicator.has_tooltip());
    right_click();
    assert!(menu.get_visible());
    window.new_tab_and_select();
    assert!(!menu.get_visible());
    window.tab_view.set_selected_page(original.page());
    assert!(!menu.get_visible());
    window.window.destroy();
}

fn whitespace_shortcut_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use gtk::gdk::{Key, ModifierType as Mod};

    let window = AppWindow::with_store(app, store.clone());
    let tab = window.active_tab();
    let buffer = tab.editor_buffer.clone();
    let indicator = tab.status.trailing_label().unwrap();
    let keys = named_key_controller(tab.editor_view.upcast_ref(), "based-whitespace-keys");
    let press =
        |key: Key, mods: Mod| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods]);
    let ctrl = Mod::CONTROL_MASK;
    let ctrl_shift = ctrl | Mod::SHIFT_MASK;
    let ctrl_alt = ctrl | Mod::ALT_MASK;
    let ctrl_alt_shift = ctrl_alt | Mod::SHIFT_MASK;

    // Ctrl+Space follows the advertised trailing-whitespace find and wraps;
    // Ctrl+Shift+Space walks back and wraps too. Plain Space is untouched.
    window.set_editor_text("one \ntwo\t\t\n");
    window.update_status();
    assert_eq!(
        tab.status.current_whitespace_find(),
        Some(WhitespaceFind::Trailing)
    );
    buffer.place_cursor(&buffer.start_iter());
    assert!(!press(Key::space, Mod::empty()));
    assert!(buffer.selection_bounds().is_none());
    assert!(press(Key::space, ctrl));
    assert_eq!(tab.selection_offsets(), Some((3, 4)));
    assert!(press(Key::space, ctrl));
    assert_eq!(tab.selection_offsets(), Some((8, 10)));
    assert!(press(Key::space, ctrl));
    assert_eq!(tab.selection_offsets(), Some((3, 4)));
    assert!(press(Key::KP_Space, ctrl));
    assert_eq!(tab.selection_offsets(), Some((8, 10)));
    assert!(press(Key::space, ctrl_shift));
    assert_eq!(tab.selection_offsets(), Some((3, 4)));
    assert!(press(Key::space, ctrl_shift));
    assert_eq!(tab.selection_offsets(), Some((8, 10)));
    assert!(!press(Key::space, Mod::SUPER_MASK));
    assert!(!press(Key::a, ctrl));

    // Holding Alt advertises the secondary find, so Ctrl+Alt+Space and
    // Ctrl+Alt+Shift+Space target it without a separate accelerator.
    window.set_editor_text("go \t x \nend \n");
    window.update_status();
    assert_eq!(
        tab.status.current_whitespace_find(),
        Some(WhitespaceFind::MixedWhitespace)
    );
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find mixed whitespace")
    );
    let alt_keys = named_key_controller(window.window.upcast_ref(), "based-alt-indicator");
    assert!(!alt_keys.emit_by_name::<bool>("key-pressed", &[&Key::Alt_L, &0u32, &Mod::ALT_MASK],));
    assert_eq!(
        tab.status.current_whitespace_find(),
        Some(WhitespaceFind::Trailing)
    );
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("Find trailing whitespace")
    );
    buffer.place_cursor(&buffer.start_iter());
    assert!(press(Key::space, ctrl_alt));
    assert_eq!(tab.selection_offsets(), Some((6, 7)));
    assert!(press(Key::space, ctrl_alt));
    assert_eq!(tab.selection_offsets(), Some((11, 12)));
    assert!(press(Key::space, ctrl_alt_shift));
    assert_eq!(tab.selection_offsets(), Some((6, 7)));
    alt_keys.emit_by_name::<()>("key-released", &[&Key::Alt_L, &0u32, &Mod::ALT_MASK]);
    assert_eq!(
        tab.status.current_whitespace_find(),
        Some(WhitespaceFind::MixedWhitespace)
    );
    buffer.place_cursor(&buffer.start_iter());
    assert!(press(Key::space, ctrl));
    assert_eq!(tab.selection_offsets(), Some((2, 5)));

    // Switching tabs while Alt is already held must immediately apply the held
    // Alt state to the newly active tab's whitespace indicator and clear it on
    // the previous tab.
    let second_tab = window.new_tab_and_select();
    window.set_editor_text("one \n \n");
    window.update_status();
    let second_indicator = second_tab.status.trailing_label().unwrap().clone();
    assert_eq!(
        second_tab.status.current_whitespace_find(),
        Some(WhitespaceFind::Blank)
    );
    window.tab_view.set_selected_page(tab.page());
    assert!(!alt_keys.emit_by_name::<bool>("key-pressed", &[&Key::Alt_L, &0u32, &Mod::ALT_MASK],));
    assert_eq!(
        tab.status.current_whitespace_find(),
        Some(WhitespaceFind::Trailing)
    );
    window.tab_view.set_selected_page(second_tab.page());
    assert_eq!(
        tab.status.current_whitespace_find(),
        Some(WhitespaceFind::MixedWhitespace)
    );
    assert_eq!(
        second_tab.status.current_whitespace_find(),
        Some(WhitespaceFind::Trailing)
    );
    assert_eq!(
        second_indicator.tooltip_text().as_deref(),
        Some("Find trailing whitespace")
    );
    alt_keys.emit_by_name::<()>("key-released", &[&Key::Alt_L, &0u32, &Mod::ALT_MASK]);
    assert_eq!(
        second_tab.status.current_whitespace_find(),
        Some(WhitespaceFind::Blank)
    );
    assert_eq!(
        second_indicator.tooltip_text().as_deref(),
        Some("Find non-empty blank line")
    );
    second_tab.flags.dirty.set(false);
    window.tab_view.set_selected_page(tab.page());
    window.tab_view.close_page(second_tab.page());

    // A clean document consumes the shortcut without changing the text.
    window.set_editor_text("clean\n");
    window.update_status();
    assert_eq!(tab.status.current_whitespace_find(), None);
    assert_eq!(
        indicator.tooltip_text().as_deref(),
        Some("No whitespace issues")
    );
    buffer.place_cursor(&buffer.start_iter());
    assert!(press(Key::space, ctrl));
    assert!(press(Key::space, ctrl_shift));
    assert!(buffer.selection_bounds().is_none());
    assert_eq!(window.current_text(), "clean\n");

    // Read-only documents still navigate; Diff Mode does nothing.
    window.set_editor_text("one \n");
    window.set_read_only(true);
    window.update_status();
    buffer.place_cursor(&buffer.start_iter());
    assert!(press(Key::space, ctrl));
    assert_eq!(tab.selection_offsets(), Some((3, 4)));
    window.set_read_only(false);

    let path = dir.join("whitespace-shortcut-diff.txt");
    std::fs::write(&path, "base \n").unwrap();
    let review = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&review, &path);
    review.create_baseline();
    review.set_editor_text("changed \n");
    review.enter_diff();
    let review_tab = review.active_tab();
    let review_buffer = review_tab.editor_buffer.clone();
    review_buffer.place_cursor(&review_buffer.start_iter());
    let review_keys =
        named_key_controller(review_tab.editor_view.upcast_ref(), "based-whitespace-keys");
    let review_press = |key: Key, mods: Mod| {
        review_keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods])
    };
    assert!(!review_press(Key::space, ctrl));
    assert!(review_buffer.selection_bounds().is_none());
    review.exit_diff();
    review.window.destroy();

    window.window.destroy();
}

fn trailing_whitespace_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    let buffer = window.active_tab().editor_buffer.clone();
    let dot = window.active_tab().status.trailing_label().unwrap().clone();
    let find = window
        .window
        .lookup_action("find-next-trailing-whitespace")
        .unwrap();
    let find_blank = window
        .window
        .lookup_action("find-next-non-empty-blank-line")
        .unwrap();

    // A clean document has a green, inert square and no find action.
    window.set_editor_text("a\nb\n");
    window.update_status();
    assert_eq!(dot.text(), "■");
    assert!(dot.has_css_class("trailing-clean"));
    assert!(!dot.has_css_class("trailing-dirty"));
    assert_eq!(dot.tooltip_text().as_deref(), Some("No whitespace issues"));
    assert!(!find.is_enabled());
    assert!(!find_blank.is_enabled());
    buffer.place_cursor(&buffer.start_iter());
    click_trailing_dot(&dot);
    find.activate(None);
    find_blank.activate(None);
    assert!(buffer.selection_bounds().is_none());

    // A yellow dot enables find. Clicking selects the next run and wraps.
    window.set_editor_text("one \ntwo\t\t\n");
    window.update_status();
    assert!(dot.has_css_class("trailing-dirty"));
    assert!(!dot.has_css_class("trailing-clean"));
    assert_eq!(
        dot.tooltip_text().as_deref(),
        Some("Find trailing whitespace")
    );
    assert!(find.is_enabled());
    assert!(!find_blank.is_enabled());

    buffer.place_cursor(&buffer.start_iter());
    click_trailing_dot(&dot);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!((start.offset(), end.offset()), (3, 4));
    assert_eq!(buffer.text(&start, &end, true).as_str(), " ");

    click_trailing_dot(&dot);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(buffer.text(&start, &end, true).as_str(), "\t\t");

    click_trailing_dot(&dot);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(buffer.text(&start, &end, true).as_str(), " ");

    // Read-only documents keep find available.
    window.set_read_only(true);
    assert!(find.is_enabled());
    buffer.place_cursor(&buffer.start_iter());
    click_trailing_dot(&dot);
    assert!(buffer.selection_bounds().is_some());
    window.set_read_only(false);

    // A non-empty blank line turns the dot red. Clicking it finds blank lines;
    // Alt shows the yellow state and finds trailing whitespace instead.
    window.set_editor_text("one \n \ntwo\n\t\n");
    window.update_status();
    assert!(dot.has_css_class("trailing-blank"));
    assert!(!dot.has_css_class("trailing-dirty"));
    assert!(!dot.has_css_class("trailing-clean"));
    assert_eq!(
        dot.tooltip_text().as_deref(),
        Some("Find non-empty blank line")
    );
    assert!(find.is_enabled());
    assert!(find_blank.is_enabled());

    buffer.place_cursor(&buffer.start_iter());
    click_trailing_dot(&dot);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!((start.offset(), end.offset()), (5, 6));
    assert_eq!(buffer.text(&start, &end, true).as_str(), " ");
    click_trailing_dot(&dot);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!((start.offset(), end.offset()), (11, 12));
    assert_eq!(buffer.text(&start, &end, true).as_str(), "\t");
    click_trailing_dot(&dot);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!((start.offset(), end.offset()), (5, 6));

    let controllers = window.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-alt-indicator"))
        .unwrap();
    let _ = keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Alt_L,
            &0u32,
            &gtk::gdk::ModifierType::ALT_MASK,
        ],
    );
    assert!(dot.has_css_class("trailing-dirty"));
    assert!(!dot.has_css_class("trailing-blank"));
    assert_eq!(
        dot.tooltip_text().as_deref(),
        Some("Find trailing whitespace")
    );
    buffer.place_cursor(&buffer.start_iter());
    click_trailing_dot(&dot);
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!((start.offset(), end.offset()), (3, 4));
    assert_eq!(buffer.text(&start, &end, true).as_str(), " ");

    keys.emit_by_name::<()>(
        "key-released",
        &[
            &gtk::gdk::Key::Alt_L,
            &0u32,
            &gtk::gdk::ModifierType::ALT_MASK,
        ],
    );
    assert!(dot.has_css_class("trailing-blank"));

    // Read-only documents keep the red find available.
    window.set_read_only(true);
    assert!(find.is_enabled());
    assert!(find_blank.is_enabled());
    buffer.place_cursor(&buffer.start_iter());
    click_trailing_dot(&dot);
    assert!(buffer.selection_bounds().is_some());
    window.set_read_only(false);

    // Diff Mode does nothing for either find.
    let path = dir.join("trailing-diff.txt");
    std::fs::write(&path, "base \n").unwrap();
    let review = AppWindow::with_store(app, store.clone());
    let review_buffer = review.active_tab().editor_buffer.clone();
    AppWindow::open_path(&review, &path);
    review.create_baseline();
    review.set_editor_text("changed \n \n");
    review.enter_diff();
    review_buffer.place_cursor(&review_buffer.start_iter());
    let review_find = review
        .window
        .lookup_action("find-next-trailing-whitespace")
        .unwrap();
    let review_blank = review
        .window
        .lookup_action("find-next-non-empty-blank-line")
        .unwrap();
    review_find.activate(None);
    review_blank.activate(None);
    assert!(review_buffer.selection_bounds().is_none());
    review.exit_diff();
    review.window.destroy();

    window.window.destroy();
}

fn indentation_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    window
        .apply_behavior(Behavior {
            spaces_per_indent: 1,
            ..Behavior::default()
        })
        .unwrap();
    let increase = window
        .window
        .lookup_action("indent-increase-include-empty")
        .unwrap();
    let decrease = window
        .window
        .lookup_action("indent-decrease-no-flattening")
        .unwrap();
    let double = window.window.lookup_action("indent-double").unwrap();
    let halve = window.window.lookup_action("indent-halve").unwrap();
    let all = [&increase, &decrease, &double, &halve];

    // Increase touches every target line, including the empty line after a
    // terminating break.
    window.set_editor_text("a\n  b\n");
    increase.activate(None);
    assert_eq!(window.current_text(), " a\n   b\n ");
    undo_editor(&window);
    assert_eq!(window.current_text(), "a\n  b\n");

    // A multi-line operation is one undo step.
    window.set_editor_text("a\n b\nc");
    increase.activate(None);
    assert_eq!(window.current_text(), " a\n  b\n c");
    undo_editor(&window);
    assert_eq!(window.current_text(), "a\n b\nc");

    // Decrease ignores the terminating line.
    window.set_editor_text(" a\n b\n");
    decrease.activate(None);
    assert_eq!(window.current_text(), "a\nb\n");
    undo_editor(&window);
    assert_eq!(window.current_text(), " a\n b\n");

    // A deliberate middle empty line still blocks it.
    window.set_editor_text(" a\n\n b\n");
    decrease.activate(None);
    assert_eq!(window.current_text(), " a\n\n b\n");

    // An unindented non-empty line blocks it too.
    window.set_editor_text("a\n b\n");
    decrease.activate(None);
    assert_eq!(window.current_text(), "a\n b\n");

    // Empty lines indented by Increase can then be decreased normally.
    window.set_editor_text("a\n\nb");
    increase.activate(None);
    assert_eq!(window.current_text(), " a\n \n b");
    decrease.activate(None);
    assert_eq!(window.current_text(), "a\n\nb");

    // Double and Halve keep their warnings and leave the text unchanged.
    window.set_editor_text("a\nb\n");
    double.activate(None);
    assert_eq!(window.current_text(), "a\nb\n");
    assert_toast(&window, ToastKind::Warning, "No indentation to double");
    window.set_editor_text(" odd\n");
    halve.activate(None);
    assert_eq!(window.current_text(), " odd\n");
    assert_toast(
        &window,
        ToastKind::Warning,
        "Cannot halve indentation: line 1 has an odd number of leading spaces",
    );

    // Read-only disables all four operations.
    window.set_editor_text("  a\n  b\n");
    window.set_read_only(true);
    for action in &all {
        assert!(!action.is_enabled());
    }
    increase.activate(None);
    double.activate(None);
    assert_eq!(window.current_text(), "  a\n  b\n");
    window.set_read_only(false);
    for action in &all {
        assert!(action.is_enabled());
    }

    // Diff Mode does nothing.
    let path = dir.join("indent-diff.txt");
    std::fs::write(&path, "base\n").unwrap();
    let review = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&review, &path);
    review.create_baseline();
    review.set_editor_text("  changed\n");
    review.enter_diff();
    let before = review.current_text();
    review
        .window
        .lookup_action("indent-double")
        .unwrap()
        .activate(None);
    assert_eq!(review.current_text(), before);
    review.exit_diff();
    review.window.destroy();

    window.window.destroy();
}

fn file_actions_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    // Rename, move to a folder, and the baseline following the file.
    let renamer = AppWindow::with_store(app, store.clone());
    let before = dir.join("before.md");
    std::fs::write(&before, "alpha\n").unwrap();
    AppWindow::open_path(&renamer, &before);
    renamer.create_baseline();
    let before_canonical = renamer
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    assert!(renamer.store.has_for_canonical(&before_canonical));

    renamer.rename_file("after.md");
    let after = before_canonical.with_file_name("after.md");
    assert_eq!(
        renamer.active_tab().doc.borrow().path(),
        Some(after.as_path())
    );
    assert!(!renamer.store.has_for_canonical(&before_canonical));
    assert!(renamer.store.has_for_canonical(&after));
    assert_eq!(renamer.diff_button.label().as_deref(), Some(REVIEW_LABEL));

    let sub = after.parent().unwrap().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    renamer.rename_file("sub/");
    let moved = sub.join("after.md");
    assert_eq!(
        renamer.active_tab().doc.borrow().path(),
        Some(moved.as_path())
    );
    assert!(moved.exists() && !after.exists());
    assert!(!renamer.store.has_for_canonical(&after));
    assert_eq!(
        renamer.store.read_for_canonical(&moved).unwrap().as_deref(),
        Some("alpha\n")
    );

    // A refused rename changes nothing.
    renamer.rename_file("nope/x.md");
    assert_eq!(
        renamer.active_tab().doc.borrow().path(),
        Some(moved.as_path())
    );

    // Link round trip: the dialog's target, then an orphan moved onto a
    // document that has no baseline.
    let linker = AppWindow::with_store(app, store.clone());
    let fresh = dir.join("fresh.md");
    std::fs::write(&fresh, "fresh\n").unwrap();
    AppWindow::open_path(&linker, &fresh);
    let fresh_canonical = linker
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    let Some(super::CurrentDocument::File(target)) = linker.current_document() else {
        panic!("expected file current document");
    };
    assert_eq!(target.path, fresh_canonical);
    assert_eq!(target.text, "fresh\n");
    assert_eq!(linker.diff_button.label().as_deref(), Some(CREATE_LABEL));

    let orphan = Path::new("/based-test-gone/orphan.md");
    linker
        .store
        .write_for_canonical(orphan, "orphan base\n")
        .unwrap();
    let orphan_baseline = linker.store.baseline_path_for_canonical(orphan);
    linker
        .store
        .link(&orphan_baseline, &fresh_canonical, LinkMode::Move)
        .unwrap();
    linker.update_diff_button();
    assert_eq!(linker.diff_button.label().as_deref(), Some(REVIEW_LABEL));
    assert!(!orphan_baseline.exists());
    assert!(matches!(
        linker.current_document(),
        Some(super::CurrentDocument::File(_))
    ));

    // Save As carry-over: copy the baseline of the moved file.
    let copier = AppWindow::with_store(app, store.clone());
    let copy_path = dir.join("copy.md");
    std::fs::write(&copy_path, "alpha\n").unwrap();
    AppWindow::open_path(&copier, &copy_path);
    let copy_canonical = copier
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    copier.copy_baseline_from(&moved);
    assert_eq!(
        copier
            .store
            .read_for_canonical(&copy_canonical)
            .unwrap()
            .as_deref(),
        Some("alpha\n")
    );
    assert!(copier.store.has_for_canonical(&moved));
    assert_eq!(copier.diff_button.label().as_deref(), Some(REVIEW_LABEL));

    copier.window.destroy();
    linker.window.destroy();
    renamer.window.destroy();
}

fn duplicate_open_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let shared = dir.join("duplicate-shared.txt");
    std::fs::write(&shared, "shared\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    AppWindow::open_path(&window, &shared);
    let canonical = shared.canonicalize().unwrap();
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(canonical.as_path())
    );
    let tab1 = window.active_tab();

    // Opening the same file from a second tab focuses Tab 1 without creating a 3rd tab.
    window.new_tab_and_select();
    window.set_editor_text("draft\n");
    assert_eq!(window.tab_view.n_pages(), 2);
    AppWindow::finish_open_dialog(&window, Some(shared.clone()));
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_eq!(window.active_tab().id, tab1.id);

    // `win.reload` (Ctrl+R) reloads changed disk text and reports identical text.
    let reload = window.lookup_simple_action("reload").unwrap();
    assert!(reload.is_enabled());
    std::fs::write(&shared, "reloaded via action\n").unwrap();
    reload.activate(None);
    assert_eq!(window.current_text(), "reloaded via action\n");
    assert!(!window.active_tab().flags.dirty.get());
    reload.activate(None);
    assert_toast(
        &window,
        ToastKind::Info,
        "Document is identical with its file on disk",
    );

    // Re-opening the active tab's own path is a reload, not a duplicate.
    std::fs::write(&shared, "changed on disk\n").unwrap();
    assert_eq!(window.current_text(), "reloaded via action\n");
    AppWindow::finish_open_dialog(&window, Some(shared.clone()));
    assert_eq!(window.current_text(), "changed on disk\n");
    assert!(!window.active_tab().flags.dirty.get());

    // Identical content is left untouched, preserving cursor, scroll and undo history.
    let before_text = window.current_text();
    AppWindow::finish_open_dialog(&window, Some(shared.clone()));
    assert_eq!(window.current_text(), before_text);
    assert_toast(
        &window,
        ToastKind::Info,
        "Document is identical with its file on disk",
    );

    // A changed mtime with identical text is acknowledged without replacing the buffer.
    window.active_tab().doc.borrow_mut().set_last_mtime(None);
    assert!(window.active_tab().doc.borrow().disk_timestamp_changed());
    AppWindow::finish_open_dialog(&window, Some(shared.clone()));
    assert_eq!(window.current_text(), before_text);
    assert!(!window.active_tab().doc.borrow().disk_timestamp_changed());

    // Unsaved edits require confirmation. Cancel keeps them.
    {
        let tab = window.active_tab();
        tab.editor_buffer
            .place_cursor(&tab.editor_buffer.end_iter());
        tab.editor_buffer.insert_at_cursor("dirty");
    }
    assert!(window.active_tab().flags.dirty.get());
    AppWindow::finish_open_dialog(&window, Some(shared.clone()));
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(dialog.heading().as_deref(), Some("Reload from disk?"));
    dialog.close();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(window.current_text(), "changed on disk\ndirty");
    assert!(window.active_tab().flags.dirty.get());

    // Confirming reloads the saved disk text and clears the dirty state.
    AppWindow::finish_open_dialog(&window, Some(shared.clone()));
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    find_response_button(dialog.upcast_ref(), "Reload from Disk")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(window.current_text(), "changed on disk\n");
    assert!(!window.active_tab().flags.dirty.get());
    assert_eq!(window.active_tab().editor_buffer.cursor_position(), 0);

    // Rename or Move updates the path that duplicate detection follows.
    window.rename_file("duplicate-renamed.txt");
    let renamed = dir.join("duplicate-renamed.txt").canonicalize().unwrap();
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(renamed.as_path())
    );
    window.select_relative_tab(1);
    AppWindow::finish_open_dialog(&window, Some(renamed.clone()));
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_eq!(window.active_tab().id, tab1.id);

    window.window.destroy();
}

fn save_as_duplicate_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let owned = dir.join("save-as-owned.txt");
    std::fs::write(&owned, "owner\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    AppWindow::open_path(&window, &owned);
    let tab1 = window.active_tab();
    assert!(tab1.doc.borrow().path().is_some());

    // Open a second untitled tab and try Save As onto Tab 1's path.
    window.new_tab_and_select();
    window.set_editor_text("draft\n");

    let expect_refused = |window: &Rc<AppWindow>| {
        wait_for(|| {
            window
                .window
                .visible_dialog()
                .is_some_and(|dialog| dialog.is_mapped())
        });
        let dialog = window
            .window
            .visible_dialog()
            .unwrap()
            .downcast::<adw::AlertDialog>()
            .unwrap();
        assert_eq!(dialog.heading().as_deref(), Some("Could not save"));
        assert_eq!(
            dialog.body().as_str(),
            "That file is already open in another tab."
        );
        dialog.close();
        wait_for(|| window.window.visible_dialog().is_none());
    };

    window.save_as_path(&owned, None);
    expect_refused(&window);
    assert!(window.active_tab().doc.borrow().path().is_none());
    assert_eq!(window.current_text(), "draft\n");
    assert_eq!(std::fs::read_to_string(&owned).unwrap(), "owner\n");

    // A symlink resolves to the same canonical target.
    let link = dir.join("save-as-owned-link.txt");
    std::os::unix::fs::symlink(&owned, &link).unwrap();
    window.save_as_path(&link, None);
    expect_refused(&window);
    assert!(window.active_tab().doc.borrow().path().is_none());

    // A path with no other owner saves normally.
    let fresh = dir.join("save-as-fresh.txt");
    window.last_toast.borrow_mut().take();
    window.save_as_path(&fresh, None);
    let canonical = fresh.canonicalize().unwrap();
    assert_eq!(
        window.active_tab().doc.borrow().path(),
        Some(canonical.as_path())
    );
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "draft\n");
    assert!(window.last_toast.borrow().is_none());

    window.window.destroy();
}

fn inline_inspection_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use gtk::gdk::{Key, ModifierType};

    let path = dir.join("inline-inspection.txt");
    let old = "The quick brown fox jumps.\r\n";
    let live = "The fast brown fox sleeps.\n";
    std::fs::write(&path, old).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    let canonical = window
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    window.set_editor_text(live);
    window.persist(None).unwrap();
    window.window.present();
    let controllers = window.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-diff-keys"))
        .unwrap();
    let press =
        |key: Key| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &ModifierType::empty()]);
    window.enter_diff();
    assert!(press(Key::Down));
    assert!(press(Key::Return));
    assert_eq!(
        window.diff().accept_button.label().as_deref(),
        Some("Accept")
    );
    let selected_tag = window
        .diff()
        .active_left_view()
        .buffer()
        .tag_table()
        .lookup("based-inline-selected")
        .unwrap();
    assert_eq!(selected_tag.underline(), gtk::pango::Underline::None);
    for view in [
        window.diff().active_left_view(),
        window.diff().active_right_view(),
    ] {
        let buffer = view.buffer();
        // The hunk is already isolated: unchanged context needs no background.
        assert!(buffer.start_iter().tags().is_empty());
        for name in ["based-hunk", "based-focus"] {
            let tag = buffer.tag_table().lookup(name).unwrap();
            for offset in 0..buffer.char_count() {
                assert!(!buffer.iter_at_offset(offset).has_tag(&tag));
            }
        }
    }
    let buffer = window.diff().active_left_view().buffer();
    let pending = buffer.tag_table().lookup("based-inline-normal").unwrap();
    assert!(buffer.iter_at_offset(19).has_tag(&pending));
    assert_eq!(
        pending.property::<Option<gtk::gdk::RGBA>>("background-rgba"),
        Some(theme::rgba(
            theme::current().palette.focused_hunk.background
        ))
    );
    assert_eq!(pending.underline(), gtk::pango::Underline::None);
    assert!(!pending.property::<bool>("underline-set"));
    assert_eq!(
        pending.property::<Option<gtk::gdk::RGBA>>("foreground-rgba"),
        Some(theme::rgba(
            theme::current().palette.focused_hunk.foreground
        ))
    );
    assert!(!pending.property::<bool>("weight-set"));
    assert_eq!(
        selected_tag.property::<Option<gtk::gdk::RGBA>>("background-rgba"),
        Some(theme::rgba(
            theme::current().palette.focused_word.background
        ))
    );
    // The persistent full-diff views retain whole-hunk highlighting.
    let full = window.diff().left_view.buffer();
    let hunk_tag = full.tag_table().lookup("based-hunk").unwrap();
    assert!(full.start_iter().has_tag(&hunk_tag));
    let word_tag = full.tag_table().lookup("based-word").unwrap();
    assert_eq!(
        word_tag.property::<Option<gtk::gdk::RGBA>>("background-rgba"),
        Some(theme::rgba(theme::current().palette.word.background))
    );
    assert!(
        window
            .diff()
            .active_left_view()
            .buffer()
            .iter_at_offset(4)
            .has_tag(&selected_tag)
    );
    assert!(
        !window
            .diff()
            .active_left_view()
            .buffer()
            .iter_at_offset(19)
            .has_tag(&selected_tag)
    );
    assert!(press(Key::Down));
    assert!(
        !window
            .diff()
            .active_left_view()
            .buffer()
            .iter_at_offset(4)
            .has_tag(&selected_tag)
    );
    assert!(
        window
            .diff()
            .active_left_view()
            .buffer()
            .iter_at_offset(19)
            .has_tag(&selected_tag)
    );
    assert!(press(Key::Right));
    let accepted = "The quick brown fox sleeps.\r\n";
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .baseline(),
        accepted
    );
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .selected_inline()
            .unwrap()
            .kind,
        ChangeKind::Ending
    );
    assert_eq!(
        store.read_for_canonical(&canonical).unwrap().as_deref(),
        Some(old)
    );
    assert_eq!(
        window.diff().exit_button.label().as_deref(),
        Some("Confirm (1 change)")
    );
    assert!(press(Key::Left));
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .inline_focus(),
        Some(1)
    );
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .baseline(),
        old
    );
    assert!(press(Key::Right));

    // Failed Confirm preserves the inline selection and its undo history.
    let baseline = store.baseline_path_for_canonical(&canonical);
    let backup = baseline.with_extension("backup");
    std::fs::rename(&baseline, &backup).unwrap();
    std::fs::create_dir(&baseline).unwrap();
    window.diff().exit_button.emit_clicked();
    assert!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .selected_inline()
            .unwrap()
            .kind,
        ChangeKind::Ending
    );
    assert!(window.diff().undo_button.is_sensitive());
    window.window.visible_dialog().unwrap().close();
    wait_for(|| window.window.visible_dialog().is_none());
    std::fs::remove_dir(&baseline).unwrap();
    std::fs::rename(&backup, &baseline).unwrap();

    window.diff().exit_button.emit_clicked();
    assert!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Back"));
    assert_eq!(
        store.read_for_canonical(&canonical).unwrap().as_deref(),
        Some(accepted)
    );
    assert!(!window.diff().undo_button.is_sensitive());
    assert!(press(Key::Right));
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .baseline(),
        "The quick brown fox sleeps.\n"
    );
    assert!(press(Key::Escape));
    assert_eq!(
        window.diff().accept_button.label().as_deref(),
        Some("Accept")
    );
    assert!(press(Key::Return));
    assert!(press(Key::Right));
    assert!(
        !window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .baseline(),
        live
    );
    assert!(window.diff().exit_button.has_css_class("success"));
    assert_eq!(
        window.diff().exit_button.label().as_deref(),
        Some("Confirm (2 changes)")
    );
    window.diff().exit_button.emit_clicked();
    assert!(!window.diff_active());
    assert_eq!(
        store.read_for_canonical(&canonical).unwrap().as_deref(),
        Some(live)
    );
    // A zero-width side gets a caret overlay at the exact boundary; no
    // neighbouring character is tagged as if it were part of the edit.
    let insertion = "The fast brown fox quietly sleeps.\n";
    window.set_editor_text(insertion);
    window.enter_diff();
    window.focus_relative(1);
    window.diff().inspect_button.emit_clicked();
    assert_eq!(window.diff().inspection_caret(true), (true, Some(19)));
    assert!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .selected_inline()
            .unwrap()
            .old
            .is_empty()
    );
    window.accept_focused();
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .baseline(),
        insertion
    );
    window.undo_accept();
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .baseline(),
        live
    );
    window.window.destroy();

    // Navigation within one wrapped paragraph must reveal the selected words,
    // not repeatedly reset the excerpt to its top.
    let path = dir.join("wrapped-inline.txt");
    let old = format!("before {}oldend\n", "same ".repeat(1500));
    let live = format!("after {}newend\n", "same ".repeat(1500));
    std::fs::write(&path, &old).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text(&live);
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    window.diff().inspect_button.emit_clicked();
    wait_for(|| window.diff().panes_ready());
    let diff = window.diff();
    let view = diff.active_left_view();
    assert_eq!(view.vadjustment().unwrap().value(), 0.0);
    window.focus_relative(1);
    wait_for(|| window.diff().panes_ready());
    let offset = live.find("newend").unwrap() as i32;
    let location = view.iter_location(&view.buffer().iter_at_offset(offset));
    let visible = view.visible_rect();
    assert!(view.vadjustment().unwrap().value() > 0.0);
    assert!(location.y() >= visible.y() && location.y() < visible.y() + visible.height());
    window.accept_focused();
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .baseline(),
        old.replace("oldend", "newend")
    );
    window.undo_accept();
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .baseline(),
        old
    );
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .inline_focus(),
        Some(1)
    );
    window.window.destroy();
}

fn whitespace_highlight_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("whitespace-highlight.txt");
    let old = "- Font size and per-window zoom (Ctrl+scroll, Ctrl+plus/minus), with the default size in the config file.\n";
    let live = "- Per-window zoom (Ctrl+scroll, Ctrl+plus/minus) relative to the persisted application-wide font size, with a reset-to-default action.\n";
    std::fs::write(&path, old).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text(live);
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    window.diff().inspect_button.emit_clicked();
    wait_for(|| window.diff().inspection_active() && window.diff().panes_ready());
    window.focus_relative(1);

    let assert_tight = |window: &AppWindow| {
        let buffer = window.diff().active_left_view().buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
        let relative = text.find("relative").unwrap() as i32;
        let after_to = relative + "relative to".len() as i32;
        let selected = buffer.tag_table().lookup("based-inline-selected").unwrap();
        let normal = buffer.tag_table().lookup("based-inline-normal").unwrap();
        for tag in [&selected, &normal] {
            assert!(buffer.iter_at_offset(relative).has_tag(tag));
            assert!(!buffer.iter_at_offset(relative - 1).has_tag(tag));
            assert!(!buffer.iter_at_offset(after_to).has_tag(tag));
        }
    };
    assert_tight(&window);

    // Accepting the first change re-diffs the line and must not make the
    // selected successor absorb either boundary space.
    window.focus_relative(-1);
    window.accept_focused();
    assert_tight(&window);
    window.window.destroy();
}

fn inspection_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use gtk::gdk::{Key, ModifierType};

    let path = dir.join("inspection.txt");
    let old = format!("text {}\n", "α".repeat(4_200));
    let new = format!("text {}\n", "β".repeat(6_500));
    let added = "added first\n\nadded last\n";
    let removed = "removed first\n\nremoved at EOF";
    let baseline = format!("header\n{old}anchor one\nanchor two\n{removed}");
    let live = format!("header\n{new}anchor one\n{added}anchor two\n");
    let first_accepted = format!("header\n{new}anchor one\nanchor two\n{removed}");
    std::fs::write(&path, &baseline).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    let canonical = window
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    window.set_editor_text(&live);
    window.persist(None).unwrap();
    window.window.present();

    let controllers = window.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-diff-keys"))
        .unwrap();
    let press =
        |key: Key| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &ModifierType::empty()]);
    let pane = |view: &sourceview5::View| {
        let buffer = view.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), true)
    };
    let assert_panes = |left: &str, right: &str, wrap| {
        // Blank lines inside a hunk carry the display-only pilcrow. Compare
        // the document text and leave marker-specific assertions to the
        // dedicated blank-marker scenario.
        assert_eq!(
            pane(window.diff().active_left_view()).replace('\u{b6}', ""),
            left
        );
        assert_eq!(
            pane(window.diff().active_right_view()).replace('\u{b6}', ""),
            right
        );
        assert_eq!(window.diff().active_left_view().wrap_mode(), wrap);
        assert_eq!(window.diff().active_right_view().wrap_mode(), wrap);
    };
    let assert_baseline = |text: &str| {
        assert_eq!(
            store.read_for_canonical(&canonical).unwrap().as_deref(),
            Some(text)
        );
    };
    let assert_selected_block = |view: &sourceview5::View| {
        let buffer = view.buffer();
        let selected = buffer.tag_table().lookup("based-inline-selected").unwrap();
        for offset in 0..buffer.char_count() {
            assert!(buffer.iter_at_offset(offset).has_tag(&selected));
        }
    };
    let wrapped = gtk::WrapMode::WordChar;
    let full = gtk::WrapMode::None;

    window.enter_diff();
    assert_eq!(
        window.diff().header_texts().0,
        crate::ui::display_path(&canonical, &gtk::glib::home_dir())
    );
    // Not under $HOME and not ellipsized, so no redundant path tooltip.
    assert_eq!(window.diff().document_path_tooltip(), None);
    let (left_time, right_time) = window.diff().header_times();
    assert_timestamp(&left_time);
    assert_timestamp(&right_time);
    assert_eq!(
        window.diff().header_tooltips(),
        (
            Some("Last saved".to_string()),
            Some("Last saved".to_string())
        )
    );
    assert!(!window.diff().inspect_button.is_sensitive());
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Close"));
    // The toolbar is immediately followed by the panes, with no information
    // row (including hidden/reserved labels) between them.
    let toolbar = window.diff().root.first_child().unwrap();
    assert!(toolbar.has_css_class("diff-toolbar"));
    let panes = toolbar.next_sibling().unwrap();
    assert!(!panes.is::<gtk::Popover>());
    assert!(panes.next_sibling().is_none_or(|w| w.is::<gtk::Popover>()));
    assert_eq!(
        window.diff().inspect_button.tooltip_text().as_deref(),
        Some("Inspect hunk (Enter)")
    );
    assert_eq!(
        window.diff().accept_button.tooltip_text().as_deref(),
        Some("Accept hunk (Right)")
    );
    assert_eq!(
        window.diff().undo_button.tooltip_text().as_deref(),
        Some("Undo last accept (Left)")
    );
    assert!(window.diff().exit_button.tooltip_text().is_none());
    assert!(!press(Key::Return));
    assert!(press(Key::Down));
    assert!(window.diff().inspect_button.is_sensitive());
    window.diff().inspect_button.emit_clicked();
    wait_for(|| window.diff().inspection_active() && window.diff().panes_ready());
    assert_panes(&new, &old, wrapped);
    // Full-diff blank lines inside a hunk carry the display-only pilcrow.
    let left = pane(&window.diff().left_view).replace('\u{b6}', "");
    let right = pane(&window.diff().right_view).replace('\u{b6}', "");
    assert_eq!(left, live);
    assert_eq!(right, baseline);
    assert!(!window.diff().active_left_view().is_editable());
    assert!(!window.diff().active_right_view().is_editable());
    assert!(!window.diff().inspect_button.is_visible());
    assert!(!window.diff().accept_all_button.is_visible());
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Back"));
    assert_eq!(
        window.diff().exit_button.tooltip_text().as_deref(),
        Some("Return to full view (Enter)")
    );
    assert_eq!(
        window.diff().inspect_button.next_sibling().as_ref(),
        Some(window.diff().accept_button.upcast_ref::<gtk::Widget>())
    );
    assert_eq!(
        window.diff().accept_button.label().as_deref(),
        Some("Accept")
    );
    assert_eq!(
        toolbar.last_child().as_ref(),
        Some(window.diff().exit_button.upcast_ref::<gtk::Widget>())
    );
    assert_eq!(
        window.diff().previous_button.tooltip_text().as_deref(),
        Some("Previous change (Up)")
    );
    assert_eq!(
        window.diff().next_button.tooltip_text().as_deref(),
        Some("Next change (Down)")
    );
    assert_eq!(
        window.diff().accept_button.tooltip_text().as_deref(),
        Some("Accept change (Right)")
    );
    let initial_focus = window
        .active_tab()
        .diff_state
        .borrow()
        .as_ref()
        .unwrap()
        .focus();
    window.diff().exit_button.emit_clicked();
    assert!(window.diff_active());
    assert_panes(&live, &baseline, full);
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .focus(),
        initial_focus
    );
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Close"));
    assert!(window.diff().exit_button.tooltip_text().is_none());
    assert_baseline(&baseline);
    assert!(press(Key::Return));
    assert_panes(&new, &old, wrapped);

    // Both excerpts overflow after wrapping. Wait for the existing scroll
    // placement callback to settle before checking pane independence.
    let left = window.diff().active_left_view().vadjustment().unwrap();
    let right = window.diff().active_right_view().vadjustment().unwrap();
    let frames = Rc::new(std::cell::Cell::new(0));
    let ticks = frames.clone();
    window.diff().root.add_tick_callback(move |_, _| {
        ticks.set(ticks.get() + 1);
        if ticks.get() == 4 {
            gtk::glib::ControlFlow::Break
        } else {
            gtk::glib::ControlFlow::Continue
        }
    });
    wait_for(|| frames.get() >= 4);
    assert!(left.upper() > left.page_size());
    assert!(right.upper() > right.page_size());
    left.set_value(48.0);
    assert!(left.value() > 0.0);
    assert_eq!(right.value(), 0.0);

    assert!(press(Key::Right));
    assert_panes(added, "", wrapped);
    assert_selected_block(window.diff().active_left_view());
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .selected_inline()
            .unwrap()
            .kind,
        ChangeKind::Block
    );
    assert_eq!(pane(&window.diff().left_view).replace('\u{b6}', ""), live);
    assert_eq!(
        pane(&window.diff().right_view).replace('\u{b6}', ""),
        first_accepted
    );
    assert_eq!(window.diff().header_texts().1, "Baseline");
    assert_baseline(&baseline);

    assert!(press(Key::Down));
    assert_panes("", removed, wrapped);
    assert_selected_block(window.diff().active_right_view());
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .selected_inline()
            .unwrap()
            .kind,
        ChangeKind::Block
    );
    assert_eq!(
        window.diff().header_texts().0,
        crate::ui::display_path(&canonical, &gtk::glib::home_dir())
    );
    // Not under $HOME and not ellipsized, so no redundant path tooltip.
    assert_eq!(window.diff().document_path_tooltip(), None);
    assert!(press(Key::Up));
    assert_panes(added, "", wrapped);

    let focus = window
        .active_tab()
        .diff_state
        .borrow()
        .as_ref()
        .unwrap()
        .focus();
    let selected = window
        .active_tab()
        .diff_state
        .borrow()
        .as_ref()
        .unwrap()
        .selected_inline()
        .cloned();
    assert_eq!(
        window.diff().exit_button.label().as_deref(),
        Some("Confirm (1 change)")
    );
    assert!(press(Key::Escape));
    assert_panes(&live, &first_accepted, full);
    assert_eq!(
        window.diff().exit_button.label().as_deref(),
        Some("Confirm (1 change)")
    );
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .focus(),
        focus
    );
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .accepted_hunks(),
        1
    );
    assert_baseline(&baseline);
    assert!(window.diff().undo_button.is_sensitive());
    assert!(window.diff().accept_all_button.is_visible());
    assert!(press(Key::KP_Enter));
    assert_panes(added, "", wrapped);
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .selected_inline(),
        selected.as_ref()
    );
    assert!(press(Key::Left));
    assert_panes(&new, &old, wrapped);
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Back"));
    assert!(press(Key::Return));
    assert_panes(&live, &baseline, full);
    window.diff().inspect_button.emit_clicked();
    assert!(press(Key::Escape));
    assert_panes(&live, &baseline, full);

    assert!(press(Key::Return));
    window.diff().accept_button.emit_clicked();

    window.active_tab().flags.dirty.set(true);
    window.diff().exit_button.emit_clicked();
    assert!(!press(Key::Return));
    assert!(!press(Key::Escape));
    window.window.visible_dialog().unwrap().close();
    wait_for(|| window.window.visible_dialog().is_none());
    window.active_tab().flags.dirty.set(false);
    assert_panes(added, "", wrapped);
    assert_baseline(&baseline);

    // A partial Confirm checkpoints the baseline without leaving inspection.
    assert_eq!(
        window.diff().exit_button.tooltip_text().as_deref(),
        Some("Update baseline")
    );
    window.diff().exit_button.emit_clicked();
    assert_panes(added, "", wrapped);
    assert!(!window.diff().undo_button.is_sensitive());
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Back"));
    assert_eq!(
        window.diff().exit_button.tooltip_text().as_deref(),
        Some("Return to full view (Enter)")
    );
    assert_baseline(&first_accepted);
    window.diff().exit_button.emit_clicked();
    assert!(window.diff_active());
    assert_panes(&live, &first_accepted, full);
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Close"));
    assert!(press(Key::Return));
    assert_panes(added, "", wrapped);
    window.diff().accept_button.emit_clicked();
    assert_panes("", removed, wrapped);
    assert_eq!(
        window.diff().exit_button.label().as_deref(),
        Some("Confirm (1 change)")
    );
    window.diff().accept_button.emit_clicked();
    assert_panes(&live, &live, full);
    assert!(window.diff().exit_button.has_css_class("success"));
    assert_eq!(
        window.diff().exit_button.tooltip_text().as_deref(),
        Some("Sync baseline")
    );
    assert!(!window.diff().inspect_button.is_sensitive());

    // Undoing the final accept restores a selection in the full diff.
    assert!(press(Key::Left));
    assert_eq!(window.diff().left_view.wrap_mode(), full);
    assert!(window.diff().inspect_button.is_sensitive());
    assert!(press(Key::Return));
    assert_panes("", removed, wrapped);
    assert_selected_block(window.diff().active_right_view());
    assert!(press(Key::Escape));
    window.diff().accept_all_button.emit_clicked();
    window.diff().exit_button.emit_clicked();
    assert!(!window.diff_active());
    assert_baseline(&live);
    window.window.destroy();
}

fn partial_confirm_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("partial-confirm.txt");
    std::fs::write(&path, "a\nb\nc\nd\ne\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    let canonical = window
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    window.set_editor_text("A\nb\nC\nd\nE\n");
    window.active_tab().flags.dirty.set(true);
    window.persist(None).unwrap();
    window.enter_diff();
    let save_as = window.window.lookup_action("save-as").unwrap();
    let rename = window.window.lookup_action("rename").unwrap();
    let goto_line = window.window.lookup_action("goto-line").unwrap();
    assert!(!save_as.is_enabled());
    assert!(!rename.is_enabled());
    assert!(!goto_line.is_enabled());
    window.focus_relative(1);
    window.accept_focused();
    assert_eq!(window.active_tab().page().title(), "▲  partial-confirm.txt");
    let focus = window
        .active_tab()
        .diff_state
        .borrow()
        .as_ref()
        .unwrap()
        .focus();
    let left = window.diff().left_view.vadjustment().unwrap();
    let right = window.diff().right_view.vadjustment().unwrap();
    let left_scroll = left.value();
    let right_scroll = right.value();

    // Cancelling the save-first prompt must not reset pending accepts.
    window.active_tab().flags.dirty.set(true);
    window.diff().exit_button.emit_clicked();
    window.window.visible_dialog().unwrap().close();
    wait_for(|| window.window.visible_dialog().is_none());
    assert!(window.diff_active());
    assert!(window.has_accepted_diff());
    assert!(window.diff().undo_button.is_sensitive());
    window.active_tab().flags.dirty.set(false);

    // A failed baseline write must also preserve the session for retry.
    let baseline = store.baseline_path_for_canonical(&canonical);
    let backup = baseline.with_extension("backup");
    std::fs::rename(&baseline, &backup).unwrap();
    std::fs::create_dir(&baseline).unwrap();
    window.diff().exit_button.emit_clicked();
    assert!(window.diff_active());
    assert!(window.has_accepted_diff());
    assert!(window.diff().undo_button.is_sensitive());
    assert_eq!(window.diff().header_texts().1, "Baseline");
    assert_eq!(
        window.diff().exit_button.label().as_deref(),
        Some("Confirm (1 change)")
    );
    window.window.visible_dialog().unwrap().close();
    wait_for(|| window.window.visible_dialog().is_none());
    std::fs::remove_dir(&baseline).unwrap();
    std::fs::rename(&backup, &baseline).unwrap();

    window.diff().exit_button.emit_clicked();
    assert!(window.diff_active());
    assert_eq!(window.active_tab().page().title(), "⇄  partial-confirm.txt");
    assert_eq!(window.diff().header_texts().1, "Baseline");
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Close"));
    assert!(!window.diff().exit_button.has_css_class("success"));
    assert!(!window.diff().undo_button.is_sensitive());
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .focus(),
        focus
    );
    assert_eq!(left.value(), left_scroll);
    assert_eq!(right.value(), right_scroll);
    assert_eq!(
        store.read_for_canonical(&canonical).unwrap().as_deref(),
        Some("A\nb\nc\nd\ne\n")
    );
    window.undo_accept();
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .accepted_hunks(),
        0
    );

    // Close preserves the checkpoint without accepting the remaining hunks.
    window.diff().exit_button.emit_clicked();
    assert!(!window.diff_active());
    assert!(save_as.is_enabled());
    assert!(rename.is_enabled());
    assert!(goto_line.is_enabled());
    window.enter_diff();
    window.focus_relative(1);
    window.accept_focused();
    window.diff().exit_button.emit_clicked();
    assert!(window.diff_active());
    assert_eq!(
        store.read_for_canonical(&canonical).unwrap().as_deref(),
        Some("A\nb\nC\nd\ne\n")
    );
    window.accept_focused();
    assert!(window.diff().exit_button.has_css_class("success"));
    window.diff().exit_button.emit_clicked();
    assert!(!window.diff_active());
    assert_eq!(window.active_tab().page().title(), "partial-confirm.txt");
    assert_eq!(
        store.read_for_canonical(&canonical).unwrap().as_deref(),
        Some("A\nb\nC\nd\nE\n")
    );
    window.window.destroy();
}

fn diff_actions_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("doc.md");
    std::fs::write(&path, "one\ntwo\nthree\n").unwrap();

    let untitled = AppWindow::with_store(app, store.clone());
    assert!(untitled.diff_button.is_sensitive());
    assert_eq!(untitled.diff_button.label().as_deref(), Some(SAVE_AS_LABEL));
    assert!(untitled.diff_button.has_css_class("suggested-action"));
    assert!(!untitled.diff_button.has_css_class("flat"));
    assert!(untitled.diff_button.tooltip_text().is_none());
    untitled.enter_diff();
    assert!(!untitled.diff_active());

    // Saving an untitled document turns the button into Create Baseline.
    untitled.set_editor_text("saved\n");
    untitled
        .persist(Some(&dir.join("saved.md")))
        .expect("saving an untitled document");
    assert_eq!(untitled.diff_button.label().as_deref(), Some(CREATE_LABEL));
    assert!(untitled.diff_button.is_sensitive());
    assert!(!untitled.diff_button.has_css_class("suggested-action"));
    assert!(untitled.diff_button.has_css_class("flat"));
    assert!(
        untitled
            .diff_button
            .tooltip_text()
            .is_some_and(|text| text == "Save current text as a baseline for later comparison")
    );

    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    assert!(window.diff_button.is_sensitive());
    assert_eq!(window.active_tab().doc.borrow().text(), "one\ntwo\nthree\n");
    assert!(
        window
            .active_tab()
            .editor_view
            .has_css_class(theme::CONTENT_CLASS)
    );
    let diff = window.ensure_diff_for_test();
    assert!(diff.left_view.has_css_class(theme::CONTENT_CLASS));
    assert!(diff.right_view.has_css_class(theme::CONTENT_CLASS));

    let wrap = window.window.lookup_action("word-wrap").unwrap();
    assert!(wrap.is_enabled());
    assert_eq!(wrap.state().unwrap().get::<bool>(), Some(true));
    assert_eq!(
        window.active_tab().editor_view.wrap_mode(),
        gtk::WrapMode::WordChar
    );
    wrap.activate(None);
    assert_eq!(wrap.state().unwrap().get::<bool>(), Some(false));
    assert_eq!(
        window.active_tab().editor_view.wrap_mode(),
        gtk::WrapMode::None
    );
    assert_eq!(
        untitled.active_tab().editor_view.wrap_mode(),
        gtk::WrapMode::WordChar
    );
    assert_eq!(window.current_text(), "one\ntwo\nthree\n");
    assert!(!window.active_tab().flags.dirty.get());

    assert_eq!(window.diff_button.label().as_deref(), Some(CREATE_LABEL));
    assert!(!window.diff_button.has_css_class("suggested-action"));
    assert!(window.diff_button.has_css_class("flat"));
    assert!(
        window
            .diff_button
            .tooltip_text()
            .is_some_and(|text| text == "Save current text as a baseline for later comparison")
    );

    // Without a baseline, entering Diff Mode does nothing.
    window.enter_diff();
    assert!(!window.diff_active());

    window.create_baseline();
    let canonical = window
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    assert_eq!(
        window
            .store
            .read_for_canonical(&canonical)
            .unwrap()
            .as_deref(),
        Some("one\ntwo\nthree\n")
    );
    assert!(!window.diff_active());
    assert_eq!(window.diff_button.label().as_deref(), Some(REVIEW_LABEL));
    assert!(!window.diff_button.is_sensitive());
    assert!(!window.diff_button.has_css_class("suggested-action"));
    assert!(
        window
            .diff_button
            .tooltip_text()
            .is_some_and(|text| text == "Compare with baseline")
    );
    window.set_editor_text("one\nTWO changed\nthree\n");
    window.active_tab().flags.dirty.set(true);
    window.persist(None).unwrap();
    assert!(window.diff_button.is_sensitive());

    window.enter_diff();
    assert!(!window.diff_button.has_css_class("suggested-action"));
    assert!(!window.diff_button.is_sensitive());
    assert!(window.diff_button.tooltip_text().is_none());
    assert!(!wrap.is_enabled());
    assert_eq!(window.diff().left_view.wrap_mode(), gtk::WrapMode::None);
    assert_eq!(window.diff().right_view.wrap_mode(), gtk::WrapMode::None);
    let hunks = window
        .active_tab()
        .diff_state
        .borrow()
        .as_ref()
        .unwrap()
        .diff()
        .hunks
        .clone();
    assert_eq!(hunks.len(), 1);
    assert_eq!(window.diff().header_texts().1, "Baseline");
    assert!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .focus()
            .is_none()
    );
    assert!(!window.diff().accept_button.is_sensitive());

    // Accepting with nothing focused does nothing.
    window.accept_focused();
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .diff()
            .hunks
            .len(),
        1
    );

    // The first navigation input focuses the first hunk, whichever direction.
    window.focus_relative(-1);
    assert_eq!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .focus(),
        Some(0)
    );
    assert!(window.diff().accept_button.is_sensitive());

    window.accept_focused();
    {
        let tab = window.active_tab();
        let state = tab.diff_state.borrow();
        assert!(state.as_ref().unwrap().diff().is_empty());
    }
    assert_eq!(window.diff().header_texts().1, "Baseline");
    // Accepts stay in memory until Confirm.
    assert_eq!(
        window
            .store
            .read_for_canonical(&canonical)
            .unwrap()
            .as_deref(),
        Some("one\ntwo\nthree\n")
    );
    assert_eq!(
        window.diff().exit_button.label().as_deref(),
        Some("Confirm (1 change)")
    );
    assert!(window.diff().exit_button.has_css_class("success"));

    window.undo_accept();
    assert_eq!(
        window
            .store
            .read_for_canonical(&canonical)
            .unwrap()
            .as_deref(),
        Some("one\ntwo\nthree\n")
    );
    assert_eq!(window.diff().header_texts().1, "Baseline");
    assert_eq!(window.diff().exit_button.label().as_deref(), Some("Close"));
    assert!(!window.diff().exit_button.has_css_class("success"));

    // Confirm commits the accepted baseline in one write, then leaves.
    window.focus_relative(1);
    window.accept_focused();
    window.exit_diff();
    assert!(!window.diff_active());
    assert!(!window.diff_button.is_sensitive());
    assert!(
        window
            .diff_button
            .tooltip_text()
            .is_some_and(|text| text == "Compare with baseline")
    );
    assert!(wrap.is_enabled());
    assert_eq!(
        window.active_tab().editor_view.wrap_mode(),
        gtk::WrapMode::None
    );
    wrap.activate(None);
    assert_eq!(wrap.state().unwrap().get::<bool>(), Some(true));
    assert_eq!(
        window.active_tab().editor_view.wrap_mode(),
        gtk::WrapMode::WordChar
    );
    assert_eq!(
        window
            .store
            .read_for_canonical(&canonical)
            .unwrap()
            .as_deref(),
        Some("one\nTWO changed\nthree\n")
    );

    // Closing the window confirms before discarding accepted hunks. The
    // baseline keeps the last confirmed value.
    window.set_editor_text("one\nTWO changed\nTHREE changed\n");
    window.active_tab().flags.dirty.set(true);
    window.persist(None).unwrap();
    assert!(window.diff_button.is_sensitive());
    window.enter_diff();
    assert!(!window.diff_button.is_sensitive());
    window.focus_relative(1);
    window.accept_focused();
    assert!(window.has_accepted_diff());
    assert!(!window.active_tab().flags.dirty.get());
    // GTK only handles close requests for realized windows.
    window.window.present();
    assert!(window.window.is_realized());
    let weak = Rc::downgrade(&window);

    window.window.close();
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|dialog| dialog.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        dialog.heading().as_deref(),
        Some("Discard accepted changes?")
    );
    assert!(dialog.body().contains("continue quitting?"));
    find_response_button(dialog.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert!(window.window.is_visible());
    assert!(window.diff_active());
    assert!(window.has_accepted_diff());

    window.window.close();
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    find_response_button(dialog.upcast_ref(), "Discard and Quit")
        .unwrap()
        .emit_clicked();
    wait_for(|| !window.window.is_visible());
    assert_eq!(
        window
            .store
            .read_for_canonical(&canonical)
            .unwrap()
            .as_deref(),
        Some("one\nTWO changed\nthree\n")
    );

    drop(window);
    assert!(
        weak.upgrade().is_none(),
        "closing must release the AppWindow"
    );
    untitled.window.destroy();
}

fn diff_key_modifiers_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use gtk::gdk::{Key, ModifierType};

    let path = dir.join("diff-key-modifiers.txt");
    std::fs::write(&path, "one\ntwo\nthree\nfour\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("one\nTWO\nthree\nFOUR\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    assert!(window.diff_active());

    let controllers = window.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-diff-keys"))
        .unwrap();
    let press = |key: Key, modifiers: ModifierType| {
        keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &modifiers])
    };
    let state = |window: &AppWindow| {
        let tab = window.active_tab();
        let state = tab.diff_state.borrow();
        let session = state.as_ref().unwrap();
        (
            session.accepted_hunks(),
            session.focus(),
            session.is_inspecting(),
            session.diff().hunks.len(),
            session.baseline().to_owned(),
        )
    };
    let mut shortcuts = vec![
        ModifierType::SHIFT_MASK,
        ModifierType::CONTROL_MASK,
        ModifierType::ALT_MASK,
        ModifierType::SUPER_MASK,
        ModifierType::META_MASK,
    ];
    if gtk::accelerator_get_default_mod_mask().contains(ModifierType::HYPER_MASK) {
        shortcuts.push(ModifierType::HYPER_MASK);
    }
    for &modifier in &shortcuts {
        assert!(
            gtk::accelerator_get_default_mod_mask().contains(modifier),
            "{modifier:?} must be a default shortcut modifier"
        );
    }

    window.focus_relative(1);
    assert_eq!(state(&window).1, Some(0));

    // The window-level review controller must yield to the focused sidebar tree.
    window.set_explorer_folder(dir);
    window.explorer.focus_tree();
    assert!(
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| window.explorer.is_tree_widget(&focus))
    );
    let before = state(&window);
    for key in [
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Return,
        Key::Escape,
    ] {
        assert!(!press(key, ModifierType::empty()), "{key:?}");
        assert_eq!(state(&window), before, "{key:?}");
        assert!(window.diff_active());
    }

    assert!(window.diff().active_left_view().grab_focus());
    assert!(press(Key::Down, ModifierType::empty()));
    assert_eq!(state(&window).1, Some(1));
    assert!(press(Key::Up, ModifierType::empty()));
    assert_eq!(state(&window), before);

    // Modified navigation and accept keys are left alone.
    for &modifier in &shortcuts {
        let before = state(&window);
        assert!(!press(Key::Right, modifier));
        assert!(!press(Key::Down, modifier));
        assert_eq!(state(&window), before, "{modifier:?}");
    }

    // Caps Lock does not disable review keys.
    let locks = ModifierType::LOCK_MASK;
    assert!(press(Key::Right, locks));
    assert_eq!(state(&window).0, 1);
    assert!(press(Key::Left, locks));
    assert_eq!(state(&window).0, 0);

    // Modified Undo must not reverse a real accept.
    assert!(press(Key::Right, ModifierType::empty()));
    assert_eq!(state(&window).0, 1);
    for &modifier in &shortcuts {
        let before = state(&window);
        assert!(!press(Key::Left, modifier));
        assert!(!press(Key::Right, modifier));
        assert_eq!(state(&window), before, "{modifier:?}");
    }
    assert!(press(Key::Left, ModifierType::empty()));
    assert_eq!(state(&window).0, 0);

    // Modified Enter and Escape do not change the inspection level.
    if state(&window).1.is_none() {
        window.focus_relative(1);
    }
    for &modifier in &shortcuts {
        let before = state(&window);
        assert!(!press(Key::Return, modifier));
        assert!(!press(Key::KP_Enter, modifier));
        assert_eq!(state(&window), before, "{modifier:?}");
    }
    assert!(press(Key::Return, ModifierType::empty()));
    assert!(state(&window).2);
    for &modifier in &shortcuts {
        let before = state(&window);
        assert!(!press(Key::Escape, modifier));
        assert_eq!(state(&window), before, "{modifier:?}");
        assert!(window.diff_active());
    }
    assert!(press(Key::Escape, ModifierType::empty()));
    assert!(!state(&window).2);

    // In the full diff, modified Escape also leaves the review alone.
    for &modifier in &shortcuts {
        let before = state(&window);
        assert!(!press(Key::Escape, modifier));
        assert_eq!(state(&window), before, "{modifier:?}");
        assert!(window.diff_active());
    }
    assert!(press(Key::Escape, ModifierType::empty()));
    assert!(!window.diff_active());
    window.window.destroy();
}

fn review_exit_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("review-exit.txt");
    std::fs::write(&path, "one\ntwo\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    let canonical = window
        .active_tab()
        .doc
        .borrow()
        .path()
        .unwrap()
        .to_path_buf();
    window.set_editor_text("one\nTWO\n");
    window.active_tab().flags.dirty.set(true);
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    window.accept_focused();
    assert!(window.has_accepted_diff());
    window.window.present();

    let controllers = window.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-diff-keys"))
        .unwrap();
    let press = |key: gtk::gdk::Key| {
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[&key, &0u32, &gtk::gdk::ModifierType::empty()],
        )
    };

    // Left still undoes without leaving Diff Mode.
    assert!(press(gtk::gdk::Key::Left));
    assert!(window.diff_active());
    assert!(!window.has_accepted_diff());
    window.focus_relative(1);
    window.accept_focused();
    assert!(window.has_accepted_diff());

    // Esc asks before discarding accepted changes.
    assert!(press(gtk::gdk::Key::Escape));
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        dialog.heading().as_deref(),
        Some("Discard accepted changes?")
    );
    assert!(
        dialog
            .body()
            .contains("Accepted changes aren't confirmed yet. Discard them and return to editing?")
    );
    assert!(find_response_button(dialog.upcast_ref(), "Discard and End Review").is_some());
    find_response_button(dialog.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert!(window.diff_active());
    assert!(window.has_accepted_diff());

    assert!(press(gtk::gdk::Key::Escape));
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    find_response_button(dialog.upcast_ref(), "Discard and End Review")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert!(!window.diff_active());
    assert_eq!(
        store.read_for_canonical(&canonical).unwrap().as_deref(),
        Some("one\ntwo\n")
    );

    // With nothing accepted, Esc leaves without a prompt.
    window.enter_diff();
    assert!(window.diff_active());
    assert!(press(gtk::gdk::Key::Escape));
    assert!(!window.diff_active());
    assert!(window.window.visible_dialog().is_none());

    // Esc in inspection still returns to the full diff first.
    window.enter_diff();
    window.focus_relative(1);
    assert!(press(gtk::gdk::Key::Return));
    assert!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    assert!(press(gtk::gdk::Key::Escape));
    assert!(
        !window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    );
    assert!(window.diff_active());
    assert!(
        !window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    assert!(press(gtk::gdk::Key::Escape));
    assert!(!window.diff_active());
    window.window.destroy();
}

fn font_appearance_scenario(app: &adw::Application, store: &BaselineStore) {
    use crate::core::appearance::Appearance;

    let previous_font = theme::appearance();
    let previous_theme = theme::current();
    let first = AppWindow::with_store(app, store.clone());
    first.set_editor_text("font changes preserve this draft");
    first.active_tab().flags.dirty.set(true);
    let second = AppWindow::with_store(app, store.clone());
    let chosen = Appearance::new("monospace", 20).unwrap();
    theme::apply_appearance(chosen.clone());
    theme::apply(theme::by_id("light").unwrap());
    assert_eq!(theme::appearance(), chosen);
    assert_eq!(first.current_text(), "font changes preserve this draft");
    assert!(first.active_tab().flags.dirty.get());
    assert_eq!(second.current_text(), "");
    assert!(!second.active_tab().flags.dirty.get());
    let third = AppWindow::with_store(app, store.clone());
    for window in [&first, &second, &third] {
        let diff = window.ensure_diff_for_test();
        for view in [
            &window.active_tab().editor_view,
            &diff.left_view,
            &diff.right_view,
        ] {
            assert!(view.has_css_class(theme::CONTENT_CLASS));
        }
    }
    theme::apply(previous_theme);
    theme::apply_appearance(previous_font);
    first.active_tab().flags.dirty.set(false);
    for window in [&first, &second, &third] {
        window.window.destroy();
    }
}

fn font_enter_applies_scenario(app: &adw::Application, store: &BaselineStore) {
    use crate::core::appearance::Appearance;

    let previous = theme::appearance();
    let family = previous.font_family().to_string();
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    window
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    wait_for(|| window.window.visible_dialog().is_some());
    let dialog = window.window.visible_dialog().unwrap();
    let stack = app_data_stack(&dialog);
    stack.set_visible_child_name("appearance");
    let root = dialog.child().expect("Manage App content");
    let size = find_spin_button(&root).expect("font size field");
    // Simulate typed text: GtkSpinButton marks the field edited, then suppresses
    // its activate signal on the first Enter. One key press must still apply.
    size.set_value(12.0);
    size.set_text("20");
    assert_eq!(size.value_as_int(), 12);
    let controllers = size.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-font-size-enter"))
        .expect("font size Enter controller");
    assert!(keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gtk::gdk::Key::Return,
            &0u32,
            &gtk::gdk::ModifierType::empty()
        ],
    ));
    assert_eq!(size.value_as_int(), 20);
    assert_eq!(
        theme::appearance(),
        Appearance::new(&family, 20).unwrap(),
        "one Enter in the font size field applies the font"
    );

    dialog.close();
    wait_for(|| window.window.visible_dialog().is_none());
    theme::apply_appearance(previous);
    window.window.destroy();
}

fn diff_line_number_width_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use crate::core::appearance::Appearance;

    let previous_font = theme::appearance();
    // The initial gutter measurement must use the font active when the pane is
    // first shown, not the renderer's construction-time fallback.
    theme::apply_appearance(Appearance::new("monospace", 20).unwrap());
    let path = dir.join("line-number-width.txt");
    let baseline: String = (1..=120).map(|line| format!("line {line}\n")).collect();
    let live = baseline.replace("line 60\n", "line 60 changed\n");
    std::fs::write(&path, &baseline).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text(&live);
    window.persist(None).unwrap();
    window.enter_diff();
    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| true);
    let medium = window.diff().full_line_number_widths();
    assert!(medium[0] > 0 && medium[1] > 0);

    theme::apply_appearance(Appearance::new("monospace", 12).unwrap());
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| window.diff().full_line_number_widths()[0] < medium[0]);
    let small = window.diff().full_line_number_widths();

    theme::apply_appearance(Appearance::new("monospace", 32).unwrap());
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| window.diff().full_line_number_widths()[0] > small[0]);
    let large = window.diff().full_line_number_widths();
    assert!(
        large[1] > small[1],
        "a larger font must widen the baseline gutter too"
    );

    theme::apply_appearance(Appearance::new("monospace", 12).unwrap());
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| window.diff().full_line_number_widths() == small);
    assert_eq!(window.diff().full_line_number_widths(), small);

    theme::apply_appearance(previous_font);
    window.window.destroy();
}

fn caret_font_size_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use crate::core::appearance::Appearance;

    let previous_font = theme::appearance();
    let small = Appearance::new("monospace", 12).unwrap();
    let large = Appearance::new("monospace", 32).unwrap();
    theme::apply_appearance(small.clone());

    // Inspection caret: an inline insertion leaves the baseline side empty.
    let path = dir.join("caret-font-size-inspection.txt");
    std::fs::write(&path, "The quick brown fox\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("The quick brown fox jumps\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    window.diff().inspect_button.emit_clicked();
    wait_for(|| window.diff().inspection_caret_ready(true));
    let small_height = window
        .diff()
        .inspection_caret_geometry(true)
        .expect("inspection caret geometry")
        .2;

    theme::apply_appearance(large.clone());
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| {
        window
            .diff()
            .inspection_caret_geometry(true)
            .is_some_and(|geometry| geometry.2 > small_height)
    });
    theme::apply_appearance(small.clone());
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| {
        window
            .diff()
            .inspection_caret_geometry(true)
            .is_some_and(|geometry| geometry.2 == small_height)
    });
    window.diff().exit_button.emit_clicked();
    window.window.destroy();

    // Full-pane boundary caret: a whole-line insertion leaves its side empty.
    let path = dir.join("caret-font-size-boundary.txt");
    std::fs::write(&path, "a\nb\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("a\nb\nc\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    wait_for(|| window.diff().full_boundary_marker_ready(true));
    let small_height = window
        .diff()
        .full_boundary_marker_geometry(true)
        .expect("full boundary caret geometry")
        .2;

    theme::apply_appearance(large);
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| {
        window
            .diff()
            .full_boundary_marker_geometry(true)
            .is_some_and(|geometry| geometry.2 > small_height)
    });
    theme::apply_appearance(small);
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| {
        window
            .diff()
            .full_boundary_marker_geometry(true)
            .is_some_and(|geometry| geometry.2 == small_height)
    });

    theme::apply_appearance(previous_font);
    window.window.destroy();
}

fn inspection_caret_resize_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    // Both panes keep content; only the wrapped position of the caret on the
    // empty side changes when the window width changes.
    let line = "word ".repeat(40);
    let path = dir.join("inspection-caret-resize.txt");
    std::fs::write(&path, format!("{line}\n")).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text(&format!("{line}added\n"));
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    window.diff().inspect_button.emit_clicked();
    wait_for(|| window.diff().inspection_caret_ready(true));

    let offset = window
        .diff()
        .inspection_caret(true)
        .1
        .expect("inspection caret offset");
    let expected = |offset: i32| {
        let diff = window.diff();
        let view = diff.active_right_view();
        let buffer = view.buffer();
        let iter = buffer.iter_at_offset(offset);
        let (strong, _) = view.cursor_locations(Some(&iter));
        (strong.x(), strong.y(), strong.height())
    };
    let wide = window
        .diff()
        .inspection_caret_geometry(true)
        .expect("inspection caret geometry");
    assert_eq!(Some(wide), Some(expected(offset)));

    window.window.set_default_size(520, 780);
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| {
        window
            .diff()
            .inspection_caret_geometry(true)
            .is_some_and(|geometry| geometry.1 > wide.1)
    });
    let narrow = window
        .diff()
        .inspection_caret_geometry(true)
        .expect("narrow caret geometry");
    assert_eq!(
        Some(narrow),
        Some(expected(offset)),
        "the caret must follow the rewrapped text"
    );

    window.window.set_default_size(1120, 780);
    gtk::test_widget_wait_for_draw(&window.window);
    wait_for(|| window.diff().inspection_caret_geometry(true) == Some(wide));
    assert_eq!(Some(expected(offset)), Some(wide));

    window.window.destroy();
}

fn alloc_top_bottom(widget: &gtk::Widget, ancestor: &gtk::Widget) -> (f32, f32) {
    let rect = widget.compute_bounds(ancestor).expect("allocation bounds");
    (rect.y(), rect.y() + rect.height())
}

/// Custom headed popovers standardize on 6px above and below their
/// separator (see docs/development.md); assert both gaps in the real
/// anchoring context. Menu popovers' native separators are drawn
/// internally with no widget to measure.
fn assert_header_separator_gaps(
    header: &gtk::Widget,
    separator: &gtk::Widget,
    first_row: &gtk::Widget,
    popover: &gtk::Widget,
) {
    let (_, header_bottom) = alloc_top_bottom(header, popover);
    let (sep_top, sep_bottom) = alloc_top_bottom(separator, popover);
    let (first_top, _) = alloc_top_bottom(first_row, popover);
    assert_eq!(sep_top - header_bottom, 6.0);
    assert_eq!(first_top - sep_bottom, 6.0);
}

fn widgets(root: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut result = vec![root.clone()];
    let mut index = 0;
    while index < result.len() {
        let mut child = result[index].first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            result.push(widget);
        }
        index += 1;
    }
    result
}

fn assert_popover_fits_vertically(window: &gtk::Window, popover: &gtk::Popover) {
    gtk::test_widget_wait_for_draw(window);
    let mut found_scroller = false;
    for w in widgets(popover.upcast_ref()) {
        if let Ok(sw) = w.downcast::<gtk::ScrolledWindow>() {
            found_scroller = true;
            wait_for(|| {
                let vadj = sw.vadjustment();
                vadj.upper() <= vadj.page_size() + 0.5
            });
        }
    }
    assert!(
        found_scroller,
        "popover should contain a scrolled window for the height check"
    );
}

fn restore_appearance_scenario(app: &adw::Application, store: &BaselineStore) {
    use crate::core::appearance::Appearance;

    fn pump() {
        let ctx = gtk::glib::MainContext::default();
        while ctx.pending() {
            ctx.iteration(false);
        }
    }

    let previous_theme = theme::current();
    let previous_font = theme::appearance();
    theme::apply(theme::by_id("cola-n-cream").unwrap());
    theme::apply_appearance(Appearance::new("monospace", 20).unwrap());
    let catalog_ids: Vec<_> = theme::catalog().iter().map(|t| t.id.clone()).collect();
    let first = AppWindow::with_store(app, store.clone());
    first
        .active_tab()
        .editor_buffer
        .insert_at_cursor("keep this draft and undo history");
    let second = AppWindow::with_store(app, store.clone());
    let form = |window: &AppWindow| {
        window
            .window
            .lookup_action("manage-app")
            .unwrap()
            .activate(None);
        let dialog = window.window.visible_dialog().unwrap();
        let stack = app_data_stack(&dialog);
        assert_eq!(stack.visible_child_name().as_deref(), Some("appearance"));
        let page = stack.visible_child().unwrap();
        let descendants = widgets(&page);
        let group_titles: Vec<_> = descendants
            .iter()
            .filter_map(|w| w.downcast_ref::<adw::PreferencesGroup>())
            .map(adw::PreferencesGroup::title)
            .collect();
        assert_eq!(group_titles, ["Fonts", "Editor", "Themes"]);
        let family = descendants
            .iter()
            .find_map(|w| w.clone().downcast::<gtk::Entry>().ok())
            .unwrap();
        let size = descendants
            .iter()
            .find_map(|w| w.clone().downcast::<gtk::SpinButton>().ok())
            .unwrap();
        let highlight_line = descendants
            .iter()
            .filter_map(|w| w.clone().downcast::<adw::SwitchRow>().ok())
            .find(|row| row.title() == "Highlight current line")
            .unwrap();
        let restore = descendants
            .iter()
            .filter_map(|w| w.clone().downcast::<gtk::Button>().ok())
            .find(|b| b.label().as_deref() == Some("Restore Defaults"))
            .unwrap();
        (dialog, family, size, highlight_line, restore, page)
    };
    let (dialog, family, size, highlight_line, restore, page) = form(&first);
    let (other_dialog, other_family, other_size, other_highlight_line, other_restore, other_page) =
        form(&second);
    pump();
    let header_button = |label: &str| {
        widgets(&page)
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|button| button.label().as_deref() == Some(label))
            .unwrap()
    };
    assert_eq!(family.valign(), gtk::Align::Center);
    assert!(family.tooltip_text().is_none());
    assert_eq!(other_family.valign(), gtk::Align::Center);
    let apply = header_button("Apply");
    let browse = header_button("...");
    assert!(browse.property::<bool>("visible"));
    assert!(!apply.property::<bool>("visible"));
    assert!(apply.has_css_class("baseline-header-button"));
    assert_eq!(family.next_sibling().as_ref(), Some(browse.upcast_ref()));
    let family_controls = family.parent().expect("font family control group");
    assert_eq!(Some(family_controls.clone()), browse.parent());
    assert!(family_controls.has_css_class("linked"));
    assert_eq!(
        family_controls
            .clone()
            .downcast::<gtk::Box>()
            .unwrap()
            .spacing(),
        0
    );
    assert!(Some(family_controls) != apply.parent());

    // Choosing an installed family moves it ahead of the existing draft without
    // applying, saving, or changing the size draft.
    browse.emit_clicked();
    pump();
    let popover = widgets(browse.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Popover>().ok())
        .expect("font chooser popover");
    let list = widgets(popover.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::ListBox>().ok())
        .expect("font list");
    let row_name_label = |row: &gtk::ListBoxRow| {
        widgets(row.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Label>().ok())
            .find(|label| label.has_css_class("based-font-name"))
            .expect("font family name label")
    };
    let chosen_row = widgets(list.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::ListBoxRow>().ok())
        .find(|row| row_name_label(row).text() != "monospace")
        .expect("an installed font family other than monospace");
    let name_label = row_name_label(&chosen_row);
    let chosen = name_label.text().to_string();
    let row_labels: Vec<_> = widgets(chosen_row.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Label>().ok())
        .collect();
    let sample_label = row_labels
        .iter()
        .find(|label| label.has_css_class("based-font-sample"))
        .expect("font sample label");
    assert_eq!(
        sample_label.text(),
        "The quick brown fox jumps over the lazy dog"
    );
    assert!(
        sample_label
            .css_classes()
            .iter()
            .any(|class| class.starts_with("based-font-sample-"))
    );
    assert!(
        !name_label
            .css_classes()
            .iter()
            .any(|class| class.starts_with("based-font-sample"))
    );
    list.emit_by_name::<()>("row-activated", &[&chosen_row]);
    pump();
    assert_eq!(family.text(), format!("{chosen}, monospace"));
    assert_eq!(size.text(), "20");
    assert_eq!(
        theme::appearance(),
        Appearance::new("monospace", 20).unwrap()
    );
    assert!(apply.property::<bool>("visible"));
    assert_eq!(family.next_sibling().as_ref(), Some(browse.upcast_ref()));

    // Dismissing the chooser leaves the draft alone, including no-match searches.
    drop(popover);
    browse.emit_clicked();
    pump();
    let popover = widgets(browse.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Popover>().ok())
        .expect("font chooser popover");
    let search = widgets(popover.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::SearchEntry>().ok())
        .expect("font search");
    search.set_text("no such installed font");
    search.emit_by_name::<()>("search-changed", &[]);
    pump();
    let no_matches = widgets(popover.upcast_ref())
        .into_iter()
        .find_map(|w| {
            w.downcast::<gtk::Label>()
                .ok()
                .filter(|label| label.text() == "No matching fonts")
        })
        .expect("no matching fonts message");
    assert!(no_matches.property::<bool>("visible"));
    popover.popdown();
    pump();
    assert_eq!(family.text(), format!("{chosen}, monospace"));
    assert_eq!(
        theme::appearance(),
        Appearance::new("monospace", 20).unwrap()
    );

    assert!(!highlight_line.is_active());
    assert!(!first.active_tab().editor_view.is_highlight_current_line());
    // Line-number highlighting remains active independently of current-line shading.
    assert!(
        first
            .active_tab()
            ._editor_line_numbers
            .strong
            .get()
            .is_some()
    );
    highlight_line.set_active(true);
    assert!(theme::appearance().highlight_current_line());
    assert!(other_highlight_line.is_active());
    assert!(first.active_tab().editor_view.is_highlight_current_line());
    assert!(second.active_tab().editor_view.is_highlight_current_line());
    let fresh = AppWindow::with_store(app, store.clone());
    assert!(fresh.active_tab().editor_view.is_highlight_current_line());
    fresh.window.destroy();
    family.set_text("unapplied draft");
    // Uncommitted text must reset even when the adjustment already equals 12.
    size.set_value(12.0);
    size.set_text("36");
    other_family.set_text("another independent draft");
    other_size.set_value(18.0);
    assert!(restore.is_sensitive());
    assert!(!restore.has_css_class("destructive-action"));
    restore.emit_clicked();
    assert_eq!(theme::current().id, "dark");
    assert_eq!(theme::appearance(), Appearance::default());
    assert!(!highlight_line.is_active());
    assert!(!other_highlight_line.is_active());
    assert!(!first.active_tab().editor_view.is_highlight_current_line());
    assert!(!second.active_tab().editor_view.is_highlight_current_line());
    assert_eq!(family.text(), Appearance::default().font_family());
    assert_eq!(size.value_as_int(), 12);
    assert_eq!(size.text(), "12");
    assert!(!restore.is_sensitive());
    highlight_line.set_active(true);
    assert!(restore.is_sensitive());
    highlight_line.set_active(false);
    assert!(!restore.is_sensitive());
    size.set_text("15");
    assert!(restore.is_sensitive());
    size.set_text("12");
    assert!(!restore.is_sensitive());
    assert_eq!(other_family.text(), "another independent draft");
    assert_eq!(other_size.value_as_int(), 18);
    assert!(other_restore.is_sensitive());
    let dark_row = widgets(&other_page)
        .into_iter()
        .filter_map(|w| w.downcast::<adw::ActionRow>().ok())
        .find(|row| row.title() == "Based Dark")
        .unwrap();
    let dark_check = widgets(dark_row.upcast_ref())
        .into_iter()
        .find_map(|w| w.downcast::<gtk::CheckButton>().ok())
        .unwrap();
    assert!(dark_check.is_active());
    assert_eq!(first.current_text(), "keep this draft and undo history");
    assert!(first.active_tab().flags.dirty.get());
    assert!(first.active_tab().editor_history_availability().0);
    assert_eq!(
        theme::catalog()
            .iter()
            .map(|t| t.id.clone())
            .collect::<Vec<_>>(),
        catalog_ids
    );
    dialog.force_close();
    other_dialog.force_close();
    // A fresh dialog starts from applied defaults, not either discarded draft.
    let (reopened, family, size, highlight_line, _, _) = form(&first);
    assert_eq!(family.text(), Appearance::default().font_family());
    assert_eq!(size.value_as_int(), 12);
    assert!(!highlight_line.is_active());
    reopened.force_close();
    first.active_tab().flags.dirty.set(false);
    first.window.destroy();
    second.window.destroy();
    theme::apply(previous_theme);
    theme::apply_appearance(previous_font);
}

fn blank_marker_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let path = dir.join("blank-marker.txt");
    std::fs::write(&path, "alpha\nbeta\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("alpha\n\nbeta\n");
    window.persist(None).unwrap();
    window.enter_diff();

    let has = |tags: &[String], name: &str| tags.iter().any(|tag| tag == name);
    let unfocused = window.diff().full_marker_tags(false);
    assert!(
        !unfocused.is_empty(),
        "the inserted blank line needs a marker"
    );
    for (_, tags) in &unfocused {
        assert!(
            has(tags, "based-word"),
            "unfocused marker must use the strong amber layer: {tags:?}"
        );
        assert!(!has(tags, "based-word-focus"));
    }

    window.focus_relative(1);
    let focused = window.diff().full_marker_tags(false);
    assert!(
        focused
            .iter()
            .any(|(_, tags)| has(tags, "based-word-focus")),
        "the focused marker must use the strong red layer: {focused:?}"
    );

    window.exit_diff();
    window.window.destroy();
}

fn inspection_blank_marker_layer_scenario(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    let path = dir.join("inspection-blank-layer.txt");
    std::fs::write(&path, "\nb\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("x\nb\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);

    // Pure insertion onto a blank line: full-diff view shows an overlay caret
    // on the blank baseline line rather than highlighting a pilcrow.
    assert_eq!(
        window.diff().full_boundary_marker(true),
        (true, Some(0)),
        "full-diff pure insertion onto a blank line must draw a caret"
    );
    assert!(window.diff().full_marker_tags(true).is_empty());

    window.diff().inspect_button.emit_clicked();
    assert!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );

    // The inserted x is the selected change; its zero-width baseline
    // counterpart lands on a blank line, so it draws an overlay caret rather
    // than highlighting a pilcrow.
    assert!(
        window.diff().inspection_marker_tags(true).is_empty(),
        "a pure insertion onto a blank line must not display a pilcrow"
    );
    assert_eq!(
        window.diff().inspection_caret(true),
        (true, Some(0)),
        "a zero-width counterpart on a blank line must draw an overlay caret"
    );
    assert!(window.diff().inspection_marker_tags(false).is_empty());
    window.window.destroy();
}

fn full_boundary_marker_after_accept_scenario(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    // Accepting the first insertion moves the marker to the later insertion's
    // boundary; the row must follow the rewritten pane, not the old layout.
    let path = dir.join("full-boundary-accept.txt");
    std::fs::write(&path, "alpha\nbeta\ngamma\ndelta\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("top\nalpha\nbeta\ngamma\ndelta\ntail\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();

    let expected = |offset: i32| {
        let diff = window.diff();
        let view = diff.active_right_view();
        let buffer = view.buffer();
        let iter = buffer.iter_at_offset(offset);
        let (strong, _) = view.cursor_locations(Some(&iter));
        (strong.x(), strong.y(), strong.height())
    };

    window.focus_relative(1);
    wait_for(|| window.diff().panes_ready());
    assert_eq!(window.diff().full_boundary_marker(true), (true, Some(0)));
    assert_eq!(
        window.diff().full_boundary_marker_geometry(true),
        Some(expected(0))
    );

    window.accept_focused();
    wait_for(|| window.diff().panes_ready());
    assert_eq!(
        window.diff().full_boundary_marker(true),
        (true, Some(27)),
        "the marker must move to the remaining insertion"
    );
    assert_eq!(
        window.diff().full_boundary_marker_geometry(true),
        Some(expected(27)),
        "the marker row must match the rewritten pane"
    );

    window.undo_accept();
    wait_for(|| window.diff().panes_ready());
    assert_eq!(window.diff().full_boundary_marker(true), (true, Some(0)));
    assert_eq!(
        window.diff().full_boundary_marker_geometry(true),
        Some(expected(0)),
        "undo must restore the marker row"
    );
    window.window.destroy();
}

fn full_boundary_marker_scroll_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    // The marker is an overlay in buffer coordinates. Scrolling the pane must
    // move its allocation by the same amount, on both axes.
    let baseline: String = (0..60)
        .map(|index| format!("line {index:02} {}\n", "x".repeat(300)))
        .collect();
    let mut live = String::new();
    for index in 0..60 {
        if index == 12 {
            live.push_str("inserted\n");
        }
        live.push_str(&format!("line {index:02} {}\n", "x".repeat(300)));
    }
    let path = dir.join("full-boundary-scroll.txt");
    std::fs::write(&path, &baseline).unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text(&live);
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    wait_for(|| window.diff().panes_ready());
    let expected_offset = window
        .diff()
        .active_right_view()
        .buffer()
        .iter_at_line(12)
        .unwrap()
        .offset();
    assert_eq!(
        window.diff().full_boundary_marker(true),
        (true, Some(expected_offset))
    );

    let diff = window.diff();
    let scroller = diff.full_scrollers()[1];
    let vertical = scroller.vadjustment();
    let before_value = vertical.value();
    let before = window.diff().full_boundary_marker_allocation(true).unwrap();
    vertical.set_value(before_value + 42.0);
    wait_for(|| window.diff().full_boundary_marker_allocation(true) != Some(before));
    let after = window.diff().full_boundary_marker_allocation(true).unwrap();
    let delta = vertical.value() - before_value;
    assert!(
        (f64::from(before.1 - after.1) - delta).abs() <= 1.0,
        "vertical scroll {delta} moved the marker by {}",
        before.1 - after.1
    );
    assert_eq!(
        before.0, after.0,
        "vertical scroll must not move the marker x"
    );

    vertical.set_value(before_value);
    wait_for(|| window.diff().full_boundary_marker_allocation(true) == Some(before));
    let horizontal = scroller.hadjustment();
    let before_value = horizontal.value();
    let before = window.diff().full_boundary_marker_allocation(true).unwrap();
    horizontal.set_value(before_value + 40.0);
    wait_for(|| window.diff().full_boundary_marker_allocation(true) != Some(before));
    let after = window.diff().full_boundary_marker_allocation(true).unwrap();
    let delta = horizontal.value() - before_value;
    assert!(
        (f64::from(before.0 - after.0) - delta).abs() <= 1.0,
        "horizontal scroll {delta} moved the marker by {}",
        before.0 - after.0
    );
    assert_eq!(
        before.1, after.1,
        "horizontal scroll must not move the marker y"
    );

    window.window.destroy();
}

fn focused_line_number_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    // Every display row of a focused hunk uses the strong line-number colour.
    let path = dir.join("focused-line-numbers.txt");
    std::fs::write(&path, "a\nb\nc\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("a\nB\nC\n");
    window.persist(None).unwrap();
    window.enter_diff();
    assert_eq!(window.diff().full_line_number_strong(false), None);
    assert_eq!(window.diff().full_line_number_strong(true), None);
    window.focus_relative(1);
    assert_eq!(window.diff().full_line_number_strong(false), Some((1, 3)));
    assert_eq!(window.diff().full_line_number_strong(true), Some((1, 3)));

    window.accept_focused();
    assert_eq!(window.diff().full_line_number_strong(false), None);
    assert_eq!(window.diff().full_line_number_strong(true), None);
    window.window.destroy();

    // An empty hunk side emphasises its single boundary row on both panes.
    let path = dir.join("focused-line-numbers-empty.txt");
    std::fs::write(&path, "a\nb\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("a\nb\nc\n");
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    assert_eq!(window.diff().full_line_number_strong(false), Some((2, 3)));
    assert_eq!(window.diff().full_line_number_strong(true), Some((2, 3)));
    window.window.destroy();
}

fn trailing_blank_marker_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let has = |tags: &[String], name: &str| tags.iter().any(|tag| tag == name);

    // Adding a final newline creates a display-only blank line after the last
    // real line. It belongs to the hunk when the other side lacks that newline.
    let path = dir.join("trailing-blank-add.txt");
    std::fs::write(&path, "sentence").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("\nsentence\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    wait_for(|| window.diff().panes_ready());

    let unfocused = window.diff().full_marker_tags(false);
    assert_eq!(
        unfocused.len(),
        2,
        "the leading and trailing blank lines both need markers: {unfocused:?}"
    );
    assert!(
        unfocused.iter().all(|(_, tags)| has(tags, "based-word")),
        "the trailing marker must use the normal word layer: {unfocused:?}"
    );
    assert!(window.diff().full_marker_tags(true).is_empty());

    let focused = window.diff().full_marker_tags(false);
    assert!(
        focused
            .iter()
            .all(|(_, tags)| has(tags, "based-word-focus")),
        "the focused trailing marker must use the strong red layer: {focused:?}"
    );

    window.diff().inspect_button.emit_clicked();
    assert!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    assert_eq!(
        window.diff().inspection_marker_tags(false).len(),
        2,
        "inspection must mark both blank lines of the final hunk"
    );
    assert!(window.diff().inspection_marker_tags(true).is_empty());
    window.window.destroy();

    // Removing a final newline marks the baseline pane instead.
    let path = dir.join("trailing-blank-remove.txt");
    std::fs::write(&path, "\nsentence\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("sentence");
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    assert_eq!(window.diff().full_marker_tags(true).len(), 2);
    assert!(window.diff().full_marker_tags(false).is_empty());
    window.window.destroy();

    // No trailing marker when both sides already end with a newline.
    let path = dir.join("trailing-blank-stable.txt");
    std::fs::write(&path, "sentence\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("\nsentence\n");
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    let markers = window.diff().full_marker_tags(false);
    assert_eq!(
        markers.len(),
        1,
        "only the inserted leading blank line is new: {markers:?}"
    );
    window.window.destroy();

    // One blank line above and two below: the last real line is itself blank,
    // and the display-only row after the final newline is the second blank
    // line below.
    let path = dir.join("trailing-blank-two-lines.txt");
    std::fs::write(&path, "sentence").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("\nsentence\n\n");
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    let markers = window.diff().full_marker_tags(false);
    assert_eq!(
        markers.len(),
        3,
        "one leading and two trailing blank lines need markers: {markers:?}"
    );
    window.diff().inspect_button.emit_clicked();
    let markers = window.diff().inspection_marker_tags(false);
    assert_eq!(
        markers.len(),
        3,
        "inspection must mark every blank line of the final hunk"
    );
    assert!(
        markers
            .iter()
            .all(|(_, tags)| has(tags, "based-inline-selected")),
        "the selected atomic change must include the trailing marker: {markers:?}"
    );
    window.window.destroy();

    // A pure deletion at EOF leaves the live side's final newline unchanged,
    // so neither side gets a display-only marker.
    let path = dir.join("trailing-blank-pure-delete.txt");
    std::fs::write(&path, "a\nb").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("a\n");
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    assert!(window.diff().full_marker_tags(false).is_empty());
    assert!(window.diff().full_marker_tags(true).is_empty());
    window.diff().inspect_button.emit_clicked();
    assert!(window.diff().inspection_marker_tags(false).is_empty());
    assert!(window.diff().inspection_marker_tags(true).is_empty());
    window.window.destroy();

    // The mirror insertion at EOF leaves the baseline side's final newline
    // unchanged too.
    let path = dir.join("trailing-blank-pure-insert.txt");
    std::fs::write(&path, "a\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("a\nb");
    window.persist(None).unwrap();
    window.enter_diff();
    window.focus_relative(1);
    assert!(window.diff().full_marker_tags(false).is_empty());
    assert!(window.diff().full_marker_tags(true).is_empty());
    window.diff().inspect_button.emit_clicked();
    assert!(window.diff().inspection_marker_tags(false).is_empty());
    assert!(window.diff().inspection_marker_tags(true).is_empty());
    window.window.destroy();
}

fn full_boundary_marker_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    // A selected hunk with an empty side marks the exact insertion/deletion
    // boundary in that side's full pane, like inspection's caret.
    let path = dir.join("full-boundary-insert.txt");
    std::fs::write(&path, "alpha\nbeta\ngamma\ndelta\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("alpha\nBETA\ngamma\ndelta\nepsilon\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();

    // The replacement hunk has content on both sides: no boundary marker.
    window.focus_relative(1);
    assert_eq!(window.diff().full_boundary_marker(false), (false, None));
    assert_eq!(window.diff().full_boundary_marker(true), (false, None));

    // The insertion leaves the baseline side empty; mark its line boundary
    // (the empty line after delta, at character offset 23).
    window.focus_relative(1);
    assert_eq!(window.diff().full_boundary_marker(false), (false, None));
    assert_eq!(
        window.diff().full_boundary_marker(true),
        (true, Some(23)),
        "the insertion boundary must be marked on the baseline side"
    );
    gtk::test_widget_wait_for_draw(&window.window);
    assert!(
        window.diff().full_boundary_marker_ready(true),
        "the boundary marker must be mapped and sized"
    );
    assert_eq!(
        window.diff().full_boundary_marker_width(true),
        3,
        "the boundary marker must be three pixels wide"
    );

    // Moving back to the replacement clears it again.
    window.focus_relative(-1);
    assert_eq!(window.diff().full_boundary_marker(true), (false, None));
    window.window.destroy();

    // A pure deletion marks the live pane instead.
    let path = dir.join("full-boundary-delete.txt");
    std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("one\nthree\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    assert_eq!(
        window.diff().full_boundary_marker(false),
        (true, Some(4)),
        "the deletion boundary must be marked on the live side"
    );
    assert_eq!(window.diff().full_boundary_marker(true), (false, None));
    gtk::test_widget_wait_for_draw(&window.window);
    assert!(window.diff().full_boundary_marker_ready(false));
    assert_eq!(window.diff().full_boundary_marker_width(false), 3);
    // Returning from inspection restores the marker in the retained full view.
    window.diff().inspect_button.emit_clicked();
    assert!(
        window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    window.diff().exit_button.emit_clicked();
    assert!(
        !window
            .active_tab()
            .diff_state
            .borrow()
            .as_ref()
            .unwrap()
            .is_inspecting()
    );
    gtk::test_widget_wait_for_draw(&window.window);
    assert_eq!(window.diff().full_boundary_marker(false), (true, Some(4)));
    assert!(window.diff().full_boundary_marker_ready(false));
    window.window.destroy();

    // An empty baseline still gets a boundary marker at offset zero.
    let path = dir.join("full-boundary-empty.txt");
    std::fs::write(&path, "").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("alpha\n");
    window.persist(None).unwrap();
    window.window.present();
    window.enter_diff();
    window.focus_relative(1);
    assert_eq!(window.diff().full_boundary_marker(false), (false, None));
    assert_eq!(
        window.diff().full_boundary_marker(true),
        (true, Some(0)),
        "an insertion into an empty baseline must mark offset zero"
    );
    window.window.destroy();
}

fn caret_navigation_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use gtk::gdk::{Key, ModifierType};

    // Three non-blank hunks separated by unique anchor lines so Patience diff
    // keeps them distinct and each zero-width side draws an overlay caret
    // rather than highlighting a blank-line pilcrow. The first and third
    // baseline excerpts are the same one-line "foo bar\n" with the right caret
    // at offset 0; this used to leave the right caret invisible after
    // navigating hunks.
    let path = dir.join("caret-navigation.txt");
    std::fs::write(&path, "foo bar\nkeep1\nremoved bar\nkeep2\nfoo bar\n").unwrap();
    let window = AppWindow::with_store(app, store.clone());
    AppWindow::open_path(&window, &path);
    window.create_baseline();
    window.set_editor_text("added foo bar\nkeep1\nbar\nkeep2\nextra foo bar\n");
    window.persist(None).unwrap();
    window.window.present();
    let controllers = window.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-diff-keys"))
        .unwrap();
    let press =
        |key: Key| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &ModifierType::empty()]);

    // Three hunks: insertion at start of line (right caret), deletion at start
    // of line (left caret), insertion at start of an identical baseline line
    // (right caret). The right-hand caret used to go missing after navigating
    // to the later ones.
    let assert_carets = |label: &str, right: Option<i32>, left: Option<i32>| {
        gtk::test_widget_wait_for_draw(&window.window);
        assert_eq!(
            window.diff().inspection_caret(true),
            (right.is_some(), right),
            "{label}: right caret"
        );
        assert_eq!(
            window.diff().inspection_caret(false),
            (left.is_some(), left),
            "{label}: left caret"
        );
        for (side, offset) in [("right", right), ("left", left)] {
            if offset.is_some() {
                let is_right = side == "right";
                assert!(
                    window.diff().inspection_caret_ready(is_right),
                    "{label}: {side} caret was not mapped and sized"
                );
                assert_eq!(
                    window.diff().inspection_caret_width(is_right),
                    3,
                    "{label}: {side} caret must be three pixels wide"
                );
            }
        }
    };

    window.enter_diff();
    assert!(press(Key::Down));
    assert!(press(Key::Return));
    assert_carets("first hunk", Some(0), None);

    assert!(press(Key::Down));
    assert_carets("next diff via key", None, Some(0));
    assert!(press(Key::Down));
    assert_carets("next diff via key again", Some(0), None);
    assert!(press(Key::Down));
    assert_carets("last change", Some(0), None);
    assert!(press(Key::Up));
    assert_carets("previous diff via key", None, Some(0));

    window.diff().previous_button.emit_clicked();
    assert_carets("previous diff via button", Some(0), None);
    window.diff().next_button.emit_clicked();
    assert_carets("next diff via button", None, Some(0));
    window.diff().next_button.emit_clicked();
    assert_carets("next diff via button again", Some(0), None);

    window.window.destroy();
}

fn script_output_tab_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use std::os::unix::fs::PermissionsExt;

    // An empty, untitled tab is reused in place for `output = stdout` streaming;
    // stdout stays clean (no trailing `--- Exited (0) ---`), `output_ext` feeds
    // Save As, and stderr streams behind the tab's inline Log toggle button.
    let window = AppWindow::with_store(app, store.clone());
    assert_eq!(window.tab_view.n_pages(), 1);
    let script = dir.join("stdout-with-warn.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf 'hello world\\nline2\\n'\nprintf '[log] Processed 2 attachments\\nWarning: skipped binary file\\n[log]   - bin.dat\\n' >&2\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: script.clone(),
        preset_name: Some("Pack".to_string()),
        display_name: "LLM Prompt Packer".to_string(),
        output_ext: Some("md".to_string()),
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(dir.to_path_buf()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Stdout,
        },
    });
    assert_eq!(window.tab_view.n_pages(), 1);
    let stdout_tab = window.active_tab();
    assert_eq!(window.diff_button.label().as_deref(), Some(SAVE_AS_LABEL));
    assert!(!window.diff_button.is_sensitive());
    wait_for(|| !stdout_tab.is_process_running());
    assert!(window.diff_button.is_sensitive());
    assert!(stdout_tab.flags.locked_read_only.get());
    assert_eq!(stdout_tab.current_text(), "hello world\nline2\n");
    assert_eq!(stdout_tab.process_save_ext(), "md");
    let suggested_name = stdout_tab
        .process_save_filename()
        .expect("timestamped save filename");
    assert!(
        suggested_name.starts_with("stdout-with-warn-") && suggested_name.ends_with(".md"),
        "unexpected suggested save filename: {suggested_name}"
    );
    // `output = stdout` does not enqueue popover stderr rows; its stderr lives
    // behind the tab's own Log toggle button (yellow due to the unflagged warning),
    // and no toast is shown because this tab is already active.
    assert!(!window.has_pending_stderr());
    let controls = stdout_tab.status.process_controls().unwrap();
    assert!(controls.log_button.get_visible());
    assert!(!controls.log_button.is_active());
    assert!(controls.log_button.has_css_class("based-scripts-warning"));
    assert!(!controls.log_button.has_css_class("based-scripts-error"));
    assert!(window.last_toast.borrow().is_none());

    // Toggling Log switches to the inline log view, strips `[log] ` prefixes,
    // appends `--- Exited (0) ---`, disables Save As and Markdown Preview, and
    // keeps the yellow warning tint even after viewing.
    let stdout_stats = stdout_tab.status.stats_text();
    controls.log_button.set_active(true);
    assert!(stdout_tab.process_log_active());
    assert_eq!(
        stdout_tab
            .page()
            .icon()
            .and_downcast::<gio::ThemedIcon>()
            .and_then(|icon| icon.names().first().map(|s| s.to_string()))
            .as_deref(),
        Some(crate::ui::status_bar::PROCESS_LOG_ICON_NAME)
    );
    // The header bar mirrors the log icon while the Log view is active.
    assert!(window.title_icon.get_visible());
    assert_eq!(
        window.title_icon.icon_name().as_deref(),
        Some(crate::ui::status_bar::PROCESS_LOG_ICON_NAME)
    );
    assert!(!window.diff_button.is_sensitive());
    assert!(!stdout_tab.markdown_eligible());
    let log_text = stdout_tab.process_log_text();
    assert!(
        log_text.contains("Processed 2 attachments\nWarning: skipped binary file\n  - bin.dat\n"),
        "unexpected log text: {log_text:?}"
    );
    assert!(log_text.contains("--- Exited (0) ---"));
    assert!(controls.log_button.has_css_class("based-scripts-warning"));
    // Status bar stats reflect the log buffer while Log view is active.
    let log_stats = stdout_tab.status.stats_text();
    assert_ne!(log_stats, stdout_stats);
    assert!(
        log_stats.contains("lines: 5"),
        "unexpected log stats: {log_stats:?}"
    );

    // Find (`Ctrl+F`) searches the Log buffer while Log view is active.
    assert!(window.lookup_simple_action("find").unwrap().is_enabled());
    window.lookup_simple_action("find").unwrap().activate(None);
    assert!(stdout_tab.search_bar.is_search_mode());
    stdout_tab.search_entry.set_text("skipped");
    let log_view = stdout_tab.process_log_view().unwrap();
    assert!(log_view.view.extra_menu().is_none());
    window.window.present();
    gtk::test_widget_wait_for_draw(&window.window);
    let clear_menu = log_view.context_menus.get().unwrap()[1].clone();
    clear_menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(1, 1, 1, 1)));
    crate::ui::popup_menu_popover(&clear_menu, None);
    wait_for(|| clear_menu.is_visible());
    wait_for(|| context_menu_model_button(clear_menu.upcast_ref(), "Clear").is_some());
    assert_popover_fits_vertically(window.window.upcast_ref(), clear_menu.upcast_ref());
    clear_menu.popdown();
    wait_for(|| !clear_menu.is_visible());
    wait_for(|| log_view.search_context.occurrences_count() == 1);
    assert!(stdout_tab.search_controls.match_count.text().contains("1"));

    // Toggling Log back off closes search, restores stdout stats, Save As, and
    // Markdown Preview, while keeping Log yellow.
    controls.log_button.set_active(false);
    assert!(!stdout_tab.process_log_active());
    assert_eq!(
        stdout_tab
            .page()
            .icon()
            .and_downcast::<gio::ThemedIcon>()
            .and_then(|icon| icon.names().first().map(|s| s.to_string()))
            .as_deref(),
        Some("emblem-system-symbolic")
    );
    assert!(!stdout_tab.search_bar.is_search_mode());
    assert_eq!(stdout_tab.status.stats_text(), stdout_stats);
    assert!(window.diff_button.is_sensitive());
    assert!(stdout_tab.markdown_eligible());
    assert!(controls.log_button.has_css_class("based-scripts-warning"));
    assert_eq!(stdout_tab.current_text(), "hello world\nline2\n");
    // Rerun icon is reduced to 12px (2px smaller than the 14px Log icon), and
    // the process tab header icon is reduced to 14px (2px smaller than 16px).
    assert!(
        controls
            .rerun_button
            .has_css_class("based-process-rerun-button")
    );
    let rerun_img = controls
        .rerun_button
        .child()
        .and_downcast::<gtk::Image>()
        .expect("rerun button should contain an icon image");
    assert_eq!(rerun_img.measure(gtk::Orientation::Horizontal, -1).0, 12);
    let log_img = controls
        .log_button
        .child()
        .and_downcast::<gtk::Image>()
        .expect("log button should contain an icon image");
    assert_eq!(log_img.measure(gtk::Orientation::Horizontal, -1).0, 14);
    let stdout_tab_widget = super::find_tab_widget(window.tab_bar.upcast_ref(), stdout_tab.page())
        .expect("process tab should have an AdwTab widget");
    assert!(stdout_tab_widget.has_css_class("based-process-tab"));
    let tab_icon_img = {
        let mut found = None;
        let mut child = stdout_tab_widget.first_child();
        while let Some(c) = child {
            if let Ok(img) = c.clone().downcast::<gtk::Image>() {
                found = Some(img);
                break;
            }
            child = c.next_sibling();
        }
        found.expect("AdwTab should contain a direct icon image child")
    };
    // `AdwTab`'s icon image has margin-start=4 and margin-end=2, so check
    // vertical measurement (unmargined) for the 14px icon size.
    assert_eq!(tab_icon_img.measure(gtk::Orientation::Vertical, -1).0, 14);
    assert_eq!(
        tab_icon_img.measure(gtk::Orientation::Horizontal, -1).0
            - tab_icon_img.margin_start()
            - tab_icon_img.margin_end(),
        14
    );

    // Save As on a finished process tab writes the file, detaches from the
    // script, unlocks editing, hides Log, and turns the header button into Create Baseline.
    let saved = dir.join("script-saved.md");
    window.save_as_path(&saved, None);
    assert!(!stdout_tab.is_process_tab());
    assert!(!stdout_tab_widget.has_css_class("based-process-tab"));
    assert!(stdout_tab.page().icon().is_none());
    assert!(!window.title_icon.get_visible());
    assert!(!controls.log_button.get_visible());
    assert!(!stdout_tab.flags.locked_read_only.get());
    assert!(!stdout_tab.flags.read_only.get());
    assert!(!stdout_tab.flags.dirty.get());
    assert!(stdout_tab.editor_view.is_editable());
    assert_eq!(window.window.title().as_deref(), Some("script-saved.md"));
    assert_eq!(window.diff_button.label().as_deref(), Some(CREATE_LABEL));
    assert_eq!(
        std::fs::read_to_string(&saved).unwrap(),
        "hello world\nline2\n"
    );

    // `output = stdout` script with ONLY `[log]` stderr lines on exit 0 shows a
    // neutral (non-yellow) Log button and no warning toast.
    *window.last_toast.borrow_mut() = None;
    let log_only_script = dir.join("stdout-log-only.sh");
    std::fs::write(
        &log_only_script,
        "#!/bin/sh\nprintf 'doc body\\n'\nprintf '[log] Processed 78 attachments\\n[log] (1 detail)\\n' >&2\n",
    )
    .unwrap();
    std::fs::set_permissions(&log_only_script, std::fs::Permissions::from_mode(0o700)).unwrap();
    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: log_only_script,
        preset_name: None,
        display_name: "Prompt Packer".to_string(),
        output_ext: Some("md".to_string()),
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(dir.to_path_buf()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Stdout,
        },
    });
    assert_eq!(window.tab_view.n_pages(), 2);
    let log_only_tab = window.active_tab();
    wait_for(|| !log_only_tab.is_process_running());
    assert!(!window.has_pending_stderr());
    assert!(window.last_toast.borrow().is_none());
    let log_controls = log_only_tab.status.process_controls().unwrap();
    assert!(log_controls.log_button.get_visible());
    assert!(
        !log_controls
            .log_button
            .has_css_class("based-scripts-warning")
    );
    assert_eq!(log_only_tab.current_text(), "doc body\n");
    assert!(
        log_only_tab
            .process_log_text()
            .contains("Processed 78 attachments\n(1 detail)\n--- Exited (0) ---")
    );

    // Clean `output = stdout` script with no stderr leaves Log hidden.
    let clean_script = dir.join("stdout-clean.sh");
    std::fs::write(&clean_script, "#!/bin/sh\nprintf 'col1\\tcol2\\n'\n").unwrap();
    std::fs::set_permissions(&clean_script, std::fs::Permissions::from_mode(0o700)).unwrap();
    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: clean_script,
        preset_name: None,
        display_name: "Tabbed".to_string(),
        output_ext: None,
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(dir.to_path_buf()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Stdout,
        },
    });
    assert_eq!(window.tab_view.n_pages(), 3);
    let clean_tab = window.active_tab();
    wait_for(|| !clean_tab.is_process_running());
    assert!(!window.has_pending_stderr());
    let clean_controls = clean_tab.status.process_controls().unwrap();
    assert!(!clean_controls.log_button.get_visible());
    assert_eq!(clean_tab.current_text(), "col1\tcol2\n");
    assert_eq!(clean_tab.process_save_ext(), "txt");

    // Non-zero exit on the active tab with empty stdout and stderr content
    // turns Log red, suppresses the toast, and auto-opens Log view.
    *window.last_toast.borrow_mut() = None;
    let fail_script = dir.join("stdout-fail.sh");
    std::fs::write(
        &fail_script,
        "#!/bin/sh\nprintf 'Error: boom\\n' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&fail_script, std::fs::Permissions::from_mode(0o700)).unwrap();
    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: fail_script,
        preset_name: None,
        display_name: "Failing Tool".to_string(),
        output_ext: None,
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(dir.to_path_buf()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Stdout,
        },
    });
    let fail_tab = window.active_tab();
    wait_for(|| !fail_tab.is_process_running());
    assert!(window.last_toast.borrow().is_none());
    assert!(fail_tab.process_log_active());
    let fail_controls = fail_tab.status.process_controls().unwrap();
    assert!(fail_controls.log_button.get_visible());
    assert!(
        fail_controls
            .log_button
            .has_css_class("based-scripts-error")
    );
    assert!(
        !fail_controls
            .log_button
            .has_css_class("based-scripts-warning")
    );
    assert_eq!(fail_controls.log_error_popover_text(), "Exited (1)");
    assert!(
        fail_tab
            .process_log_text()
            .contains("Error: boom\n--- Exited (1) ---")
    );

    // Background `output = stdout` tab writing unflagged stderr shows the
    // warning toast with "Show Log".
    *window.last_toast.borrow_mut() = None;
    let bg_warn_script = dir.join("stdout-bg-warn.sh");
    std::fs::write(
        &bg_warn_script,
        "#!/bin/sh\nsleep 0.15\nprintf 'bg warning\\n' >&2\n",
    )
    .unwrap();
    std::fs::set_permissions(&bg_warn_script, std::fs::Permissions::from_mode(0o700)).unwrap();
    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: bg_warn_script,
        preset_name: None,
        display_name: "Bg Warn".to_string(),
        output_ext: None,
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(dir.to_path_buf()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Stdout,
        },
    });
    let bg_tab = window.active_tab();
    window.tab_view.set_selected_page(clean_tab.page());
    wait_for(|| !bg_tab.is_process_running());
    assert_eq!(
        window
            .last_toast
            .borrow()
            .as_ref()
            .and_then(|toast| toast.title())
            .map(|title| title.to_string())
            .as_deref(),
        Some("⚠️  “Bg Warn” wrote to stderr")
    );
    assert_eq!(
        window
            .last_toast
            .borrow()
            .as_ref()
            .and_then(|toast| toast.button_label())
            .map(|label| label.to_string())
            .as_deref(),
        Some("Show Log")
    );
    window.window.destroy();
}

fn find_in_files_jump_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use std::cell::Cell;

    use super::{MatchQuery, SearchJump};

    let first = dir.join("search-a.txt");
    let second = dir.join("search-b.txt");
    let stale_file = dir.join("search-stale.txt");
    let tabbed = dir.join("search-tabbed.txt");
    std::fs::write(&first, "alpha\nbeta needle gamma\n").unwrap();
    std::fs::write(&second, "one\ntwo\nthree needle four\n").unwrap();
    std::fs::write(&stale_file, "unrelated text\nneedle\n").unwrap();
    std::fs::write(&tabbed, "needle\tphrase\n").unwrap();

    let stale = Rc::new(Cell::new(0));
    let jump = |line, column, text: &str| {
        let stale = stale.clone();
        SearchJump {
            line,
            column,
            query: Rc::new(MatchQuery::new(text.into(), true, true)),
            on_stale: Box::new(move || stale.set(stale.get() + 1)),
        }
    };

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    // Clicking a match opens the file in a tab (reusing initial empty untitled tab) and jumps.
    assert!(!window.open_search_match(&first, jump(2, 5, "needle")));
    assert_eq!(window.tab_view.n_pages(), 1);
    {
        let tab = window.active_tab();
        let (start, end) = tab.editor_buffer.selection_bounds().unwrap();
        assert_eq!(tab.editor_buffer.text(&start, &end, false), "needle");
        assert_eq!(start.line(), 1);
    }

    // Jumping to a second file opens a second tab.
    assert!(!window.open_search_match(&second, jump(3, 6, "needle")));
    assert_eq!(window.tab_view.n_pages(), 2);
    {
        let tab = window.active_tab();
        let (start, end) = tab.editor_buffer.selection_bounds().unwrap();
        assert_eq!(tab.editor_buffer.text(&start, &end, false), "needle");
        assert_eq!(start.line(), 2);
    }

    // Jumping back to an already-open file focuses its tab and returns true.
    assert!(window.open_search_match(&first, jump(1, 0, "alpha")));
    assert_eq!(window.tab_view.n_pages(), 2);
    {
        let tab = window.active_tab();
        let (start, end) = tab.editor_buffer.selection_bounds().unwrap();
        assert_eq!(tab.editor_buffer.text(&start, &end, false), "alpha");
    }
    assert_eq!(stale.get(), 0);

    // An edit to an open buffer invalidates the old position and is visible to dirty_open_buffers.
    {
        let tab = window.active_tab();
        tab.editor_buffer
            .insert(&mut tab.editor_buffer.start_iter(), "unrelated\n");
    }
    let dirty_map = super::dirty_open_buffers();
    assert!(dirty_map.contains_key(&first.canonicalize().unwrap()));
    let before_selection = window
        .active_tab()
        .editor_buffer
        .selection_bounds()
        .unwrap();
    assert!(!window.open_search_match(&first, jump(2, 5, "needle")));
    assert_eq!(
        window
            .active_tab()
            .editor_buffer
            .selection_bounds()
            .unwrap(),
        before_selection
    );
    assert_eq!(stale.get(), 1);

    // Unopened files must be validated against the text actually loaded too.
    assert!(!window.open_search_match(&stale_file, jump(1, 0, "needle")));
    assert_eq!(stale.get(), 2);
    assert!(
        window
            .active_tab()
            .editor_buffer
            .selection_bounds()
            .is_none()
    );
    assert_eq!(window.active_tab().editor_buffer.cursor_position(), 0);
    assert!(window.open_search_match(&stale_file, jump(2, 0, "needle")));

    // A tab in the match remains literal when the file is opened and selected.
    assert!(!window.open_search_match(&tabbed, jump(1, 0, "needle\tphrase")));
    assert_eq!(stale.get(), 2);
    assert!(window.window.visible_dialog().is_none());
    assert_eq!(window.current_text(), "needle\tphrase\n");
    let buffer = &window.active_tab().editor_buffer;
    let (start, end) = buffer.selection_bounds().unwrap();
    assert_eq!(buffer.text(&start, &end, false), "needle\tphrase");

    window.window.destroy();
}

fn tab_history_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use gtk::gdk::{Key, ModifierType as Mod};

    let pump = || {
        let context = gtk::glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
    };
    let activate = |window: &AppWindow, action: &str| {
        assert!(gtk::prelude::WidgetExt::activate_action(&window.window, action, None).is_ok());
    };

    let saved_path = dir.join("history-saved.txt");
    let other_path = dir.join("history-other.txt");
    std::fs::write(&saved_path, "first line\nsecond line\nthird line\n").unwrap();
    std::fs::write(&other_path, "alpha\nbeta\ngamma\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    pump();

    // Initially a single empty untitled tab has no history targets.
    assert!(
        !window
            .lookup_simple_action("nav-back")
            .unwrap()
            .is_enabled()
    );
    assert!(
        !window
            .lookup_simple_action("nav-forward")
            .unwrap()
            .is_enabled()
    );

    // Opening a file into the untouched empty untitled tab reuses it in place
    // without creating a phantom back entry.
    window.open_path_in_tab(&saved_path, true);
    let saved_tab = window.active_tab();
    assert_eq!(window.tab_view.n_pages(), 1);
    assert!(
        !window
            .lookup_simple_action("nav-back")
            .unwrap()
            .is_enabled()
    );

    // Place caret on line 2 of the saved file.
    {
        let iter = saved_tab.editor_buffer.iter_at_line_offset(1, 3).unwrap();
        saved_tab.editor_buffer.place_cursor(&iter);
    }
    // Moving within the same tab must not add a visit.
    {
        let iter = saved_tab.editor_buffer.iter_at_line_offset(2, 2).unwrap();
        saved_tab.editor_buffer.place_cursor(&iter);
    }
    assert!(
        !window
            .lookup_simple_action("nav-back")
            .unwrap()
            .is_enabled()
    );

    // Open an untitled tab and place its caret.
    let untitled_tab = window.new_tab_and_select();
    untitled_tab.editor_buffer.set_text("u1\nu2\nu3\n");
    {
        let iter = untitled_tab
            .editor_buffer
            .iter_at_line_offset(1, 1)
            .unwrap();
        untitled_tab.editor_buffer.place_cursor(&iter);
    }

    // Open a scratchpad and place its caret.
    window.open_scratchpad(Scratchpad::Red);
    let scratch_tab = window.active_tab();
    assert_eq!(scratch_tab.scratchpad.get(), Some(Scratchpad::Red));
    scratch_tab
        .editor_buffer
        .set_text("pad line 1\npad line 2\n");
    {
        let iter = scratch_tab.editor_buffer.iter_at_line_offset(1, 4).unwrap();
        scratch_tab.editor_buffer.place_cursor(&iter);
    }

    let saved_pos = saved_tab.editor_buffer.cursor_position();
    let untitled_pos = untitled_tab.editor_buffer.cursor_position();
    let scratch_pos = scratch_tab.editor_buffer.cursor_position();

    // Overlay buttons have no tooltips.
    assert!(
        window
            .tab_history_overlay
            .back_button
            .tooltip_text()
            .is_none()
    );
    assert!(
        window
            .tab_history_overlay
            .forward_button
            .tooltip_text()
            .is_none()
    );
    assert!(
        window
            .lookup_simple_action("nav-back")
            .unwrap()
            .is_enabled()
    );
    assert!(
        !window
            .lookup_simple_action("nav-forward")
            .unwrap()
            .is_enabled()
    );

    // The symbol shortcuts apply only while the overlay is requested and only
    // when there is history in the requested direction.
    let keys = named_key_controller(window.window.upcast_ref(), "based-tab-history-keys");
    let press =
        |key: Key, mods: Mod| keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods]);
    assert!(!window.tab_history_overlay.revealer.reveals_child());
    assert!(!press(Key::less, Mod::ALT_MASK | Mod::SHIFT_MASK));
    window.alt_keys.set((true, false));
    window.update_tab_history_overlay_visibility();
    assert!(window.tab_history_overlay.revealer.reveals_child());
    assert!(!press(Key::less, Mod::SHIFT_MASK));
    assert!(!press(Key::less, Mod::ALT_MASK | Mod::CONTROL_MASK));
    assert!(!press(Key::comma, Mod::ALT_MASK));
    assert!(!press(Key::greater, Mod::ALT_MASK | Mod::SHIFT_MASK));
    assert!(press(Key::less, Mod::ALT_MASK | Mod::SHIFT_MASK));
    assert_eq!(window.active_tab().id, untitled_tab.id);
    assert!(press(Key::greater, Mod::ALT_MASK));
    assert_eq!(window.active_tab().id, scratch_tab.id);
    window.alt_keys.set((false, false));
    window.update_tab_history_overlay_visibility();
    assert!(!window.tab_history_overlay.revealer.reveals_child());

    // Go Back twice: scratchpad -> untitled -> saved, preserving latest caret positions.
    activate(&window, "win.nav-back");
    assert_eq!(window.active_tab().id, untitled_tab.id);
    assert_eq!(untitled_tab.editor_buffer.cursor_position(), untitled_pos);

    activate(&window, "win.nav-back");
    assert_eq!(window.active_tab().id, saved_tab.id);
    assert_eq!(saved_tab.editor_buffer.cursor_position(), saved_pos);
    assert!(
        !window
            .lookup_simple_action("nav-back")
            .unwrap()
            .is_enabled()
    );
    assert!(
        window
            .lookup_simple_action("nav-forward")
            .unwrap()
            .is_enabled()
    );

    // Go Forward twice: saved -> untitled -> scratchpad.
    activate(&window, "win.nav-forward");
    assert_eq!(window.active_tab().id, untitled_tab.id);
    assert_eq!(untitled_tab.editor_buffer.cursor_position(), untitled_pos);

    activate(&window, "win.nav-forward");
    assert_eq!(window.active_tab().id, scratch_tab.id);
    assert_eq!(scratch_tab.editor_buffer.cursor_position(), scratch_pos);
    assert!(
        !window
            .lookup_simple_action("nav-forward")
            .unwrap()
            .is_enabled()
    );

    // Repeat with text selected and confirm Alt+Down line movement still works.
    {
        let start = scratch_tab.editor_buffer.start_iter();
        let end = scratch_tab.editor_buffer.iter_at_offset(3);
        scratch_tab.editor_buffer.select_range(&start, &end);
    }
    scratch_tab
        .editor_view
        .emit_by_name::<()>("move-lines", &[&true]);
    assert!(
        scratch_tab.current_text().starts_with("pad line 2"),
        "Alt-arrow line movement must still move the selected line"
    );
    activate(&window, "win.nav-back");
    assert_eq!(window.active_tab().id, untitled_tab.id);
    activate(&window, "win.nav-forward");
    assert_eq!(window.active_tab().id, scratch_tab.id);

    // Branching: go Back to untitled, then open another file -> forward history clears.
    activate(&window, "win.nav-back");
    assert_eq!(window.active_tab().id, untitled_tab.id);
    window.open_path_in_tab(&other_path, true);
    let other_tab = window.active_tab();
    assert!(
        !window
            .lookup_simple_action("nav-forward")
            .unwrap()
            .is_enabled()
    );
    assert!(
        window
            .lookup_simple_action("nav-back")
            .unwrap()
            .is_enabled()
    );

    // Diff Mode: put saved_tab into Diff Mode, verify history is unavailable while
    // active in Diff Mode and skipped when navigating from other tabs.
    let canonical_saved = saved_path.canonicalize().unwrap();
    store
        .write_for_canonical(&canonical_saved, "original baseline\n")
        .unwrap();
    window.tab_view.set_selected_page(saved_tab.page());
    window.start_diff_session_for(&saved_tab);
    assert!(saved_tab.diff_active());
    assert!(
        !window
            .lookup_simple_action("nav-back")
            .unwrap()
            .is_enabled()
    );
    assert!(
        !window
            .lookup_simple_action("nav-forward")
            .unwrap()
            .is_enabled()
    );
    assert!(!window.navigate_tab_history_back());
    assert!(!window.navigate_tab_history_forward());
    assert!(!window.tab_history_overlay.revealer.reveals_child());

    // Switch to other_tab (history: saved(diff) -> untitled -> other -> saved(diff) -> other).
    // Going back from other_tab must skip saved_tab (in Diff Mode) and land on untitled_tab.
    window.tab_view.set_selected_page(other_tab.page());
    assert_eq!(window.active_tab().id, other_tab.id);
    assert!(window.navigate_tab_history_back());
    assert_eq!(window.active_tab().id, untitled_tab.id);

    // Close untitled_tab (cleanly) and confirm navigation skips it without reopening.
    untitled_tab.flags.dirty.set(false);
    window.tab_view.set_selected_page(scratch_tab.page());
    window.tab_view.set_selected_page(other_tab.page());
    // History now has ... -> untitled_tab -> scratch_tab -> other_tab.
    // Force-close scratch_tab; going Back from other_tab skips closed scratch_tab.
    let mut close_state = window.close_state.get();
    close_state.replace_force_closing_tab(true);
    window.close_state.set(close_state);
    window.tab_view.close_page(scratch_tab.page());
    let mut close_state = window.close_state.get();
    close_state.replace_force_closing_tab(false);
    window.close_state.set(close_state);
    pump();
    assert!(window.tab_by_id(scratch_tab.id).is_none());
    assert!(window.navigate_tab_history_back());
    assert_eq!(window.active_tab().id, untitled_tab.id);
    assert!(window.tab_by_id(scratch_tab.id).is_none());

    window.window.destroy();
}

fn file_chooser_dialog_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let chooser_dir = dir.join("custom-chooser-smoke");
    let sub_dir = chooser_dir.join("sub-folder");
    let file_path = chooser_dir.join("hello.txt");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::fs::write(&file_path, "hello\n").unwrap();
    let canonical_dir = chooser_dir.canonicalize().unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());

    // 1. Open file chooser: entries load into the ListView, and Cancel closes it.
    let result: Rc<std::cell::RefCell<Option<Option<PathBuf>>>> =
        Rc::new(std::cell::RefCell::new(None));
    let result_cb = result.clone();
    let request = crate::ui::file_chooser_dialog::ChooserRequest::open_file("Open File")
        .initial_folder(Some(chooser_dir.clone()));
    let dialog =
        crate::ui::file_chooser_dialog::choose_file(&window.window, request, move |picked| {
            *result_cb.borrow_mut() = Some(picked);
        });
    wait_for(|| dialog.is_mapped());
    let content = dialog.child().unwrap();
    let list_view = widgets(&content)
        .into_iter()
        .find_map(|w| w.downcast::<gtk::ListView>().ok())
        .unwrap();
    wait_for(|| list_view.model().is_some_and(|m| m.n_items() == 2));

    let cancel_btn = widgets(&content)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.label().as_deref() == Some("Cancel"))
        .unwrap();
    cancel_btn.emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(*result.borrow(), Some(None));

    // 1b. With recent folders disabled, the Places sidebar omits the Recent
    // Folders section even if stored recent-folder state exists.
    let request = crate::ui::file_chooser_dialog::ChooserRequest::open_file("Open File")
        .initial_folder(Some(chooser_dir.clone()))
        .show_recent_folders(false);
    let dialog = crate::ui::file_chooser_dialog::choose_file(&window.window, request, |_| {});
    wait_for(|| dialog.is_mapped());
    let content = dialog.child().unwrap();
    let sidebar = widgets(&content)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::ListBox>().ok())
        .find(|list| list.has_css_class("navigation-sidebar"))
        .unwrap();
    let mut sidebar_labels = Vec::new();
    let mut row = sidebar.first_child();
    while let Some(current) = row {
        if let Ok(row) = current.clone().downcast::<gtk::ListBoxRow>()
            && let Some(child) = row.child()
        {
            for widget in widgets(&child) {
                if let Ok(label) = widget.downcast::<gtk::Label>() {
                    sidebar_labels.push(label.text().to_string());
                }
            }
        }
        row = current.next_sibling();
    }
    assert!(!sidebar_labels.iter().any(|label| label == "Recent Folders"));
    let cancel_btn = widgets(&content)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.label().as_deref() == Some("Cancel"))
        .unwrap();
    cancel_btn.emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());

    // 2. Select folder chooser: clicking Select returns the current folder.
    let folder_result: Rc<std::cell::RefCell<Option<Option<PathBuf>>>> =
        Rc::new(std::cell::RefCell::new(None));
    let folder_cb = folder_result.clone();
    let request = crate::ui::file_chooser_dialog::ChooserRequest::select_folder("Open Folder")
        .initial_folder(Some(chooser_dir.clone()));
    let dialog =
        crate::ui::file_chooser_dialog::choose_folder(&window.window, request, move |picked| {
            *folder_cb.borrow_mut() = Some(picked);
        });
    wait_for(|| dialog.is_mapped());
    let content = dialog.child().unwrap();
    let list_view = widgets(&content)
        .into_iter()
        .find_map(|w| w.downcast::<gtk::ListView>().ok())
        .unwrap();
    wait_for(|| list_view.model().is_some_and(|m| m.n_items() == 2));

    let select_btn = widgets(&content)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.label().as_deref() == Some("Select"))
        .unwrap();
    select_btn.emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(*folder_result.borrow(), Some(Some(canonical_dir)));

    // An overwrite prompt only authorizes the version seen before it opened.
    let written = Rc::new(Cell::new(false));
    let written_cb = written.clone();
    let request = crate::ui::file_chooser_dialog::ChooserRequest::save_file("Save As", true)
        .initial_folder(Some(chooser_dir))
        .initial_name(Some("hello.txt".to_string()));
    let dialog =
        crate::ui::file_chooser_dialog::choose_save(&window.window, request, move |picked| {
            picked.unwrap().write_with_meta("draft\n").unwrap();
            written_cb.set(true);
        });
    wait_for(|| dialog.is_mapped());
    let save_button = widgets(&dialog.child().unwrap())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.label().as_deref() == Some("Save"))
        .unwrap();
    wait_for(|| save_button.is_sensitive());
    let replace_dialog = || {
        save_button.emit_clicked();
        window
            .window
            .visible_dialog()
            .unwrap()
            .downcast::<adw::AlertDialog>()
            .unwrap()
    };
    let confirmation = replace_dialog();
    assert_eq!(
        confirmation.heading().as_deref(),
        Some("Replace existing file?")
    );
    std::fs::write(&file_path, "written elsewhere\n").unwrap();
    find_response_button(confirmation.upcast_ref(), "Replace")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().as_ref() == Some(&dialog));
    assert!(!written.get());
    assert_eq!(
        std::fs::read_to_string(&file_path).unwrap(),
        "written elsewhere\n"
    );
    find_response_button(replace_dialog().upcast_ref(), "Replace")
        .unwrap()
        .emit_clicked();
    wait_for(|| written.get() && window.window.visible_dialog().is_none());
    assert_eq!(std::fs::read_to_string(&file_path).unwrap(), "draft\n");

    window.window.destroy();
}

fn sort_tabs_alphabetically_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use crate::core::scratchpads::Scratchpad;

    let sort_dir = dir.join("sort-tabs-smoke");
    let sub_a = sort_dir.join("dir_a");
    let sub_b = sort_dir.join("dir_b");
    std::fs::create_dir_all(&sub_a).unwrap();
    std::fs::create_dir_all(&sub_b).unwrap();
    let zebra = sort_dir.join("zebra.txt");
    let alpha = sort_dir.join("Alpha.txt");
    let beta = sort_dir.join("beta.txt");
    let dup_b = sub_b.join("dup.txt");
    let dup_a = sub_a.join("dup.txt");
    for file in [&zebra, &alpha, &beta, &dup_b, &dup_a] {
        std::fs::write(file, "content\n").unwrap();
    }

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());

    let reorder_shortcuts = adw::TabViewShortcuts::CONTROL_SHIFT_PAGE_UP
        | adw::TabViewShortcuts::CONTROL_SHIFT_PAGE_DOWN;
    assert!(!window.behavior.borrow().clone().sort_tabs_alphabetically);
    assert!(window.tab_view.shortcuts().contains(reorder_shortcuts));

    // Open files, scratchpads, and plain untitled tabs out of order.
    window.open_path_in_tab(&zebra, false);
    let untitled_1 = window.new_tab_and_select();
    untitled_1.editor_buffer.insert_at_cursor("draft");
    window.open_scratchpad(Scratchpad::Violet);
    window.open_path_in_tab(&dup_b, false);
    window.open_path_in_tab(&alpha, false);
    window.open_scratchpad(Scratchpad::Red);
    window.open_path_in_tab(&beta, false);
    window.open_path_in_tab(&dup_a, false);
    let untitled_2 = window.new_tab_and_select();

    // Enable "Sort tabs alphabetically" via Manage App -> Behavior -> Tabs.
    window
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    let dialog = window.window.visible_dialog().unwrap();
    let stack = app_data_stack(&dialog);
    stack.set_visible_child_name("behavior");
    let page = stack.child_by_name("behavior").unwrap();
    let rows = widgets(&page);
    let sort_switch = rows
        .iter()
        .filter_map(|w| w.clone().downcast::<adw::SwitchRow>().ok())
        .find(|row| row.title() == "Sort tabs alphabetically")
        .unwrap();
    assert!(!sort_switch.is_active());
    sort_switch.set_active(true);
    assert!(window.behavior.borrow().clone().sort_tabs_alphabetically);
    assert!(!window.tab_view.shortcuts().intersects(reorder_shortcuts));

    let ordered_labels = || -> Vec<String> {
        window
            .ordered_tabs()
            .into_iter()
            .map(|tab| {
                if let Some(pad) = tab.scratchpad.get() {
                    pad.name().to_string()
                } else if let Some(path) = tab.canonical_path() {
                    let parent = path
                        .parent()
                        .and_then(|p| p.file_name())
                        .unwrap()
                        .to_string_lossy();
                    let name = path.file_name().unwrap().to_string_lossy();
                    format!("{parent}/{name}")
                } else {
                    format!("Untitled#{}", tab.id)
                }
            })
            .collect()
    };

    assert_eq!(
        ordered_labels(),
        vec![
            "Red Tab".to_string(),
            "Violet Tab".to_string(),
            "sort-tabs-smoke/Alpha.txt".to_string(),
            "sort-tabs-smoke/beta.txt".to_string(),
            "dir_a/dup.txt".to_string(),
            "dir_b/dup.txt".to_string(),
            "sort-tabs-smoke/zebra.txt".to_string(),
            format!("Untitled#{}", untitled_1.id),
            format!("Untitled#{}", untitled_2.id),
        ]
    );

    // Manual reorder is immediately snapped back while sorting is enabled.
    let alpha_tab = window.tab_for_open_path(&alpha).unwrap();
    window.tab_view.reorder_page(alpha_tab.page(), 0);
    assert_eq!(ordered_labels()[2], "sort-tabs-smoke/Alpha.txt".to_string());

    // Dirtying a tab does not change its sorted position.
    let beta_tab = window.tab_for_open_path(&beta).unwrap();
    beta_tab.editor_buffer.insert_at_cursor("edited ");
    assert!(beta_tab.flags.dirty.get());
    assert_eq!(ordered_labels()[3], "sort-tabs-smoke/beta.txt".to_string());

    // Renaming zebra.txt -> aardvark.txt moves it before Alpha.txt.
    let zebra_tab = window.tab_for_open_path(&zebra).unwrap();
    window.rename_file_for(&zebra_tab, "aardvark.txt");
    assert_eq!(
        ordered_labels()[2..4],
        [
            "sort-tabs-smoke/aardvark.txt".to_string(),
            "sort-tabs-smoke/Alpha.txt".to_string(),
        ]
    );

    // Opening a new file while sorted inserts it directly at its sorted slot
    // without triggering a page-reordered slide across the tab bar.
    window.tab_view.set_selected_page(alpha_tab.page());
    let mid = sort_dir.join("middle.txt");
    std::fs::write(&mid, "mid\n").unwrap();
    let reorders = Rc::new(std::cell::Cell::new(0usize));
    let reorders_cb = reorders.clone();
    let reorder_handler = window.tab_view.connect_page_reordered(move |_, _, _| {
        reorders_cb.set(reorders_cb.get() + 1);
    });
    window.open_path_in_tab(&mid, false);
    window.tab_view.disconnect(reorder_handler);
    assert_eq!(reorders.get(), 0);
    assert_eq!(
        ordered_labels()[7],
        "sort-tabs-smoke/middle.txt".to_string()
    );

    // Launching a streaming script also inserts its output tab directly at its
    // alphabetical slot without triggering page-reordered jostling, and stays
    // there once the script finishes.
    let job_script = sort_dir.join("beta-job.sh");
    std::fs::write(&job_script, "#!/bin/sh\necho ok\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&job_script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let proc_reorders = Rc::new(std::cell::Cell::new(0usize));
    let proc_reorders_cb = proc_reorders.clone();
    let proc_reorder_handler = window.tab_view.connect_page_reordered(move |_, _, _| {
        proc_reorders_cb.set(proc_reorders_cb.get() + 1);
    });
    window.launch_streaming_script(crate::ui::run_script_dialog::StreamingScriptLaunch {
        script_path: job_script,
        preset_name: None,
        display_name: "Beta Job".to_string(),
        output_ext: None,
        args: Vec::new(),
        env: Vec::new(),
        context: crate::core::scripts::InvocationContext {
            current_file: None,
            current_dir: Some(sort_dir.clone()),
            sandbox: crate::core::scripts::SandboxMode::None,
            output: crate::core::scripts::OutputMode::Mixed,
        },
    });
    let proc_tab = window.active_tab();
    assert!(proc_tab.is_process_tab());
    wait_for(|| !proc_tab.is_process_running());
    window.tab_view.disconnect(proc_reorder_handler);
    assert_eq!(proc_reorders.get(), 0);
    // "Beta Job" sorts between "Alpha.txt" (index 3) and "beta.txt" (index 5).
    assert_eq!(window.tab_view.page_position(proc_tab.page()), 4);
    assert_eq!(proc_tab.display_name(), "Beta Job");

    // Disabling re-enables reorder shortcuts and permits manual reordering.
    sort_switch.set_active(false);
    assert!(!window.behavior.borrow().clone().sort_tabs_alphabetically);
    assert!(window.tab_view.shortcuts().contains(reorder_shortcuts));
    window.tab_view.reorder_page(alpha_tab.page(), 0);
    assert_eq!(ordered_labels()[0], "sort-tabs-smoke/Alpha.txt".to_string());

    find_response_button(&page, "Close").unwrap().emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    window.window.destroy();
}

fn manage_app_keyboard_navigation_scenario(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    use gtk::gdk::{Key, ModifierType};
    use gtk::glib::Propagation;

    fn pump() {
        let ctx = gtk::glib::MainContext::default();
        while ctx.pending() {
            ctx.iteration(false);
        }
    }

    fn find_descendant(
        root: &impl IsA<gtk::Widget>,
        pred: impl Fn(&gtk::Widget) -> bool,
    ) -> Option<gtk::Widget> {
        let mut queue = vec![root.as_ref().clone()];
        let mut idx = 0;
        while idx < queue.len() {
            if pred(&queue[idx]) {
                return Some(queue[idx].clone());
            }
            let mut child = queue[idx].first_child();
            while let Some(w) = child {
                child = w.next_sibling();
                queue.push(w);
            }
            idx += 1;
        }
        None
    }

    // Add an orphan so the Baselines tab renders its filter controls row.
    let orphan_live = dir.join("baseline-header-nav-orphan.md");
    std::fs::write(&orphan_live, "live\n").unwrap();
    let orphan_live = orphan_live.canonicalize().unwrap();
    store.write_for_canonical(&orphan_live, "base\n").unwrap();
    std::fs::remove_file(&orphan_live).unwrap();
    let orphan_baseline = store.baseline_path_for_canonical(&orphan_live);

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    pump();

    window.window.set_focus_visible(false);
    window
        .window
        .lookup_action("manage-app")
        .unwrap()
        .activate(None);
    wait_for(|| window.window.visible_dialog().is_some());
    let dialog = window.window.visible_dialog().unwrap();
    let stack = app_data_stack(&dialog);
    let switcher = find_descendant(&dialog, |w| w.is::<gtk::StackSwitcher>())
        .unwrap()
        .downcast::<gtk::StackSwitcher>()
        .unwrap();
    let current_focus = || gtk::prelude::GtkWindowExt::focus(&window.window).unwrap();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|focus| focus.is_ancestor(&switcher))
    });
    pump();
    assert!(
        window.window.gets_focus_visible(),
        "opening a dialog should immediately show the focus outline"
    );

    let send = |key: Key, mods: ModifierType| -> Propagation {
        let focus = current_focus();
        let res =
            crate::ui::app_dialog::handle_navigation_key(&switcher, &stack, &focus, key, mods);
        pump();
        res
    };

    // Up on the tab header wraps to the bottom control (Close) while staying on
    // the active tab, and Down from Close wraps back to the active tab header.
    let initial_tab = current_focus();
    assert_eq!(send(Key::Up, ModifierType::empty()), Propagation::Stop);
    assert_eq!(
        current_focus()
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref(),
        Some("Close")
    );
    assert_eq!(stack.visible_child_name().as_deref(), Some("appearance"));
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert_eq!(current_focus(), initial_tab);

    // Left/Right on the tab header wrap across all three tabs.
    assert_eq!(send(Key::Right, ModifierType::empty()), Propagation::Stop);
    assert_eq!(stack.visible_child_name().as_deref(), Some("behavior"));
    assert_eq!(send(Key::Right, ModifierType::empty()), Propagation::Stop);
    assert_eq!(stack.visible_child_name().as_deref(), Some("baselines"));
    // The deferred scan replaces its placeholder with the rendered tab.
    let label_with = |prefix: &'static str| {
        find_descendant(&dialog, move |w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.text().starts_with(prefix))
        })
    };
    wait_for(|| label_with("Current document").is_some());
    assert_eq!(send(Key::Right, ModifierType::empty()), Propagation::Stop);
    assert_eq!(stack.visible_child_name().as_deref(), Some("appearance"));
    assert_eq!(current_focus(), initial_tab);

    // Left/Right move across the Baselines filter controls row, entering and
    // leaving the orphan path entry at the caret boundaries without trapping it.
    let focus_matches = |target: &gtk::Widget| {
        let focus = current_focus();
        focus == target.clone() || focus.is_ancestor(target)
    };
    stack.set_visible_child_name("baselines");
    pump();
    let baselines_page = stack.visible_child().unwrap();
    let button_with_label = |label: &'static str| {
        find_descendant(&baselines_page, move |w| {
            w.downcast_ref::<gtk::Button>()
                .and_then(|b| b.label())
                .as_deref()
                == Some(label)
        })
        .and_then(|w| w.downcast::<gtk::Button>().ok())
        .expect("baselines control button")
    };
    let select_all_btn = button_with_label("Select All");
    let folder_btn = button_with_label("Folder");
    let filter_entry = find_descendant(&baselines_page, |w| {
        w.downcast_ref::<gtk::Entry>()
            .is_some_and(|e| e.placeholder_text().as_deref() == Some("Filter orphan paths"))
    })
    .and_then(|w| w.downcast::<gtk::Entry>().ok())
    .expect("orphan filter entry");
    // Row-based Left/Right navigation relies on allocated bounds.
    wait_for(|| {
        let (Some(select_all), Some(folder)) = (
            select_all_btn.compute_bounds(&baselines_page),
            folder_btn.compute_bounds(&baselines_page),
        ) else {
            return false;
        };
        select_all.width() > 0.0
            && folder.width() > 0.0
            && select_all.y() < folder.y() + folder.height() - 2.0
            && folder.y() < select_all.y() + select_all.height() - 2.0
            && (select_all.x() + select_all.width() <= folder.x() + 2.0
                || folder.x() + folder.width() <= select_all.x() + 2.0)
    });
    filter_entry.set_text("orphan");
    pump();
    select_all_btn.grab_focus();
    pump();
    assert!(focus_matches(select_all_btn.upcast_ref()));

    // Select All -> Folder -> entry; entering from the left puts the caret at
    // the start, so Left immediately steps back to Folder.
    assert_eq!(send(Key::Right, ModifierType::empty()), Propagation::Stop);
    assert!(focus_matches(folder_btn.upcast_ref()));
    assert_eq!(send(Key::Right, ModifierType::empty()), Propagation::Stop);
    assert!(focus_matches(filter_entry.upcast_ref()));
    assert_eq!(send(Key::Left, ModifierType::empty()), Propagation::Stop);
    assert!(focus_matches(folder_btn.upcast_ref()));
    assert_eq!(send(Key::Right, ModifierType::empty()), Propagation::Stop);
    assert!(focus_matches(filter_entry.upcast_ref()));

    // Inside the text, Right stays in the entry; at the end it wraps to
    // Select All. Entering from the right puts the caret at the end, so Left
    // stays inside until the caret reaches the start.
    filter_entry.set_position(1);
    pump();
    assert_eq!(
        send(Key::Right, ModifierType::empty()),
        Propagation::Proceed
    );
    assert!(focus_matches(filter_entry.upcast_ref()));
    filter_entry.set_position(-1);
    pump();
    assert_eq!(send(Key::Right, ModifierType::empty()), Propagation::Stop);
    assert!(focus_matches(select_all_btn.upcast_ref()));
    assert_eq!(send(Key::Left, ModifierType::empty()), Propagation::Stop);
    assert!(focus_matches(filter_entry.upcast_ref()));
    assert_eq!(send(Key::Left, ModifierType::empty()), Propagation::Proceed);
    assert!(focus_matches(filter_entry.upcast_ref()));
    filter_entry.set_position(0);
    pump();
    assert_eq!(send(Key::Left, ModifierType::empty()), Propagation::Stop);
    assert!(focus_matches(folder_btn.upcast_ref()));

    filter_entry.set_text("");
    pump();
    initial_tab.grab_focus();
    stack.set_visible_child_name("appearance");
    pump();
    assert_eq!(current_focus(), initial_tab);

    // Ctrl+Down / Ctrl+Up scroll the active page even when focus is on the header.
    assert_eq!(
        send(Key::Down, ModifierType::CONTROL_MASK),
        Propagation::Stop
    );
    assert_eq!(send(Key::Up, ModifierType::CONTROL_MASK), Propagation::Stop);
    assert_eq!(current_focus(), initial_tab);

    // Down enters the Appearance tab at Font family (Apply is hidden while
    // unchanged), shows the focus ring, and Up returns to the tab header.
    window.window.set_focus_visible(false);
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert!(window.window.property::<bool>("focus-visible"));
    assert!(
        current_focus()
            .ancestor(gtk::Entry::static_type())
            .is_some()
            || current_focus().is::<gtk::Entry>()
    );
    assert_eq!(send(Key::Up, ModifierType::empty()), Propagation::Stop);
    assert_eq!(current_focus(), initial_tab);

    // Walk down Appearance: Font family -> Font size (+ / - step value,
    // Up/Down navigate rows) -> Highlight current line -> Themes -> Close.
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    let font_size = current_focus()
        .clone()
        .downcast::<gtk::SpinButton>()
        .ok()
        .or_else(|| {
            current_focus()
                .ancestor(gtk::SpinButton::static_type())
                .and_then(|w| w.downcast::<gtk::SpinButton>().ok())
        })
        .unwrap();
    let initial_size = font_size.value_as_int();
    assert_eq!(send(Key::plus, ModifierType::SHIFT_MASK), Propagation::Stop);
    assert_eq!(font_size.value_as_int(), initial_size + 1);
    assert_eq!(send(Key::minus, ModifierType::empty()), Propagation::Stop);
    assert_eq!(font_size.value_as_int(), initial_size);
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert_eq!(
        current_focus()
            .downcast_ref::<adw::SwitchRow>()
            .map(|r| r.title().to_string())
            .as_deref(),
        Some("Highlight current line")
    );
    // Walk through theme ActionRows (single focus stop each, no radio trap) to Close.
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    let first_theme = current_focus();
    assert!(first_theme.is::<adw::ActionRow>());
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    let second_theme = current_focus();
    assert!(second_theme.is::<adw::ActionRow>());
    assert_ne!(first_theme, second_theme);
    for _ in 0..20 {
        if current_focus()
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref()
            == Some("Close")
        {
            break;
        }
        assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    }
    assert_eq!(
        current_focus()
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref(),
        Some("Close")
    );
    // Up from Close returns into the Themes group (diagnostics label if present,
    // then the last theme row) instead of skipping PreferencesGroups.
    assert_eq!(send(Key::Up, ModifierType::empty()), Propagation::Stop);
    if current_focus().is::<gtk::Label>() {
        assert_eq!(send(Key::Up, ModifierType::empty()), Propagation::Stop);
    }
    assert!(current_focus().is::<adw::ActionRow>());

    // Switch to Behavior and walk across all PreferencesGroup boundaries.
    stack.set_visible_child_name("behavior");
    pump();
    let behavior_tab = find_descendant(&switcher, |w| {
        w.downcast_ref::<gtk::ToggleButton>()
            .is_some_and(gtk::ToggleButton::is_active)
    })
    .unwrap();
    behavior_tab.grab_focus();
    pump();

    let expected_titles = [
        "Remember session state",
        "Remember recent files and folders",
        "Sort tabs alphabetically",
        "Auto Indentation",
        "Indentation Character",
    ];
    for title in expected_titles {
        assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
        assert_eq!(
            current_focus()
                .downcast_ref::<adw::PreferencesRow>()
                .map(|r| r.title().to_string())
                .as_deref(),
            Some(title)
        );
    }
    // Down enters Spaces per Indent (SpinRow): +/- step its value, and Down
    // navigates through Tab Width -> Spell Check Language -> Scratchpad
    // autosave -> Close -> Behavior tab.
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    let spaces_row = current_focus()
        .clone()
        .downcast::<adw::SpinRow>()
        .ok()
        .or_else(|| {
            current_focus()
                .ancestor(adw::SpinRow::static_type())
                .and_then(|w| w.downcast::<adw::SpinRow>().ok())
        })
        .unwrap();
    let initial_spaces = spaces_row.value().round() as i32;
    assert_eq!(send(Key::plus, ModifierType::SHIFT_MASK), Propagation::Stop);
    assert_eq!(spaces_row.value().round() as i32, initial_spaces + 1);
    assert_eq!(send(Key::minus, ModifierType::empty()), Propagation::Stop);
    assert_eq!(spaces_row.value().round() as i32, initial_spaces);
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert!(
        current_focus()
            .ancestor(adw::SpinRow::static_type())
            .is_some()
            || current_focus().is::<adw::SpinRow>()
    );
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert_eq!(
        current_focus()
            .downcast_ref::<adw::ActionRow>()
            .map(|r| r.title().to_string())
            .as_deref(),
        Some("Spell Check Language")
    );
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert_eq!(
        current_focus()
            .downcast_ref::<adw::ComboRow>()
            .map(|r| r.title().to_string())
            .as_deref(),
        Some("Scratchpad autosave")
    );
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert_eq!(
        current_focus()
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref(),
        Some("Close")
    );
    // Make Restore Defaults sensitive so we can verify footer Left/Right wrap
    // and Down fallthrough from Restore Defaults -> Close -> Behavior tab.
    let restore_btn = find_descendant(&stack.visible_child().unwrap(), |w| {
        w.downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref()
            == Some("Restore Defaults")
    })
    .unwrap();
    restore_btn.set_sensitive(true);
    restore_btn.grab_focus();
    pump();
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert_eq!(
        current_focus()
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref(),
        Some("Close")
    );
    assert_eq!(send(Key::Right, ModifierType::empty()), Propagation::Stop);
    assert_eq!(
        current_focus()
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref(),
        Some("Restore Defaults")
    );
    assert_eq!(send(Key::Left, ModifierType::empty()), Propagation::Stop);
    assert_eq!(
        current_focus()
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref(),
        Some("Close")
    );
    assert_eq!(send(Key::Down, ModifierType::empty()), Propagation::Stop);
    assert_eq!(current_focus(), behavior_tab);
    assert_eq!(
        send(Key::ISO_Left_Tab, ModifierType::SHIFT_MASK),
        Propagation::Stop
    );
    assert_eq!(
        current_focus()
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .as_deref(),
        Some("Close")
    );
    // Ctrl+Tab / Ctrl+Shift+Tab switch tabs from inside a page.
    assert_eq!(
        send(Key::Tab, ModifierType::CONTROL_MASK),
        Propagation::Stop
    );
    assert_eq!(stack.visible_child_name().as_deref(), Some("baselines"));
    assert_eq!(
        send(
            Key::ISO_Left_Tab,
            ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK
        ),
        Propagation::Stop
    );
    assert_eq!(stack.visible_child_name().as_deref(), Some("behavior"));

    dialog.close();
    wait_for(|| window.window.visible_dialog().is_none());
    window.window.destroy();
    store.delete_baseline_path(&orphan_baseline).unwrap();
}

fn compare_files_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let compare_dir = dir.join("compare-files");
    std::fs::create_dir_all(&compare_dir).unwrap();
    let left_path = compare_dir.join("left.txt");
    let right_path = compare_dir.join("right.txt");
    std::fs::write(&left_path, "alpha\nbeta\n").unwrap();
    std::fs::write(&right_path, "alpha\ngamma\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());

    let controllers = window.window.observe_controllers();
    let keys = (0..controllers.n_items())
        .filter_map(|index| controllers.item(index))
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .find(|controller| controller.name().as_deref() == Some("based-diff-keys"))
        .unwrap();
    let press = |key: gtk::gdk::Key| {
        keys.emit_by_name::<bool>(
            "key-pressed",
            &[&key, &0u32, &gtk::gdk::ModifierType::empty()],
        )
    };

    // 1. Open Compare Files on two differing files.
    let compare_tab = window
        .open_file_pair_compare(&left_path, &right_path)
        .expect("compare tab should open");
    assert!(compare_tab.compare_review_active());
    let compare_state = compare_tab.compare.borrow().clone().unwrap();
    let weak_compare = Rc::downgrade(&compare_state);
    assert_eq!(compare_tab.display_name(), "left.txt | right.txt");
    {
        let diff_page = compare_state.diff_page.borrow();
        let exit_button = &diff_page.as_ref().unwrap().exit_button;
        assert!(exit_button.has_css_class("flat"));
        assert!(!exit_button.has_css_class("suggested-action"));
    }

    // Header Copy Selected Text targets the compare pane and selects all when
    // nothing is selected.
    window.copy_button.emit_clicked();
    let copied = gtk::glib::MainContext::default()
        .block_on(window.window.clipboard().read_text_future())
        .unwrap()
        .unwrap()
        .to_string();
    assert_eq!(copied, "alpha\nbeta\n");

    // 2. Accept All -> Confirm -> right file matches left and stays in Diff Mode.
    window.compare_accept_all_for(&compare_tab);
    window.compare_confirm_for(&compare_tab, None);
    assert_eq!(
        std::fs::read_to_string(&right_path).unwrap(),
        "alpha\nbeta\n"
    );
    assert!(compare_tab.compare_review_active());
    assert!(!compare_tab.has_accepted_diff());
    assert_toast(&window, ToastKind::Success, "Files are identical");
    {
        let diff_page = compare_state.diff_page.borrow();
        let exit_button = &diff_page.as_ref().unwrap().exit_button;
        assert!(exit_button.has_css_class("suggested-action"));
        assert!(!exit_button.has_css_class("flat"));
    }

    // 3. Swap Sides and unordered pair deduplication (including from an inactive tab).
    window.compare_swap_sides_for(&compare_tab);
    assert_eq!(compare_tab.display_name(), "right.txt | left.txt");
    let other_tab = window.new_tab_and_select();
    assert_ne!(window.active_tab().id, compare_tab.id);
    let tab_count = window.tabs.borrow().len();
    let dedup = window
        .open_file_pair_compare(&left_path, &right_path)
        .expect("deduplicated compare tab");
    assert_eq!(dedup.id, compare_tab.id);
    assert_eq!(window.active_tab().id, compare_tab.id);
    assert_eq!(window.tabs.borrow().len(), tab_count);
    window.tab_view.close_page(other_tab.page());
    drop(other_tab);
    window.compare_swap_sides_for(&compare_tab);
    assert_eq!(compare_tab.display_name(), "left.txt | right.txt");

    // 4. Refresh after external edit -> Accept All -> Esc -> Cancel keeps review open;
    //    Discard and Close closes the compare tab without modifying disk.
    std::fs::write(&left_path, "alpha\ndelta\n").unwrap();
    window.compare_refresh_for(&compare_tab);
    assert!(compare_tab.compare_review_active());
    window.compare_accept_all_for(&compare_tab);
    assert!(compare_tab.has_accepted_diff());

    // Dirty open editor tab for one compared file refuses Confirm without modifying disk.
    window.open_path_in_tab(&right_path, false);
    let right_tab = window.active_tab();
    assert_ne!(right_tab.id, compare_tab.id);
    right_tab.set_editor_text("unsaved edit\n");
    right_tab.flags.dirty.set(true);
    window.tab_view.set_selected_page(compare_tab.page());
    window.compare_confirm_for(&compare_tab, None);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        dialog.heading().as_deref(),
        Some("Unsaved changes in open tab")
    );
    find_response_button(dialog.upcast_ref(), "Close")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert_eq!(
        std::fs::read_to_string(&right_path).unwrap(),
        "alpha\nbeta\n"
    );

    // 5. Esc on standalone Compare Files tab with accepted changes prompts and closes tab.
    right_tab.flags.dirty.set(false);
    window.tab_view.close_page(right_tab.page());
    wait_for(|| window.tabs.borrow().iter().all(|t| t.id != right_tab.id));
    drop(right_tab);
    drop(dedup);
    drop(compare_state);
    assert!(press(gtk::gdk::Key::Escape));
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    find_response_button(dialog.upcast_ref(), "Discard and Close")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    drop(compare_tab);
    wait_for(|| weak_compare.strong_count() == 0);
    assert_eq!(
        std::fs::read_to_string(&right_path).unwrap(),
        "alpha\nbeta\n"
    );

    // 6. Comparing two identical files opens the comparison tab and shows a
    //    neutral "Files are identical" toast without a button.
    std::fs::write(&right_path, "alpha\ndelta\n").unwrap();
    let shown_tab = window
        .open_file_pair_compare(&left_path, &right_path)
        .expect("identical compare tab should open");
    assert!(shown_tab.compare_review_active());
    assert_eq!(shown_tab.display_name(), "left.txt | right.txt");
    assert_toast(&window, ToastKind::Info, "Files are identical");
    assert!(
        window
            .last_toast
            .borrow()
            .as_ref()
            .and_then(|t| t.button_label())
            .is_none()
    );
    window.tab_view.close_page(shown_tab.page());
    wait_for(|| !shown_tab.compare_review_active());
    drop(shown_tab);

    // 7. External change detection on active file comparison tabs:
    //    unchanged bytes with changed mtime are adopted silently; left, right,
    //    and both-side changes prompt with Keep / Reload; Keep re-prompts;
    //    Reload refreshes panes and discards accepted changes.
    std::fs::write(&left_path, "left-v1\n").unwrap();
    std::fs::write(&right_path, "right-v1\n").unwrap();
    let ext_tab = window
        .open_file_pair_compare(&left_path, &right_path)
        .expect("external-change compare tab should open");
    let ext_compare = ext_tab.compare.borrow().clone().unwrap();

    // Unchanged bytes with stale mtime: adopted silently, no dialog.
    ext_compare
        .left_mtime
        .set(Some(std::time::SystemTime::UNIX_EPOCH));
    window.check_external_for(&ext_tab, crate::core::pending::ExternalCheck::Focus);
    assert!(!ext_tab.flags.external_dialog_open.get());
    assert!(window.window.visible_dialog().is_none());
    assert_ne!(
        ext_compare.left_mtime.get(),
        Some(std::time::SystemTime::UNIX_EPOCH)
    );

    // Left file changed on disk: dialog prompts, Keep preserves text and re-prompts.
    std::fs::write(&left_path, "left-v2\n").unwrap();
    ext_compare
        .left_mtime
        .set(Some(std::time::SystemTime::UNIX_EPOCH));
    window.check_external_for(&ext_tab, crate::core::pending::ExternalCheck::Focus);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        dialog.heading().as_deref(),
        Some("Left file changed on disk")
    );
    assert_eq!(dialog.body(), "Reload it or keep version in memory?");
    assert!(!dialog.can_close());
    find_response_button(dialog.upcast_ref(), "Keep Current Text")
        .unwrap()
        .emit_clicked();
    wait_for(|| !ext_tab.flags.external_dialog_open.get());
    assert_eq!(
        ext_compare.original_left_text.borrow().as_str(),
        "left-v1\n"
    );

    // Both files changed on disk + accepted diff warning.
    window.compare_accept_all_for(&ext_tab);
    assert!(ext_compare.has_accepted_diff());
    std::fs::write(&right_path, "right-v2\n").unwrap();
    ext_compare
        .right_mtime
        .set(Some(std::time::SystemTime::UNIX_EPOCH));
    window.check_external_for(&ext_tab, crate::core::pending::ExternalCheck::Focus);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        dialog.heading().as_deref(),
        Some("Both files changed on disk")
    );
    assert!(dialog.body().contains("unconfirmed review changes"));
    find_response_button(dialog.upcast_ref(), "Reload from Disk")
        .unwrap()
        .emit_clicked();
    wait_for(|| !ext_tab.flags.external_dialog_open.get());
    assert!(!ext_compare.has_accepted_diff());
    assert_eq!(
        ext_compare.original_left_text.borrow().as_str(),
        "left-v2\n"
    );

    // Deleting the left file prompts to discard into the one-sided No file state.
    std::fs::remove_file(&left_path).unwrap();
    window.check_external_for(&ext_tab, crate::core::pending::ExternalCheck::Focus);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        dialog.heading().as_deref(),
        Some("Left file removed from disk")
    );
    assert_eq!(dialog.body(), "Discard it or keep version in memory?");
    find_response_button(dialog.upcast_ref(), "Discard")
        .unwrap()
        .emit_clicked();
    wait_for(|| !ext_tab.flags.external_dialog_open.get());
    assert!(matches!(
        ext_compare.review_target.borrow().as_ref(),
        Some(crate::core::review_target::ReviewTarget::FilePair {
            left_version: None,
            right_version: Some(_),
            ..
        })
    ));

    // Deleting the remaining right file prompts to close the standalone compare tab.
    std::fs::remove_file(&right_path).unwrap();
    window.check_external_for(&ext_tab, crate::core::pending::ExternalCheck::Focus);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        dialog.heading().as_deref(),
        Some("Right file removed from disk")
    );
    assert!(find_response_button(dialog.upcast_ref(), "Close Tab").is_some());
    find_response_button(dialog.upcast_ref(), "Close Tab")
        .unwrap()
        .emit_clicked();
    wait_for(|| !ext_tab.compare_review_active());
    drop(ext_compare);
    drop(ext_tab);

    window.window.destroy();
    std::fs::remove_dir_all(&compare_dir).unwrap();
}

fn folder_compare_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    use crate::core::folder_compare::CompareStatus;

    let root = dir.join("folder-compare");
    let left_dir = root.join("left");
    let right_dir = root.join("right");
    std::fs::create_dir_all(&left_dir).unwrap();
    std::fs::create_dir_all(&right_dir).unwrap();

    std::fs::create_dir_all(left_dir.join("empty-left")).unwrap();
    std::fs::write(left_dir.join("diff.txt"), "old\nnew\n").unwrap();
    std::fs::write(right_dir.join("diff.txt"), "old\nold\n").unwrap();
    std::fs::write(left_dir.join("same.txt"), "same\n").unwrap();
    std::fs::write(right_dir.join("same.txt"), "same\n").unwrap();
    std::fs::write(left_dir.join("only-left-a.txt"), "la\n").unwrap();
    std::fs::write(left_dir.join("only-left-b.txt"), "lb\n").unwrap();
    std::fs::write(right_dir.join("only-right.txt"), "r\n").unwrap();

    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());

    // 1. Open Folder Compare and wait for the background scan.
    let compare_tab = window
        .open_folder_pair_compare(&left_dir, &right_dir)
        .expect("folder compare tab should open");
    let compare_state = compare_tab.compare.borrow().clone().unwrap();
    let weak_compare = Rc::downgrade(&compare_state);
    assert_eq!(compare_tab.display_name(), "left | right");

    wait_for(|| compare_state.tree.borrow().is_some());
    {
        let tree = compare_state.tree.borrow();
        let tree = tree.as_ref().unwrap();
        assert_eq!(tree.counts.different, 1);
        assert_eq!(tree.counts.identical, 1);
        assert_eq!(tree.counts.left_only, 3);
        assert_eq!(tree.counts.right_only, 1);
    }

    // 2. Unordered pair deduplication focuses the existing tab even when another tab is active.
    let other_tab = window.new_tab_and_select();
    assert_ne!(window.active_tab().id, compare_tab.id);
    let tab_count = window.tabs.borrow().len();
    let dedup = window
        .open_folder_pair_compare(&right_dir, &left_dir)
        .expect("deduplicated folder compare tab");
    assert_eq!(dedup.id, compare_tab.id);
    assert_eq!(window.active_tab().id, compare_tab.id);
    assert_eq!(window.tabs.borrow().len(), tab_count);
    window.tab_view.close_page(other_tab.page());
    drop(other_tab);
    drop(dedup);

    // 3. Drill into differing file, Accept All, and Confirm -> refreshes tree row.
    window.open_folder_pair_file(&compare_tab, &compare_state, Path::new("diff.txt"));
    assert!(compare_tab.compare_review_active());
    window.compare_accept_all_for(&compare_tab);
    window.compare_confirm_for(&compare_tab, None);
    assert_eq!(
        std::fs::read_to_string(right_dir.join("diff.txt")).unwrap(),
        "old\nnew\n"
    );
    assert!(!compare_tab.compare_review_active());
    {
        let tree = compare_state.tree.borrow();
        let tree = tree.as_ref().unwrap();
        assert_eq!(tree.counts.different, 0);
        assert_eq!(tree.counts.identical, 2);
        let diff_node = tree
            .nodes
            .iter()
            .find(|n| n.rel_path == Path::new("diff.txt"))
            .unwrap();
        assert_eq!(diff_node.status, CompareStatus::Identical);
    }

    // 4. Swap Sides flips display name and one-sided counts.
    window.compare_swap_sides_for(&compare_tab);
    assert_eq!(compare_tab.display_name(), "right | left");
    {
        let tree = compare_state.tree.borrow();
        let tree = tree.as_ref().unwrap();
        assert_eq!(tree.counts.left_only, 1);
        assert_eq!(tree.counts.right_only, 3);
    }

    // 5. Verify flat-only UI (no Tree toggle, eye filter menu popover with
    // Identical/Different/Left Only/Right Only/Hidden checkmark rows, linked
    // copy buttons gated on list focus, visible Location header, pointer-cursor
    // sort headers, sorting, and inert folder row) plus focus restoration to the
    // list on the selected row.
    let page = compare_state.folder_page.borrow().clone().unwrap();
    let mut toggle_labels = Vec::new();
    let mut sort_headers = Vec::new();
    let mut linked_boxes = Vec::new();
    let mut filter_menu_btn = None;
    let mut stack: Vec<gtk::Widget> = vec![page.root.clone().upcast()];
    while let Some(w) = stack.pop() {
        if let Some(b) = w.downcast_ref::<gtk::Box>()
            && b.has_css_class("linked")
        {
            linked_boxes.push(b.clone());
        }
        if let Some(mb) = w.downcast_ref::<gtk::MenuButton>()
            && mb.icon_name().as_deref() == Some("view-reveal-symbolic")
        {
            filter_menu_btn = Some(mb.clone());
        } else if let Some(toggle) = w.downcast_ref::<gtk::ToggleButton>()
            && let Some(label) = toggle.label()
        {
            toggle_labels.push(label.to_string());
        } else if let Some(btn) = w.downcast_ref::<gtk::Button>()
            && btn.has_css_class("compare-sort-header")
        {
            sort_headers.push(btn.clone());
        }
        let mut child = w.first_child();
        while let Some(next) = child {
            child = next.next_sibling();
            stack.push(next);
        }
    }
    assert!(
        !toggle_labels.iter().any(|l| l == "Tree"),
        "Tree toggle must be removed; found toggles: {toggle_labels:?}"
    );
    let filter_menu_btn = filter_menu_btn.expect("eye filter menu button should exist");
    let filter_popover = filter_menu_btn
        .popover()
        .expect("filter menu button should have a popover");
    let mut filter_rows = Vec::new();
    let mut pstack: Vec<gtk::Widget> = vec![filter_popover.child().unwrap()];
    while let Some(w) = pstack.pop() {
        if let Some(btn) = w.downcast_ref::<gtk::Button>()
            && btn.has_css_class("based-tab-menu-check-row")
            && let Some(lbl) = btn
                .child()
                .and_then(|c| c.last_child())
                .and_downcast::<gtk::Label>()
        {
            filter_rows.push((lbl.text().to_string(), btn.clone()));
        }
        let mut c = w.last_child();
        while let Some(prev) = c {
            c = prev.prev_sibling();
            pstack.push(prev);
        }
    }
    let filter_row_labels: Vec<&str> = filter_rows.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        filter_row_labels,
        vec![
            "Identical",
            "Different",
            "Left Only",
            "Right Only",
            "Issues",
            "Hidden"
        ]
    );
    // Toggling all 5 status filters off shows the active-filter cue and empty-state Reset button.
    assert!(!filter_menu_btn.has_css_class("warning"));
    for (label, btn) in &filter_rows {
        if label != "Hidden" {
            btn.emit_clicked();
        }
    }
    assert!(filter_menu_btn.has_css_class("warning"));
    let reset_btn = {
        let mut found = None;
        let mut s: Vec<gtk::Widget> = vec![page.root.clone().upcast()];
        while let Some(w) = s.pop() {
            if let Some(btn) = w.downcast_ref::<gtk::Button>()
                && btn.label().as_deref() == Some("Reset filters")
            {
                found = Some(btn.clone());
                break;
            }
            let mut c = w.first_child();
            while let Some(next) = c {
                c = next.next_sibling();
                s.push(next);
            }
        }
        found.expect("Reset filters button should exist")
    };
    let list_stack = reset_btn
        .parent()
        .and_then(|b| b.parent())
        .and_downcast::<gtk::Stack>()
        .expect("empty state should live inside the overview Stack");
    assert_eq!(list_stack.visible_child_name().as_deref(), Some("empty"));
    assert!(reset_btn.is_visible());
    reset_btn.emit_clicked();
    assert!(!filter_menu_btn.has_css_class("warning"));
    assert_eq!(list_stack.visible_child_name().as_deref(), Some("list"));
    let (copy_left_btn, copy_right_btn) = linked_boxes
        .iter()
        .find_map(|b| {
            let first = b.first_child()?.downcast::<gtk::Button>().ok()?;
            let second = first.next_sibling()?.downcast::<gtk::Button>().ok()?;
            if first.icon_name().as_deref() == Some("go-previous-symbolic")
                && second.icon_name().as_deref() == Some("go-next-symbolic")
            {
                Some((first, second))
            } else {
                None
            }
        })
        .expect("linked copy-left/copy-right split button should exist");
    let left_only_file = compare_state
        .tree
        .borrow()
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| !n.is_dir() && n.status == CompareStatus::LeftOnly)
        .unwrap()
        .rel_path
        .clone();
    // Without list focus (no row has selection shading), both copy buttons stay disabled.
    gtk::prelude::GtkWindowExt::set_focus(&window.window, Some(&filter_menu_btn));
    assert!(!page.is_list_focused());
    assert!(page.select_rel_path(&left_only_file));
    assert!(!copy_left_btn.is_sensitive());
    assert!(!copy_right_btn.is_sensitive());
    // Once the list has focus, sensitivity follows the selected row's copy eligibility.
    page.focus_list();
    wait_for(|| page.is_list_focused());
    assert!(!copy_left_btn.is_sensitive());
    assert!(copy_right_btn.is_sensitive());
    assert!(page.select_rel_path(Path::new("same.txt")));
    assert!(!copy_left_btn.is_sensitive());
    assert!(!copy_right_btn.is_sensitive());
    let right_only_file = compare_state
        .tree
        .borrow()
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| !n.is_dir() && n.status == CompareStatus::RightOnly)
        .unwrap()
        .rel_path
        .clone();
    assert!(page.select_rel_path(&right_only_file));
    assert!(copy_left_btn.is_sensitive());
    assert!(!copy_right_btn.is_sensitive());
    assert_eq!(sort_headers.len(), 7, "all 7 sort headers should exist");
    for btn in &sort_headers {
        assert_eq!(
            btn.cursor().and_then(|c| c.name()).as_deref(),
            Some("pointer"),
            "sort header button should use pointer cursor"
        );
    }
    let location_header = sort_headers
        .iter()
        .find(|btn| {
            btn.child()
                .and_downcast::<gtk::Label>()
                .is_some_and(|l| l.text().starts_with("Location"))
        })
        .expect("Location header should exist");
    assert!(location_header.is_visible());
    location_header.emit_clicked();
    assert_eq!(
        page.view_state().sort_column,
        crate::core::folder_compare::CompareSortColumn::Location
    );
    assert_eq!(
        page.view_state().sort_direction,
        crate::core::trash::SortDirection::Ascending
    );
    location_header.emit_clicked();
    assert_eq!(
        page.view_state().sort_direction,
        crate::core::trash::SortDirection::Descending
    );

    // Empty one-sided folder rows open the read-only summary view without Swap Sides.
    let list_view = {
        let mut found = None;
        let mut s: Vec<gtk::Widget> = vec![page.root.clone().upcast()];
        while let Some(w) = s.pop() {
            if let Ok(lv) = w.clone().downcast::<gtk::ListView>() {
                found = Some(lv);
                break;
            }
            let mut c = w.first_child();
            while let Some(next) = c {
                c = next.next_sibling();
                s.push(next);
            }
        }
        found.expect("folder compare ListView should exist")
    };
    let row_count_before = list_view.model().unwrap().n_items();
    let folder_rel = Path::new("empty-left");
    assert!(page.select_rel_path(folder_rel));
    let folder_pos = list_view
        .model()
        .unwrap()
        .downcast::<gtk::MultiSelection>()
        .unwrap()
        .selection()
        .nth(0);
    list_view.emit_by_name::<()>("activate", &[&folder_pos]);
    assert!(compare_state.summary_active());
    assert!(!compare_tab.compare_review_active());
    assert!(!compare_tab.has_accepted_diff());
    assert_eq!(compare_state.title_prefix(), "⇄  ");
    {
        let summary_page = compare_state.summary_page.borrow().clone().unwrap();
        let (left_child, left_label, _) = summary_page.side_state(true);
        let (right_child, _, _) = summary_page.side_state(false);
        assert_eq!(left_child, "absent");
        assert_eq!(right_child, "summary");
        assert_eq!(left_label, "");
        assert_eq!(
            summary_page.left_action_button.label().as_deref(),
            Some("Copy to Left")
        );
        assert_eq!(
            summary_page.right_action_button.label().as_deref(),
            Some("Delete Folder")
        );
    }
    window.compare_close_review_for(&compare_tab);
    assert!(!compare_state.summary_active());
    assert_eq!(list_view.model().unwrap().n_items(), row_count_before);

    let target_rel = compare_state
        .tree
        .borrow()
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| !n.is_dir() && n.status == CompareStatus::RightOnly)
        .unwrap()
        .rel_path
        .clone();
    assert!(page.select_rel_path(&target_rel));
    page.focus_list();
    assert!(page.row_tooltip_suppression_smoke());
    wait_for(|| !window.window.visible_dialog().is_some());
    window.open_path_in_tab(&left_dir.join(&target_rel), false);
    let opened_tab = window.active_tab();
    assert_ne!(opened_tab.id, compare_tab.id);
    window.tab_view.set_selected_page(compare_tab.page());
    wait_for(|| page.is_list_focused());
    assert_eq!(
        page.selected_rel_path().as_deref(),
        Some(target_rel.as_path())
    );
    window.tab_view.close_page(opened_tab.page());
    drop(opened_tab);
    window.tab_view.set_selected_page(compare_tab.page());

    // 6. External change triggers staleness watcher (when window is active) and Refresh clears it.
    if window.window.is_active() {
        std::fs::write(left_dir.join("added-later.txt"), "new\n").unwrap();
        wait_for(|| page.is_stale());
        window.compare_refresh_for(&compare_tab);
        wait_for(|| compare_state.scan_cancel.borrow().is_none() && !page.is_stale());
        let tree = compare_state.tree.borrow();
        let tree = tree.as_ref().unwrap();
        assert_eq!(tree.counts.right_only, 4);
    }
    drop(page);

    // 7. Close releases compare tab state cleanly.
    // Exercise opening a one-sided file: explicit side actions replace Swap Sides & staging.
    let one_sided_rel = compare_state
        .tree
        .borrow()
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| !n.is_dir() && n.status == CompareStatus::RightOnly)
        .unwrap()
        .rel_path
        .clone();
    window.open_folder_pair_file(&compare_tab, &compare_state, &one_sided_rel);
    assert!(compare_tab.compare_review_active());
    {
        let diff_page = compare_state.diff_page.borrow().clone().unwrap();
        assert!(!diff_page.swap_button.is_visible());
        assert!(diff_page.left_side_button.is_visible());
        assert!(diff_page.right_side_button.is_visible());
        assert_eq!(
            diff_page.left_side_button.label().as_deref(),
            Some("Copy to Left")
        );
        assert_eq!(
            diff_page.right_side_button.label().as_deref(),
            Some("Delete File")
        );
    }
    // Delete File opens a Move to Trash confirmation; Cancel keeps both view and file.
    window.compare_right_side_action_for(&compare_tab);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let trash_dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(trash_dialog.heading().as_deref(), Some("Delete File"));
    assert!(find_response_button(trash_dialog.upcast_ref(), "Move to Trash").is_some());
    find_response_button(trash_dialog.upcast_ref(), "Cancel")
        .unwrap()
        .emit_clicked();
    wait_for(|| window.window.visible_dialog().is_none());
    assert!(compare_tab.compare_review_active());
    assert!(!compare_tab.has_accepted_diff());
    // Right arrow does nothing on a RightOnly file (Delete File is destructive).
    let diff_keys = named_key_controller(window.window.upcast_ref(), "based-diff-keys");
    let press_diff_key = |key: gdk::Key| {
        diff_keys.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()])
    };
    assert!(press_diff_key(gdk::Key::Right));
    assert!(compare_tab.compare_review_active());
    assert!(window.window.visible_dialog().is_none());
    // Left arrow triggers non-destructive Copy to Left and returns to overview.
    assert!(press_diff_key(gdk::Key::Left));
    wait_for(|| {
        !compare_tab.compare_review_active() && compare_state.copy_in_flight.borrow().is_empty()
    });
    assert!(right_dir.join(&one_sided_rel).is_file());
    assert!(left_dir.join(&one_sided_rel).is_file());

    // Type mismatch (file vs folder) opens summary view with Overwrite side actions.
    let mismatch_rel = Path::new("mismatch-entry");
    let cur_left = compare_state.left.borrow().clone();
    let cur_right = compare_state.right.borrow().clone();
    std::fs::create_dir_all(cur_left.join(mismatch_rel)).unwrap();
    std::fs::write(cur_right.join(mismatch_rel), "from-right\n").unwrap();
    window.open_folder_pair_summary(&compare_tab, &compare_state, mismatch_rel);
    assert!(compare_state.summary_active());
    assert!(!compare_tab.has_accepted_diff());
    {
        let summary_page = compare_state.summary_page.borrow().clone().unwrap();
        assert_eq!(summary_page.side_state(true).1, "Folder");
        assert_eq!(summary_page.side_state(false).1, "File");
        assert!(
            !summary_page
                .side_state(false)
                .2
                .iter()
                .any(|l| l.starts_with("Modified:"))
        );
        assert_eq!(
            summary_page.left_action_button.label().as_deref(),
            Some("Overwrite Left Side")
        );
        assert_eq!(
            summary_page.right_action_button.label().as_deref(),
            Some("Overwrite Right Side")
        );
    }
    // F5 refreshes the active summary view from disk.
    std::fs::write(cur_right.join(mismatch_rel), "longer-from-right\n").unwrap();
    assert!(press_diff_key(gdk::Key::F5));
    assert!(compare_state.summary_active());
    {
        let summary_page = compare_state.summary_page.borrow().clone().unwrap();
        assert!(
            summary_page
                .side_state(false)
                .2
                .iter()
                .any(|l| l.contains("18 B"))
        );
    }
    // Overwrite Right Side (folder over file) prompts confirmation and replaces on disk.
    window.compare_right_side_action_for(&compare_tab);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let overwrite_dialog = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        overwrite_dialog.heading().as_deref(),
        Some("Overwrite existing file?")
    );
    find_response_button(overwrite_dialog.upcast_ref(), "Overwrite")
        .unwrap()
        .emit_clicked();
    wait_for(|| {
        !compare_state.summary_active() && compare_state.copy_in_flight.borrow().is_empty()
    });
    assert!(cur_right.join(mismatch_rel).is_dir());

    // 8. In Folder Compare review, deleting one side and choosing Discard switches to No file,
    // and deleting the remaining side offers Close Review to return to the tree.
    let fc_rel = Path::new("removed-in-review.txt");
    let cur_left = compare_state.left.borrow().clone();
    let cur_right = compare_state.right.borrow().clone();
    std::fs::write(cur_left.join(fc_rel), "l\n").unwrap();
    std::fs::write(cur_right.join(fc_rel), "r\n").unwrap();
    window.open_folder_pair_file(&compare_tab, &compare_state, fc_rel);
    assert!(compare_tab.compare_review_active());
    std::fs::remove_file(cur_right.join(fc_rel)).unwrap();
    window.check_external_for(&compare_tab, crate::core::pending::ExternalCheck::Focus);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let fc_removed = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert_eq!(
        fc_removed.heading().as_deref(),
        Some("Right file removed from disk")
    );
    assert_eq!(fc_removed.body(), "Discard it or keep version in memory?");
    find_response_button(fc_removed.upcast_ref(), "Discard")
        .unwrap()
        .emit_clicked();
    wait_for(|| !compare_tab.flags.external_dialog_open.get());
    assert!(matches!(
        compare_state.review_target.borrow().as_ref(),
        Some(crate::core::review_target::ReviewTarget::FilePair {
            left_version: Some(_),
            right_version: None,
            ..
        })
    ));
    std::fs::remove_file(cur_left.join(fc_rel)).unwrap();
    window.check_external_for(&compare_tab, crate::core::pending::ExternalCheck::Focus);
    wait_for(|| {
        window
            .window
            .visible_dialog()
            .is_some_and(|d| d.is_mapped())
    });
    let fc_close = window
        .window
        .visible_dialog()
        .unwrap()
        .downcast::<adw::AlertDialog>()
        .unwrap();
    assert!(find_response_button(fc_close.upcast_ref(), "Close Review").is_some());
    find_response_button(fc_close.upcast_ref(), "Close Review")
        .unwrap()
        .emit_clicked();
    wait_for(|| !compare_tab.flags.external_dialog_open.get());
    assert!(!compare_tab.compare_review_active());

    // 9. Multi-select CSS class and batch copy seam (cancel, overlap reject, partial failure).
    let cur_left = compare_state.left.borrow().clone();
    let cur_right = compare_state.right.borrow().clone();
    let b_copy = PathBuf::from("batch-copy.txt");
    let b_replace = PathBuf::from("batch-replace.txt");
    let b_missing = PathBuf::from("batch-missing.txt");
    std::fs::write(cur_left.join(&b_copy), "new\n").unwrap();
    std::fs::write(cur_left.join(&b_replace), "updated\n").unwrap();
    std::fs::write(cur_right.join(&b_replace), "old\n").unwrap();
    window.compare_refresh_for(&compare_tab);
    wait_for(|| compare_state.scan_cancel.borrow().is_none());

    let folder_page = compare_state.folder_page.borrow().clone().unwrap();
    assert!(folder_page.select_rel_path(&b_copy));
    assert!(!folder_page.has_multi_select_class_for_test());
    // Ctrl-toggle and Space on the sole selected row outside multi-select are no-ops.
    assert!(folder_page.ctrl_toggle_rel_path_for_test(&b_copy));
    assert!(!folder_page.has_multi_select_class_for_test());
    assert_eq!(
        folder_page.selected_rel_paths_for_test(),
        vec![b_copy.clone()]
    );
    folder_page.space_toggle_for_test();
    assert!(!folder_page.has_multi_select_class_for_test());
    assert_eq!(
        folder_page.selected_rel_paths_for_test(),
        vec![b_copy.clone()]
    );
    // Tab / Shift+Tab leave list focus to the expected adjacent controls.
    folder_page.focus_list_for_test();
    assert!(folder_page.is_list_focused());
    folder_page.leave_list_focus_for_test(true);
    assert!(!folder_page.is_list_focused());
    assert!(folder_page.focused_widget_is_left_entry_for_test());
    folder_page.focus_list_for_test();
    assert!(folder_page.is_list_focused());
    folder_page.leave_list_focus_for_test(false);
    assert!(!folder_page.is_list_focused());
    assert!(folder_page.focused_widget_is_header_for_test());

    assert!(folder_page.ctrl_toggle_rel_path_for_test(&b_replace));
    assert!(folder_page.has_multi_select_class_for_test());
    assert_eq!(
        folder_page.selected_rel_paths_for_test(),
        vec![b_copy.clone(), b_replace.clone()]
    );

    let planned = vec![
        super::folder_compare_actions::PlannedBatchItem {
            rel_path: b_copy.clone(),
            replace: false,
        },
        super::folder_compare_actions::PlannedBatchItem {
            rel_path: b_missing.clone(),
            replace: false,
        },
        super::folder_compare_actions::PlannedBatchItem {
            rel_path: b_replace.clone(),
            replace: true,
        },
    ];
    // Cancel leaves files untouched.
    assert!(!window.start_planned_batch(
        &compare_tab,
        &compare_state,
        true,
        planned.clone(),
        false
    ));
    assert!(!cur_right.join(&b_copy).exists());
    assert_eq!(
        std::fs::read_to_string(cur_right.join(&b_replace)).unwrap(),
        "old\n"
    );

    // Execute batch; overlapping second batch is rejected immediately.
    assert!(window.start_planned_batch(&compare_tab, &compare_state, true, planned.clone(), true));
    assert!(!window.start_planned_batch(&compare_tab, &compare_state, true, planned, true));
    wait_for(|| {
        compare_state.active_batch.borrow().is_none()
            && compare_state.copy_in_flight.borrow().is_empty()
    });
    // Dismiss the collected-failures dialog if shown.
    if let Some(d) = window.window.visible_dialog() {
        d.close();
    }
    wait_for(|| compare_state.scan_cancel.borrow().is_none());
    assert_eq!(
        std::fs::read_to_string(cur_right.join(&b_copy)).unwrap(),
        "new\n"
    );
    assert_eq!(
        std::fs::read_to_string(cur_right.join(&b_replace)).unwrap(),
        "updated\n"
    );
    // Selection survived the final rescan by relative path.
    assert_eq!(
        folder_page.selected_rel_paths_for_test(),
        vec![b_copy.clone(), b_replace]
    );

    // Hybrid Select Same context menu: pointer cell hit + keyboard submenu.
    folder_page.select_group_hybrid_menu_smoke(&b_copy);
    wait_for(|| folder_page.is_list_focused());

    // 10. Tab-header menu (Alt+right-click / Alt+Menu) across Folder Compare
    // content surfaces and summary/one-sided focus restoration.
    let saved_other_path = root.join("saved-other.txt");
    std::fs::write(&saved_other_path, "other\n").unwrap();
    window.open_path_in_tab(&saved_other_path, false);
    let saved_other_tab = window.active_tab();
    assert_ne!(saved_other_tab.id, compare_tab.id);
    window.tab_view.set_selected_page(compare_tab.page());
    wait_for(|| window.active_tab().id == compare_tab.id);

    let summary_dir_rel = PathBuf::from("summary-only-left");
    let right_only_rel = PathBuf::from("right-only-tab-menu.txt");
    std::fs::create_dir_all(cur_left.join(&summary_dir_rel)).unwrap();
    std::fs::write(cur_right.join(&right_only_rel), "right only text\n").unwrap();
    window.compare_refresh_for(&compare_tab);
    wait_for(|| compare_state.scan_cancel.borrow().is_none());

    let tab_menu_shortcut =
        named_key_controller(window.tab_view.upcast_ref(), "based-tab-menu-shortcut");
    let press_tab_shortcut = |key: gdk::Key, mods: gdk::ModifierType| {
        tab_menu_shortcut.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods])
    };
    let center_in_tab_view = |widget: &gtk::Widget| {
        let bounds = widget.compute_bounds(&window.tab_view).unwrap();
        (
            f64::from(bounds.x() + bounds.width() / 2.0),
            f64::from(bounds.y() + bounds.height() / 2.0),
        )
    };
    let hide_tab_menu = || {
        window.tab_popover.popdown();
        wait_for(|| !window.tab_popover.is_visible());
    };
    let assert_tab_menu_at_view_point = |x: f64, y: f64| {
        let expected = window
            .tab_view
            .compute_point(
                &window.toolbar_view,
                &gtk::graphene::Point::new(x as f32, y as f32),
            )
            .unwrap();
        assert_eq!(window.tab_popover_tab_id.get(), Some(compare_tab.id));
        assert!(!window.tab_popover.has_arrow());
        assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
        let (has_rect, rect) = window.tab_popover.pointing_to();
        assert!(has_rect);
        assert_eq!(rect.x(), expected.x().round() as i32);
        assert_eq!(rect.y(), expected.y().round() as i32);
    };

    // Overview row Alt+right-click opens the tab menu (not the row menu).
    assert!(folder_page.select_rel_path(&b_copy));
    folder_page.focus_list();
    wait_for(|| {
        folder_page.is_list_focused()
            && folder_page
                .row_widget_for_rel_path_for_test(&b_copy)
                .and_then(|w| w.compute_bounds(&window.tab_view))
                .is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
    });
    let row_widget = folder_page
        .row_widget_for_rel_path_for_test(&b_copy)
        .unwrap();
    let (row_x, row_y) = center_in_tab_view(&row_widget);
    assert!(window.open_active_tab_menu_at_view_point(row_x, row_y));
    wait_for(|| window.tab_popover.is_visible());
    assert_tab_menu_at_view_point(row_x, row_y);
    assert!(!folder_page.has_visible_row_popover_for_test());
    hide_tab_menu();
    wait_for(|| folder_page.is_list_focused());

    // Overview blank list area below rows opens the tab menu.
    let list_stack = folder_page.list_stack_for_test().clone();
    let stack_bounds = list_stack.compute_bounds(&window.tab_view).unwrap();
    let blank_x = f64::from(stack_bounds.x() + stack_bounds.width() / 2.0);
    let blank_y = f64::from(stack_bounds.y() + stack_bounds.height() - 12.0);
    assert!(window.open_active_tab_menu_at_view_point(blank_x, blank_y));
    wait_for(|| window.tab_popover.is_visible());
    assert_tab_menu_at_view_point(blank_x, blank_y);
    hide_tab_menu();

    // Overview empty-state panel opens the tab menu when all rows are filtered out.
    folder_page.set_all_status_filters_for_test(false);
    wait_for(|| list_stack.visible_child_name().as_deref() == Some("empty"));
    let (empty_x, empty_y) = center_in_tab_view(list_stack.upcast_ref());
    assert!(window.open_active_tab_menu_at_view_point(empty_x, empty_y));
    wait_for(|| window.tab_popover.is_visible());
    assert_tab_menu_at_view_point(empty_x, empty_y);
    hide_tab_menu();
    folder_page.set_all_status_filters_for_test(true);
    wait_for(|| list_stack.visible_child_name().as_deref() == Some("list"));

    // Overview non-content chrome (path bar, filter bar, column headers) is excluded.
    for excluded in [
        folder_page
            .left_entry_for_test()
            .upcast_ref::<gtk::Widget>(),
        folder_page
            .filter_button_for_test()
            .upcast_ref::<gtk::Widget>(),
        folder_page
            .header_button_for_test()
            .upcast_ref::<gtk::Widget>(),
    ] {
        let (ex, ey) = center_in_tab_view(excluded);
        assert!(!window.open_active_tab_menu_at_view_point(ex, ey));
        assert!(!window.tab_popover.is_visible());
    }

    // Overview Alt+Menu opens the tab menu while list has focus, and ignores path bar focus.
    assert!(folder_page.select_rel_path(&b_copy));
    folder_page.focus_list();
    wait_for(|| folder_page.is_list_focused());
    assert!(!press_tab_shortcut(
        gdk::Key::Menu,
        gdk::ModifierType::empty()
    ));
    assert!(!window.tab_popover.is_visible());
    window.alt_keys.set((true, false));
    assert!(press_tab_shortcut(
        gdk::Key::Menu,
        gdk::ModifierType::ALT_MASK
    ));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(compare_tab.id));
    assert_eq!(window.alt_keys.get(), (false, false));
    assert!(!window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
    hide_tab_menu();
    wait_for(|| folder_page.is_list_focused());

    folder_page.left_entry_for_test().grab_focus();
    wait_for(|| !folder_page.is_list_focused());
    assert!(!press_tab_shortcut(
        gdk::Key::Menu,
        gdk::ModifierType::ALT_MASK
    ));
    assert!(!window.tab_popover.is_visible());

    // Summary view: Alt+right-click over either pane opens the tab menu, toolbar/headers are
    // excluded, Alt+Menu works on summary root (and ignores toolbar focus), and closing the
    // popover restores focus to summary root rather than the hidden overview list.
    window.open_folder_pair_summary(&compare_tab, &compare_state, &summary_dir_rel);
    assert!(compare_state.summary_active());
    let summary_page = compare_state.summary_page.borrow().clone().unwrap();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(summary_page.root.clone().upcast::<gtk::Widget>())
            && summary_page
                .pane_stack_for_test(true)
                .compute_bounds(&window.tab_view)
                .is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
    });
    for is_left in [true, false] {
        let (sx, sy) = center_in_tab_view(summary_page.pane_stack_for_test(is_left).upcast_ref());
        assert!(window.open_active_tab_menu_at_view_point(sx, sy));
        wait_for(|| window.tab_popover.is_visible());
        assert_tab_menu_at_view_point(sx, sy);
        hide_tab_menu();
        wait_for(|| {
            gtk::prelude::GtkWindowExt::focus(&window.window)
                == Some(summary_page.root.clone().upcast::<gtk::Widget>())
        });
        assert!(!folder_page.is_list_focused());
    }
    for excluded in [
        summary_page.close_button.upcast_ref::<gtk::Widget>(),
        summary_page
            .pane_title_for_test(true)
            .upcast_ref::<gtk::Widget>(),
    ] {
        let (ex, ey) = center_in_tab_view(excluded);
        assert!(!window.open_active_tab_menu_at_view_point(ex, ey));
        assert!(!window.tab_popover.is_visible());
    }
    assert!(press_tab_shortcut(
        gdk::Key::Menu,
        gdk::ModifierType::ALT_MASK
    ));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(compare_tab.id));
    assert!(!window.tab_popover.has_arrow());
    assert_eq!(window.tab_popover.halign(), gtk::Align::Start);
    hide_tab_menu();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(summary_page.root.clone().upcast::<gtk::Widget>())
    });
    assert!(!folder_page.is_list_focused());

    summary_page.close_button.grab_focus();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(summary_page.close_button.clone().upcast::<gtk::Widget>())
    });
    assert!(!press_tab_shortcut(
        gdk::Key::Menu,
        gdk::ModifierType::ALT_MASK
    ));
    assert!(!window.tab_popover.is_visible());
    drop(summary_page);
    window.compare_close_review_for(&compare_tab);
    assert!(!compare_state.summary_active());

    // One-sided review: left pane shows "No file" absent StatusPage; right pane holds the file.
    // Focus lands on the visible right pane, Alt+right-click works over the absent pane,
    // non-content chrome stays excluded, and closing restores focus to the visible right pane.
    window.open_folder_pair_file(&compare_tab, &compare_state, &right_only_rel);
    assert!(compare_state.review_active());
    let diff_page = compare_state.diff_page.borrow().clone().unwrap();
    assert_eq!(
        diff_page
            .pane_stack_for_test(true)
            .visible_child_name()
            .as_deref(),
        Some("absent")
    );
    let right_view = diff_page.active_right_view().clone();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(right_view.clone().upcast::<gtk::Widget>())
            && diff_page
                .pane_stack_for_test(true)
                .compute_bounds(&window.tab_view)
                .is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
    });
    let (ax, ay) = center_in_tab_view(diff_page.pane_stack_for_test(true).upcast_ref());
    assert!(window.open_active_tab_menu_at_view_point(ax, ay));
    wait_for(|| window.tab_popover.is_visible());
    assert_tab_menu_at_view_point(ax, ay);
    hide_tab_menu();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(right_view.clone().upcast::<gtk::Widget>())
    });

    for excluded in [
        diff_page.exit_button.upcast_ref::<gtk::Widget>(),
        diff_page
            .pane_title_for_test(true)
            .upcast_ref::<gtk::Widget>(),
        diff_page
            .pane_status_for_test(false)
            .upcast_ref::<gtk::Widget>(),
    ] {
        let (ex, ey) = center_in_tab_view(excluded);
        assert!(!window.open_active_tab_menu_at_view_point(ex, ey));
        assert!(!window.tab_popover.is_visible());
    }

    assert!(press_tab_shortcut(
        gdk::Key::Menu,
        gdk::ModifierType::ALT_MASK
    ));
    wait_for(|| window.tab_popover.is_visible());
    assert_eq!(window.tab_popover_tab_id.get(), Some(compare_tab.id));
    hide_tab_menu();
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            == Some(right_view.clone().upcast::<gtk::Widget>())
    });
    drop(right_view);
    drop(diff_page);
    window.compare_close_review_for(&compare_tab);
    assert!(!compare_state.review_active());

    window.tab_view.close_page(saved_other_tab.page());
    drop(saved_other_tab);

    drop(folder_page);
    drop(compare_state);
    window.tab_view.close_page(compare_tab.page());
    drop(compare_tab);
    wait_for(|| weak_compare.strong_count() == 0);

    window.window.destroy();
    std::fs::remove_dir_all(&root).unwrap();
}

fn compare_dialog_scenario(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let root = dir.join("compare-dialog-smoke");
    let sub = root.join("sub");
    let file_a = root.join("a.txt");
    let file_b = root.join("b.txt");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(&file_a, "alpha\n").unwrap();
    std::fs::write(&file_b, "beta\n").unwrap();
    let canon_root = root.canonicalize().unwrap();
    let canon_sub = sub.canonicalize().unwrap();
    let canon_a = file_a.canonicalize().unwrap();
    let canon_b = file_b.canonicalize().unwrap();

    let open_compare = |window: &AppWindow| -> adw::Dialog {
        window
            .window
            .lookup_action("compare")
            .unwrap()
            .activate(None);
        let dialog = window.window.visible_dialog().expect("Compare dialog open");
        wait_for(|| dialog.is_mapped());
        dialog
    };
    let close_compare = |window: &AppWindow, dialog: &adw::Dialog| {
        dialog.close();
        wait_for(|| window.window.visible_dialog().is_none());
    };
    let dialog_controls = |dialog: &adw::Dialog| {
        let all = widgets(dialog.upcast_ref());
        let folders = all
            .iter()
            .find_map(|w| {
                let b = w.downcast_ref::<gtk::ToggleButton>()?;
                (b.label().as_deref() == Some("Folders")).then(|| b.clone())
            })
            .expect("Folders toggle");
        let files = all
            .iter()
            .find_map(|w| {
                let b = w.downcast_ref::<gtk::ToggleButton>()?;
                (b.label().as_deref() == Some("Files")).then(|| b.clone())
            })
            .expect("Files toggle");
        let entries: Vec<gtk::Entry> = all
            .iter()
            .filter_map(|w| w.downcast_ref::<gtk::Entry>().cloned())
            .collect();
        assert_eq!(entries.len(), 2, "Compare dialog should have 2 entries");
        let compare_btn = all
            .iter()
            .find_map(|w| {
                let b = w.downcast_ref::<gtk::Button>()?;
                (b.label().as_deref() == Some("Compare")).then(|| b.clone())
            })
            .expect("Compare button");
        (
            folders,
            files,
            entries[0].clone(),
            entries[1].clone(),
            compare_btn,
        )
    };

    let has_widget_focus = |window: &AppWindow, target: &gtk::Widget| -> bool {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|w| &w == target || w.is_ancestor(target))
    };
    let window = AppWindow::with_store(app, store.clone());
    window.window.present();
    wait_for(|| window.window.is_mapped());

    // 1. Default state with no folder open: Folders active, empty fields, Left focused.
    let dialog = open_compare(&window);
    let (folders, files, left, right, compare_btn) = dialog_controls(&dialog);
    assert!(folders.is_active());
    assert!(!files.is_active());
    assert_eq!(left.text().as_str(), "");
    assert_eq!(right.text().as_str(), "");
    assert!(!compare_btn.is_sensitive());
    wait_for(|| has_widget_focus(&window, left.upcast_ref()));
    assert!(left.extra_menu().is_none());
    close_compare(&window, &dialog);

    // 2. Open a folder in the sidebar; focused file row switches to Files and prefills Left.
    window.set_explorer_folder(&root);
    gtk::test_widget_wait_for_draw(&window.window);
    let sel = window.explorer.selection_model().unwrap();
    window.explorer.focus_tree();
    sel.select_item(1, true); // a.txt (sub is 0, a.txt is 1, b.txt is 2)
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|w| window.explorer.is_tree_widget(&w))
    });
    let dialog = open_compare(&window);
    let (folders, files, left, right, compare_btn) = dialog_controls(&dialog);
    assert!(files.is_active());
    assert!(!folders.is_active());
    assert_eq!(left.text().as_str(), canon_a.to_string_lossy().as_ref());
    assert_eq!(right.text().as_str(), "");
    assert!(!compare_btn.is_sensitive());
    wait_for(|| has_widget_focus(&window, right.upcast_ref()));
    assert!(
        right.extra_menu().is_none(),
        "Set to Current File should be hidden when no file tab is active"
    );
    close_compare(&window, &dialog);

    // 3. Focused folder row uses Folders and prefills Left, focusing Right.
    window.explorer.focus_tree();
    sel.select_item(0, true); // sub
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|w| window.explorer.is_tree_widget(&w))
    });
    let dialog = open_compare(&window);
    let (folders, files, left, right, compare_btn) = dialog_controls(&dialog);
    assert!(folders.is_active());
    assert!(!files.is_active());
    assert_eq!(left.text().as_str(), canon_sub.to_string_lossy().as_ref());
    assert_eq!(right.text().as_str(), "");
    assert!(!compare_btn.is_sensitive());
    wait_for(|| has_widget_focus(&window, right.upcast_ref()));
    assert!(
        right.extra_menu().is_some(),
        "Set to Current Folder should be present when an Explorer folder is open"
    );
    close_compare(&window, &dialog);

    // 4. Two checked files in checkmark mode prefill both sides and focus Compare.
    window.explorer.focus_tree();
    sel.unselect_all();
    sel.select_item(1, false); // a.txt
    sel.select_item(2, false); // b.txt
    wait_for(|| {
        gtk::prelude::GtkWindowExt::focus(&window.window)
            .is_some_and(|w| window.explorer.is_tree_widget(&w))
    });
    let dialog = open_compare(&window);
    let (folders, files, left, right, compare_btn) = dialog_controls(&dialog);
    assert!(files.is_active());
    assert!(!folders.is_active());
    assert_eq!(left.text().as_str(), canon_a.to_string_lossy().as_ref());
    assert_eq!(right.text().as_str(), canon_b.to_string_lossy().as_ref());
    assert!(compare_btn.is_sensitive());
    wait_for(|| has_widget_focus(&window, compare_btn.upcast_ref()));
    close_compare(&window, &dialog);

    // Session default must not have been overwritten by context-aware opens.
    assert_eq!(
        window.compare_dialog_kind.get(),
        crate::core::recent_comparisons::CompareKind::Folder
    );

    // 5. Focused root folder button prefills the root folder in Folders mode.
    window.explorer.folder_button.grab_focus();
    wait_for(|| window.explorer.folder_button.is_focus());
    let dialog = open_compare(&window);
    let (folders, _files, left, right, _compare_btn) = dialog_controls(&dialog);
    assert!(folders.is_active());
    assert_eq!(left.text().as_str(), canon_root.to_string_lossy().as_ref());
    assert_eq!(right.text().as_str(), "");
    wait_for(|| has_widget_focus(&window, right.upcast_ref()));
    close_compare(&window, &dialog);

    window.window.destroy();
    std::fs::remove_dir_all(&root).unwrap();
}
