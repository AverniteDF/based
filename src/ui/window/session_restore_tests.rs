//! Display-dependent smoke tests for startup session restoration, dormant tab
//! shells, lazy popup menus, and deferred hidden Explorer listing.

use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use sourceview5::prelude::*;

use crate::core::baseline_store::BaselineStore;
use crate::core::behavior::Behavior;
use crate::core::folder_compare::CompareSortColumn;
use crate::core::recent::RecentDocuments;
use crate::core::recent_comparisons::{CompareKind, RecentComparisons};
use crate::core::scratchpads::Scratchpad;
use crate::core::session_layout::{
    FolderCompareViewState, SessionLayout, SessionTab, SidebarLayout, TabViewState,
};
use crate::core::trash::{SortDirection, TrashStore};
use crate::ui::toast::ToastKind;

use super::tests::{assert_toast, find_response_button, test_dir, wait_for};
use super::{AppWindow, WaitHandle};

fn make_session_window(
    app: &adw::Application,
    store: &BaselineStore,
    data_dir: &Path,
    recent_cmp_path: Option<std::path::PathBuf>,
    create_initial_tab: bool,
) -> Rc<AppWindow> {
    let recent_comparisons = match recent_cmp_path {
        Some(path) => RecentComparisons::at(path),
        None => RecentComparisons::disabled(),
    };
    AppWindow::with_parts_with_initial(
        app,
        store.clone(),
        TrashStore::at(data_dir.join("trash")),
        false,
        RecentDocuments::disabled(),
        recent_comparisons,
        data_dir.join("scratchpads"),
        Some(data_dir.to_path_buf()),
        create_initial_tab,
    )
}

fn dismiss_dialog(window: &AppWindow) {
    wait_for(|| window.window.visible_dialog().is_some());
    let dialog = window.window.visible_dialog().unwrap();
    if let Some(ok) = find_response_button(dialog.upcast_ref(), "OK") {
        ok.emit_clicked();
    } else {
        dialog.force_close();
    }
    wait_for(|| window.window.visible_dialog().is_none());
}

pub(super) fn session_restore_and_shells_scenario(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    lazy_popup_menus_case(app, store);
    invalid_utf8_and_adjacent_failures_case(app, dir, store);
    cli_launch_and_dormant_operations_case(app, dir, store);
    alphabetical_sort_and_preferences_case(app, dir, store);
    mixed_live_and_dormant_session_capture_case(app, dir, store);
    dormant_comparisons_and_recent_history_case(app, dir, store);
    cli_compare_launch_case(app, dir, store);
    deferred_hidden_explorer_case(app, dir, store);
}

fn lazy_popup_menus_case(app: &adw::Application, store: &BaselineStore) {
    let window = AppWindow::with_store(app, store.clone());
    let tab = window.active_tab();
    assert!(tab.editor_context_menu.get().is_none());
    assert!(tab.editor_insert_menu.get().is_none());
    assert!(tab.editor_format_menu.get().is_none());
    assert!(tab.editor_trim_menu.get().is_none());
    assert!(tab.editor_change_case_menu.get().is_none());
    assert!(tab.editor_wrap_menu.get().is_none());
    assert!(tab.editor_sort_menu.get().is_none());
    assert!(tab.editor_spelling_menu.get().is_none());
    assert!(!tab.is_spelling_menu_visible());

    window.window.present();
    wait_for(|| window.window.is_mapped());
    tab.popup_context_menu(None);
    assert!(tab.editor_context_menu.get().is_some());
    assert!(tab.editor_format_menu.get().is_none());
    let popover = tab.editor_context_menu.get().unwrap().popover.clone();
    wait_for(|| popover.is_visible());
    popover.popdown();
    wait_for(|| !popover.is_visible());

    window.window.destroy();
}

fn invalid_utf8_and_adjacent_failures_case(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    let work = dir.join("shell-failures");
    std::fs::create_dir_all(&work).unwrap();
    let good = work.join("good.txt");
    let bad1 = work.join("bad1.txt");
    let bad2 = work.join("bad2.txt");
    let fallback_good = work.join("good2.txt");
    std::fs::write(&good, "hello good\n").unwrap();
    std::fs::write(&bad1, [0xff, 0xfe, 0xfd]).unwrap();
    std::fs::write(&bad2, [0x80, 0x81, 0x82]).unwrap();
    std::fs::write(&fallback_good, "fallback good\n").unwrap();
    let good = good.canonicalize().unwrap();
    let bad1 = bad1.canonicalize().unwrap();
    let bad2 = bad2.canonicalize().unwrap();
    let fallback_good = fallback_good.canonicalize().unwrap();

    // Case 1: Inactive invalid-UTF-8 file passes metadata check and restores
    // with no warning (proving contents were not read). Selecting it errors,
    // removes the shell, selects the nearest live tab, and does not touch bad2.
    let data1 = test_dir();
    let layout1 = SessionLayout {
        tabs: vec![
            SessionTab::File {
                path: good.clone(),
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: bad1.clone(),
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: bad2.clone(),
                view: TabViewState::default(),
            },
        ],
        active: Some(0),
        sidebar: None,
    };
    layout1.save(&data1.join("session")).unwrap();

    let window = make_session_window(app, store, &data1, None, false);
    window.restore_session(false);
    window.materialize_selected();
    window.window.present();
    wait_for(|| window.window.is_mapped());
    assert!(window.last_toast.borrow().is_none());
    assert_eq!(window.tab_view.n_pages(), 3);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 2);
    assert_eq!(window.active_tab().canonical_path(), Some(good.clone()));

    let bad1_shell = window.shell_for_canonical_path(&bad1).unwrap();
    window.tab_view.set_selected_page(&bad1_shell.page);
    dismiss_dialog(&window);
    assert_eq!(window.tab_view.n_pages(), 2);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 1);
    assert_eq!(window.active_tab().canonical_path(), Some(good.clone()));
    assert!(window.shell_for_canonical_path(&bad1).is_none());
    assert!(window.workspace.borrow().tab_for_path(&bad1).is_none());
    assert!(window.shell_for_canonical_path(&bad2).is_some());
    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data1);

    // Case 2: Two adjacent failing shells removed in one action when no live
    // tab exists yet produce a single combined dialog and leave a live tab
    // selected.
    let data2 = test_dir();
    let layout2 = SessionLayout {
        tabs: vec![
            SessionTab::File {
                path: bad1.clone(),
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: bad2.clone(),
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: fallback_good.clone(),
                view: TabViewState::default(),
            },
        ],
        active: Some(0),
        sidebar: None,
    };
    layout2.save(&data2.join("session")).unwrap();

    let window = make_session_window(app, store, &data2, None, false);
    window.restore_session(false);
    window.materialize_selected();
    window.window.present();
    wait_for(|| window.window.is_mapped());
    let dialog = window.window.visible_dialog().unwrap();
    let alert = dialog.clone().downcast::<adw::AlertDialog>().unwrap();
    assert_eq!(alert.heading().as_deref(), Some("Could not open tabs"));
    dismiss_dialog(&window);
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 0);
    assert_eq!(
        window.active_tab().canonical_path(),
        Some(fallback_good.clone())
    );
    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data2);

    // Case 3: When every remaining shell fails, falls back to an empty
    // untitled live tab with a single combined error dialog.
    let data3 = test_dir();
    let layout3 = SessionLayout {
        tabs: vec![
            SessionTab::File {
                path: bad1.clone(),
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: bad2.clone(),
                view: TabViewState::default(),
            },
        ],
        active: Some(0),
        sidebar: None,
    };
    layout3.save(&data3.join("session")).unwrap();

    let window = make_session_window(app, store, &data3, None, false);
    window.restore_session(false);
    window.materialize_selected();
    window.window.present();
    wait_for(|| window.window.is_mapped());
    let dialog = window.window.visible_dialog().unwrap();
    let alert = dialog.clone().downcast::<adw::AlertDialog>().unwrap();
    assert_eq!(alert.heading().as_deref(), Some("Could not open tabs"));
    dismiss_dialog(&window);
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert!(window.active_tab().is_empty_untitled());
    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data3);
}

fn cli_launch_and_dormant_operations_case(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    let work = dir.join("shell-cli");
    std::fs::create_dir_all(&work).unwrap();
    let saved_md = work.join("saved.md");
    let inactive_a = work.join("a.txt");
    let inactive_b = work.join("b.txt");
    let cli_file = work.join("cli.txt");
    std::fs::write(&saved_md, "# Saved heading\n").unwrap();
    std::fs::write(&inactive_a, "alpha\n").unwrap();
    std::fs::write(&inactive_b, "beta\n").unwrap();
    std::fs::write(&cli_file, "opened from cli\n").unwrap();
    let saved_md = saved_md.canonicalize().unwrap();
    let inactive_a = inactive_a.canonicalize().unwrap();
    let inactive_b = inactive_b.canonicalize().unwrap();
    let cli_file = cli_file.canonicalize().unwrap();

    let data = test_dir();
    Scratchpad::Green
        .save(&data.join("scratchpads"), "", "green note")
        .unwrap();
    let layout = SessionLayout {
        tabs: vec![
            SessionTab::File {
                path: saved_md.clone(),
                view: TabViewState {
                    read_only: false,
                    word_wrap: true,
                    markdown_preview: true,
                },
            },
            SessionTab::File {
                path: inactive_a.clone(),
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: inactive_b.clone(),
                view: TabViewState::default(),
            },
            SessionTab::Scratchpad {
                pad: Scratchpad::Green,
                view: TabViewState::default(),
            },
        ],
        active: Some(0),
        sidebar: None,
    };
    layout.save(&data.join("session")).unwrap();

    // Simulate `open_paths` with a command-line file: saved active tab stays
    // dormant because the CLI file replaces selection before materialize_selected.
    let window = make_session_window(app, store, &data, None, false);
    window.restore_session(false);
    window.open_path_in_tab(&cli_file, false);
    window.materialize_selected();
    window.window.present();
    wait_for(|| window.window.is_mapped());

    assert_eq!(window.tab_view.n_pages(), 5);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 4);
    assert_eq!(window.active_tab().canonical_path(), Some(cli_file.clone()));
    assert!(window.shell_for_canonical_path(&saved_md).is_some());

    // Reordering a dormant shell does not materialize it.
    let a_shell = window.shell_for_canonical_path(&inactive_a).unwrap();
    window.tab_view.reorder_page(&a_shell.page, 0);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 4);

    // Closing a non-active dormant shell does not materialize it or siblings.
    let b_shell = window.shell_for_canonical_path(&inactive_b).unwrap();
    window.tab_view.close_page(&b_shell.page);
    assert_eq!(window.tab_view.n_pages(), 4);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 3);
    assert!(
        window
            .workspace
            .borrow()
            .tab_for_path(&inactive_b)
            .is_none()
    );

    // Opening a path whose tab is dormant selects and materializes it instead
    // of creating a duplicate, revealing its saved Markdown Preview directly
    // without realizing or crossfading from the editor page.
    let saved_id = window.shell_for_canonical_path(&saved_md).unwrap().id;
    window.open_path_in_tab(&saved_md, false);
    assert_eq!(window.tab_view.n_pages(), 4);
    assert_eq!(window.tabs.borrow().len(), 2);
    assert_eq!(window.shells.borrow().len(), 2);
    let saved_tab = window.active_tab();
    assert_eq!(saved_tab.id, saved_id);
    assert!(saved_tab.markdown_active());
    assert_eq!(
        saved_tab.stack.visible_child_name().as_deref(),
        Some("markdown")
    );
    assert_eq!(
        saved_tab.stack.transition_type(),
        gtk::StackTransitionType::Crossfade
    );
    assert!(!saved_tab.stack.is_transition_running());
    assert!(!saved_tab.editor_page.is_realized());
    assert!(!saved_tab.editor_page.is_mapped());

    // Opening a dormant scratchpad selects and materializes it without duplicating.
    let green_id = window.shell_for_scratchpad(Scratchpad::Green).unwrap().id;
    window.open_scratchpad(Scratchpad::Green);
    assert_eq!(window.tab_view.n_pages(), 4);
    assert_eq!(window.tabs.borrow().len(), 3);
    assert_eq!(window.shells.borrow().len(), 1);
    assert_eq!(window.active_tab().id, green_id);
    assert_eq!(window.active_tab().current_text(), "green note");

    // Close other saved tabs closes dormant file shells without materializing them.
    window.close_other_saved_tabs();
    assert_eq!(window.tab_view.n_pages(), 1);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 0);
    assert_eq!(window.active_tab().id, green_id);

    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data);
}

fn alphabetical_sort_and_preferences_case(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    let work = dir.join("shell-sort");
    std::fs::create_dir_all(&work).unwrap();
    let zeta = work.join("zeta.txt");
    let alpha = work.join("alpha.txt");
    let beta = work.join("beta.txt");
    std::fs::write(&zeta, "\tzeta\n").unwrap();
    std::fs::write(&alpha, "\talpha\n").unwrap();
    std::fs::write(&beta, "\tbeta\n").unwrap();
    let zeta = zeta.canonicalize().unwrap();
    let alpha = alpha.canonicalize().unwrap();
    let beta = beta.canonicalize().unwrap();

    let data = test_dir();
    Behavior {
        sort_tabs_alphabetically: true,
        tab_width: 2,
        ..Behavior::default()
    }
    .save(&data.join("behavior"))
    .unwrap();
    let layout = SessionLayout {
        tabs: vec![
            SessionTab::File {
                path: zeta.clone(),
                view: TabViewState::default(),
            },
            SessionTab::Scratchpad {
                pad: Scratchpad::Blue,
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: beta.clone(),
                view: TabViewState::default(),
            },
            SessionTab::Scratchpad {
                pad: Scratchpad::Red,
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: alpha.clone(),
                view: TabViewState::default(),
            },
        ],
        active: Some(4), // alpha.txt
        sidebar: None,
    };
    layout.save(&data.join("session")).unwrap();

    let window = make_session_window(app, store, &data, None, false);
    window.restore_session(false);
    window.materialize_selected();
    window.window.present();
    wait_for(|| window.window.is_mapped());

    let names: Vec<String> = window
        .ordered_tab_entries()
        .iter()
        .map(|entry| entry.display_name())
        .collect();
    assert_eq!(
        names,
        vec!["Red Tab", "Blue Tab", "alpha.txt", "beta.txt", "zeta.txt"]
    );
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 4);

    // Changing a window-wide preference does not materialize dormant shells,
    // and a shell materialized later receives the new preference.
    window
        .apply_behavior(Behavior {
            sort_tabs_alphabetically: true,
            tab_width: 6,
            ..Behavior::default()
        })
        .unwrap();
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 4);
    assert_eq!(window.active_tab().editor_view.tab_width(), 6);

    let beta_shell = window.shell_for_canonical_path(&beta).unwrap();
    window.tab_view.set_selected_page(&beta_shell.page);
    assert_eq!(window.active_tab().canonical_path(), Some(beta.clone()));
    assert_eq!(window.active_tab().editor_view.tab_width(), 6);

    // Order stays identical after materialization.
    let names_after: Vec<String> = window
        .ordered_tab_entries()
        .iter()
        .map(|entry| entry.display_name())
        .collect();
    assert_eq!(names_after, names);

    // Newly opened comparison tabs insert directly at their sorted slot
    // without sliding across the tab bar.
    let delta_l = work.join("delta_l");
    let delta_r = work.join("delta_r");
    std::fs::create_dir_all(&delta_l).unwrap();
    std::fs::create_dir_all(&delta_r).unwrap();
    let reorders = Rc::new(std::cell::Cell::new(0usize));
    let reorders_cb = reorders.clone();
    window.tab_view.connect_page_reordered(move |_, _, _| {
        reorders_cb.set(reorders_cb.get() + 1);
    });
    let folder_cmp = window.open_folder_pair_compare(&delta_l, &delta_r).unwrap();
    let folder_cmp_state = folder_cmp.compare.borrow().clone().unwrap();
    wait_for(|| folder_cmp_state.tree.borrow().is_some());
    window.open_file_pair_compare(&alpha, &zeta).unwrap();
    assert_eq!(reorders.get(), 0);
    let names_with_compares: Vec<String> = window
        .ordered_tab_entries()
        .iter()
        .map(|entry| entry.display_name())
        .collect();
    assert_eq!(
        names_with_compares,
        vec![
            "Red Tab",
            "Blue Tab",
            "alpha.txt",
            "alpha.txt | zeta.txt",
            "beta.txt",
            "delta_l | delta_r",
            "zeta.txt",
        ]
    );

    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data);
}

fn mixed_live_and_dormant_session_capture_case(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    let work = dir.join("shell-capture");
    std::fs::create_dir_all(&work).unwrap();
    let f1 = work.join("one.txt");
    let f2 = work.join("two.md");
    let cmp_l = work.join("cmp_l.txt");
    let cmp_r = work.join("cmp_r.txt");
    let dir_l = work.join("dir_l");
    let dir_r = work.join("dir_r");
    std::fs::write(&f1, "one\n").unwrap();
    std::fs::write(&f2, "# two\n").unwrap();
    std::fs::write(&cmp_l, "left\n").unwrap();
    std::fs::write(&cmp_r, "right\n").unwrap();
    std::fs::create_dir_all(&dir_l).unwrap();
    std::fs::create_dir_all(&dir_r).unwrap();
    let f1 = f1.canonicalize().unwrap();
    let f2 = f2.canonicalize().unwrap();
    let cmp_l = cmp_l.canonicalize().unwrap();
    let cmp_r = cmp_r.canonicalize().unwrap();
    let dir_l = dir_l.canonicalize().unwrap();
    let dir_r = dir_r.canonicalize().unwrap();

    let custom_folder_view = FolderCompareViewState {
        show_identical: false,
        show_different: true,
        show_left_only: false,
        show_right_only: true,
        show_issues: true,
        show_hidden: true,
        sort_column: CompareSortColumn::Name,
        sort_direction: SortDirection::Descending,
    };
    let expected = SessionLayout {
        tabs: vec![
            SessionTab::File {
                path: f1.clone(),
                view: TabViewState::default(),
            },
            SessionTab::File {
                path: f2.clone(),
                view: TabViewState {
                    read_only: true,
                    word_wrap: false,
                    markdown_preview: true,
                },
            },
            SessionTab::Scratchpad {
                pad: Scratchpad::Violet,
                view: TabViewState {
                    read_only: true,
                    word_wrap: false,
                    markdown_preview: false,
                },
            },
            SessionTab::Compare {
                left: cmp_l.clone(),
                right: cmp_r.clone(),
                folder_view: None,
            },
            SessionTab::Compare {
                left: dir_l.clone(),
                right: dir_r.clone(),
                folder_view: Some(custom_folder_view),
            },
        ],
        active: Some(0),
        sidebar: Some(SidebarLayout {
            folder: work.canonicalize().unwrap(),
            visible: false,
            width: 280,
        }),
    };

    let data = test_dir();
    expected.save(&data.join("session")).unwrap();

    let window = make_session_window(app, store, &data, None, false);
    window.restore_session(false);
    window.materialize_selected();
    window.window.present();
    wait_for(|| window.window.is_mapped());
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 4);

    // Quit while 4 tabs are still dormant and verify the saved session matches
    // the exact original layout in order, including every view state.
    window.request_close_window();
    wait_for(|| window.close_state.get().is_close_allowed());
    let saved = SessionLayout::load(&data.join("session")).unwrap();
    assert_eq!(saved, expected);
    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data);
}

fn dormant_comparisons_and_recent_history_case(
    app: &adw::Application,
    dir: &Path,
    store: &BaselineStore,
) {
    let work = dir.join("shell-compare");
    std::fs::create_dir_all(&work).unwrap();
    let doc = work.join("main.txt");
    let cmp_l = work.join("left.txt");
    let cmp_r = work.join("right.txt");
    let dir_l = work.join("dleft");
    let dir_r = work.join("dright");
    let existing_l = work.join("existing_l.txt");
    let existing_r = work.join("existing_r.txt");
    let missing_l = work.join("missing_left.txt");
    std::fs::write(&doc, "main\n").unwrap();
    std::fs::write(&cmp_l, "hello left\n").unwrap();
    std::fs::write(&cmp_r, "hello right\n").unwrap();
    std::fs::write(&existing_l, "ex l\n").unwrap();
    std::fs::write(&existing_r, "ex r\n").unwrap();
    std::fs::create_dir_all(&dir_l).unwrap();
    std::fs::create_dir_all(&dir_r).unwrap();
    std::fs::write(dir_l.join("a.txt"), "1").unwrap();
    std::fs::write(dir_r.join("a.txt"), "2").unwrap();
    let doc = doc.canonicalize().unwrap();
    let cmp_l = cmp_l.canonicalize().unwrap();
    let cmp_r = cmp_r.canonicalize().unwrap();
    let dir_l = dir_l.canonicalize().unwrap();
    let dir_r = dir_r.canonicalize().unwrap();
    let existing_l = existing_l.canonicalize().unwrap();
    let existing_r = existing_r.canonicalize().unwrap();

    let data = test_dir();
    let recent_cmp_path = data.join("recent-comparisons");
    let pre_recent = RecentComparisons::at(recent_cmp_path.clone());
    pre_recent.record(CompareKind::File, &existing_l, &existing_r);
    let before_recent = std::fs::read_to_string(&recent_cmp_path).unwrap();

    let custom_view = FolderCompareViewState {
        show_identical: false,
        show_hidden: true,
        ..FolderCompareViewState::default()
    };
    let layout = SessionLayout {
        tabs: vec![
            SessionTab::File {
                path: doc.clone(),
                view: TabViewState::default(),
            },
            SessionTab::Compare {
                left: cmp_l.clone(),
                right: cmp_r.clone(),
                folder_view: None,
            },
            SessionTab::Compare {
                left: dir_l.clone(),
                right: dir_r.clone(),
                folder_view: Some(custom_view),
            },
            // Missing comparison must count quietly toward the restore warning
            // instead of showing an error dialog.
            SessionTab::Compare {
                left: missing_l,
                right: cmp_r.clone(),
                folder_view: None,
            },
        ],
        active: Some(0),
        sidebar: None,
    };
    layout.save(&data.join("session")).unwrap();

    let window = make_session_window(app, store, &data, Some(recent_cmp_path.clone()), false);
    window.restore_session(false);
    window.materialize_selected();
    window.window.present();
    wait_for(|| window.window.is_mapped());

    // Quiet restore warning, no error dialog, comparisons remain dormant and
    // recent-comparisons file is completely untouched.
    assert!(window.window.visible_dialog().is_none());
    assert_toast(
        &window,
        ToastKind::Warning,
        "Could not restore 1 item from the previous session",
    );
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 2);
    assert_eq!(
        std::fs::read_to_string(&recent_cmp_path).unwrap(),
        before_recent
    );

    // Selecting the dormant folder comparison reveals its overview directly
    // (without realizing or crossfading from the editor page), starts its
    // scan, preserves its saved view state, and still does not touch
    // recent-comparisons.
    let folder_id = window
        .workspace
        .borrow()
        .tab_for_pair(&dir_l, &dir_r)
        .unwrap();
    let folder_shell = window.shell_by_id(folder_id).unwrap();
    window.tab_view.set_selected_page(&folder_shell.page);
    let folder_tab = window.tab_by_id(folder_id).unwrap();
    let compare = folder_tab.compare.borrow().clone().unwrap();
    assert_eq!(
        folder_tab.stack.visible_child_name().as_deref(),
        Some("compare")
    );
    assert_eq!(
        compare.stack.visible_child_name().as_deref(),
        Some("overview")
    );
    assert_eq!(
        folder_shell.host.first_child().as_ref(),
        Some(folder_tab.stack.upcast_ref())
    );
    assert_eq!(
        folder_tab.stack.transition_type(),
        gtk::StackTransitionType::Crossfade
    );
    assert!(!folder_tab.stack.is_transition_running());
    assert!(!folder_tab.editor_page.is_realized());
    assert!(!folder_tab.editor_page.is_mapped());
    assert!(
        compare
            .folder_page
            .borrow()
            .as_ref()
            .unwrap()
            .root
            .is_mapped()
    );
    wait_for(|| compare.tree.borrow().is_some());
    assert_eq!(
        compare.folder_page.borrow().as_ref().unwrap().view_state(),
        custom_view
    );
    assert_eq!(
        std::fs::read_to_string(&recent_cmp_path).unwrap(),
        before_recent
    );

    // Selecting the dormant file comparison reveals its review directly
    // (without realizing or crossfading from the editor page) and does not
    // touch recent-comparisons.
    let file_id = window
        .workspace
        .borrow()
        .tab_for_pair(&cmp_l, &cmp_r)
        .unwrap();
    let file_shell = window.shell_by_id(file_id).unwrap();
    window.tab_view.set_selected_page(&file_shell.page);
    let file_tab = window.tab_by_id(file_id).unwrap();
    assert!(file_tab.compare_review_active());
    let file_compare = file_tab.compare.borrow().clone().unwrap();
    assert_eq!(
        file_tab.stack.visible_child_name().as_deref(),
        Some("compare")
    );
    assert_eq!(
        file_compare.stack.visible_child_name().as_deref(),
        Some("review")
    );
    assert_eq!(
        file_shell.host.first_child().as_ref(),
        Some(file_tab.stack.upcast_ref())
    );
    assert_eq!(
        file_tab.stack.transition_type(),
        gtk::StackTransitionType::Crossfade
    );
    assert!(!file_tab.stack.is_transition_running());
    assert!(!file_tab.editor_page.is_realized());
    assert!(!file_tab.editor_page.is_mapped());
    assert!(
        file_compare
            .diff_page
            .borrow()
            .as_ref()
            .unwrap()
            .root
            .is_mapped()
    );
    assert_eq!(
        std::fs::read_to_string(&recent_cmp_path).unwrap(),
        before_recent
    );

    // Freshly opened comparisons also reveal `"compare"` without crossfading
    // from the editor surface, both when creating a new tab and when reusing
    // an already-mapped empty untitled tab.
    let fresh_dir_l = work.join("fresh_l");
    let fresh_dir_r = work.join("fresh_r");
    std::fs::create_dir_all(&fresh_dir_l).unwrap();
    std::fs::create_dir_all(&fresh_dir_r).unwrap();
    let fresh_folder_tab = window
        .open_folder_pair_compare(&fresh_dir_l, &fresh_dir_r)
        .unwrap();
    assert_eq!(
        fresh_folder_tab.stack.visible_child_name().as_deref(),
        Some("compare")
    );
    assert_eq!(
        fresh_folder_tab.stack.transition_type(),
        gtk::StackTransitionType::Crossfade
    );
    assert!(!fresh_folder_tab.stack.is_transition_running());
    assert!(!fresh_folder_tab.editor_page.is_realized());
    assert!(!fresh_folder_tab.editor_page.is_mapped());

    let empty_tab = window.new_tab_and_select();
    wait_for(|| empty_tab.editor_page.is_mapped());
    let fresh_file_tab = window
        .open_file_pair_compare(&existing_l, &existing_r)
        .unwrap();
    assert_eq!(fresh_file_tab.id, empty_tab.id);
    assert_eq!(
        fresh_file_tab.stack.visible_child_name().as_deref(),
        Some("compare")
    );
    assert_eq!(
        fresh_file_tab.stack.transition_type(),
        gtk::StackTransitionType::Crossfade
    );
    assert!(!fresh_file_tab.stack.is_transition_running());

    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data);
}

fn cli_compare_launch_case(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let work = dir.join("cli-compare");
    let dir_a = work.join("dir_a");
    let dir_b = work.join("dir_b");
    let dir_c = work.join("dir_c");
    let dir_d = work.join("dir_d");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    std::fs::create_dir_all(&dir_c).unwrap();
    std::fs::create_dir_all(&dir_d).unwrap();
    let saved_doc = work.join("saved.txt");
    let file_a = work.join("file_a.txt");
    let file_b = work.join("file_b.txt");
    let file_c = work.join("file_c.txt");
    let file_d = work.join("file_d.txt");
    std::fs::write(&saved_doc, "saved\n").unwrap();
    std::fs::write(&file_a, "alpha\n").unwrap();
    std::fs::write(&file_b, "beta\n").unwrap();
    std::fs::write(&file_c, "gamma\n").unwrap();
    std::fs::write(&file_d, "delta\n").unwrap();
    let saved_doc = saved_doc.canonicalize().unwrap();
    let file_a = file_a.canonicalize().unwrap();
    let file_b = file_b.canonicalize().unwrap();
    let file_c = file_c.canonicalize().unwrap();
    let file_d = file_d.canonicalize().unwrap();
    let dir_a = dir_a.canonicalize().unwrap();
    let dir_b = dir_b.canonicalize().unwrap();
    let dir_c = dir_c.canonicalize().unwrap();
    let dir_d = dir_d.canonicalize().unwrap();

    // Case 1: Opening a fresh comparison alongside a restored session keeps
    // saved tabs dormant, deduplicates live and dormant pairs in either order,
    // records recent comparisons when enabled, and handles mixed fallback.
    let data = test_dir();
    let recent_path = data.join("recent-comparisons");
    let recent_store = RecentComparisons::at(recent_path.clone());
    let layout = SessionLayout {
        tabs: vec![
            SessionTab::File {
                path: saved_doc.clone(),
                view: TabViewState::default(),
            },
            SessionTab::Compare {
                left: dir_a.clone(),
                right: dir_b.clone(),
                folder_view: None,
            },
            SessionTab::Compare {
                left: file_a.clone(),
                right: file_b.clone(),
                folder_view: None,
            },
        ],
        active: Some(0),
        sidebar: None,
    };
    layout.save(&data.join("session")).unwrap();

    let window = make_session_window(app, store, &data, Some(recent_path.clone()), false);
    window.restore_session(false);
    let fresh_tab = window.open_compare_paths(&dir_c, &dir_d).unwrap();
    window.materialize_selected();
    window.window.present();
    wait_for(|| window.window.is_mapped());

    assert_eq!(window.tab_view.n_pages(), 4);
    assert_eq!(window.tabs.borrow().len(), 1);
    assert_eq!(window.shells.borrow().len(), 3);
    assert_eq!(window.active_tab().id, fresh_tab.id);
    assert!(window.shell_for_canonical_path(&saved_doc).is_some());
    assert!(
        recent_store
            .pruned_entries()
            .iter()
            .any(|e| e.kind == CompareKind::Folder && e.left == dir_c && e.right == dir_d)
    );

    // Reversed order on an already-live compare tab focuses it without duplicating.
    let same_live = window.open_compare_paths(&dir_d, &dir_c).unwrap();
    assert_eq!(same_live.id, fresh_tab.id);
    assert_eq!(window.tab_view.n_pages(), 4);

    // Reversed order on a dormant folder compare shell materializes and focuses it.
    let dormant_folder_id = window
        .workspace
        .borrow()
        .tab_for_pair(&dir_a, &dir_b)
        .unwrap();
    let folder_live = window.open_compare_paths(&dir_b, &dir_a).unwrap();
    assert_eq!(folder_live.id, dormant_folder_id);
    assert_eq!(window.active_tab().id, dormant_folder_id);
    assert_eq!(window.tab_view.n_pages(), 4);
    assert!(
        recent_store
            .pruned_entries()
            .iter()
            .any(|e| e.kind == CompareKind::Folder && e.left == dir_b && e.right == dir_a)
    );

    // Reversed order on a dormant file compare shell materializes and focuses it.
    let dormant_file_id = window
        .workspace
        .borrow()
        .tab_for_pair(&file_a, &file_b)
        .unwrap();
    let file_live = window.open_compare_paths(&file_b, &file_a).unwrap();
    assert_eq!(file_live.id, dormant_file_id);
    assert_eq!(window.active_tab().id, dormant_file_id);
    assert_eq!(window.tab_view.n_pages(), 4);
    assert!(
        recent_store
            .pruned_entries()
            .iter()
            .any(|e| e.kind == CompareKind::File && e.left == file_b && e.right == file_a)
    );

    // With remember_recent disabled, opening a new file compare does not write history.
    let before_recent = recent_store.pruned_entries();
    window.behavior.borrow_mut().remember_recent = false;
    let unrecorded = window.open_compare_paths(&file_c, &file_d).unwrap();
    assert_eq!(window.active_tab().id, unrecorded.id);
    assert_eq!(recent_store.pruned_entries(), before_recent);

    // Defensive error dialog when called directly with mixed file/folder kinds.
    assert!(window.open_compare_paths(&file_a, &dir_a).is_none());
    let dialog = window.window.visible_dialog().unwrap();
    let alert = dialog.clone().downcast::<adw::AlertDialog>().unwrap();
    assert_eq!(alert.heading().as_deref(), Some("Could not compare paths"));
    dismiss_dialog(&window);

    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data);

    // Case 2: Cold start where the already-selected restored shell IS the
    // requested compare pair materializes cleanly without creating a duplicate.
    let data2 = test_dir();
    let layout2 = SessionLayout {
        tabs: vec![SessionTab::Compare {
            left: dir_a.clone(),
            right: dir_b.clone(),
            folder_view: None,
        }],
        active: Some(0),
        sidebar: None,
    };
    layout2.save(&data2.join("session")).unwrap();

    let window2 = make_session_window(app, store, &data2, None, false);
    window2.restore_session(false);
    let selected_id = window2
        .workspace
        .borrow()
        .tab_for_pair(&dir_a, &dir_b)
        .unwrap();
    let materialized = window2.open_compare_paths(&dir_b, &dir_a).unwrap();
    assert_eq!(materialized.id, selected_id);
    assert_eq!(window2.tab_view.n_pages(), 1);
    assert_eq!(window2.tabs.borrow().len(), 1);
    assert_eq!(window2.shells.borrow().len(), 0);

    // Case 3: WaitHandle lifecycle across sole-tab reset, multi-tab close,
    // Folder Compare drill-in return, multi-file shared handle, and unattached drop.
    let unattached_released = Rc::new(std::cell::Cell::new(false));
    {
        let flag = unattached_released.clone();
        let _handle = WaitHandle::for_test(move || flag.set(true));
    }
    assert!(!unattached_released.get());

    // Sole Folder Compare tab: closing in place (reset to Untitled) releases wait handle.
    let sole_released = Rc::new(std::cell::Cell::new(false));
    {
        let flag = sole_released.clone();
        materialized.attach_wait_handle(WaitHandle::for_test(move || flag.set(true)));
    }
    assert!(!sole_released.get());
    window2.close_tab_immediately(&materialized);
    assert!(sole_released.get());
    assert!(window2.active_tab().is_empty_untitled());

    // Folder Compare drill-in: closing a drilled-in file review returns to the
    // overview without releasing the tab's wait handle; closing the tab releases it.
    let sub_a = dir_a.join("diff.txt");
    let sub_b = dir_b.join("diff.txt");
    std::fs::write(&sub_a, "left\n").unwrap();
    std::fs::write(&sub_b, "right\n").unwrap();
    let folder_tab = window2.open_compare_paths(&dir_a, &dir_b).unwrap();
    let folder_cmp = folder_tab.compare.borrow().clone().unwrap();
    wait_for(|| folder_cmp.tree.borrow().is_some());
    let folder_released = Rc::new(std::cell::Cell::new(false));
    {
        let flag = folder_released.clone();
        folder_tab.attach_wait_handle(WaitHandle::for_test(move || flag.set(true)));
    }
    window2.open_folder_pair_file(&folder_tab, &folder_cmp, Path::new("diff.txt"));
    assert!(folder_tab.compare_review_active());
    window2.compare_close_review_for(&folder_tab);
    assert!(!folder_tab.compare_review_active());
    assert!(!folder_released.get());

    // Shared handle across two file tabs stays held until both close.
    let multi_released = Rc::new(std::cell::Cell::new(false));
    {
        let flag = multi_released.clone();
        let shared = WaitHandle::for_test(move || flag.set(true));
        let shared_a = shared.clone();
        window2.open_path_in_tab_then(&file_a, false, move |_, tab| {
            tab.attach_wait_handle(shared_a);
        });
        window2.open_path_in_tab_then(&file_b, false, move |_, tab| {
            tab.attach_wait_handle(shared);
        });
    }
    let tab_a = window2
        .tabs
        .borrow()
        .iter()
        .find(|t| t.canonical_path() == Some(file_a.clone()))
        .cloned()
        .unwrap();
    let tab_b = window2
        .tabs
        .borrow()
        .iter()
        .find(|t| t.canonical_path() == Some(file_b.clone()))
        .cloned()
        .unwrap();
    window2.close_tab_immediately(&tab_a);
    assert!(!multi_released.get());
    window2.close_tab_immediately(&tab_b);
    assert!(multi_released.get());

    // Closing the non-sole Folder Compare tab releases its wait handle.
    let _other = window2.new_tab_and_select();
    assert!(!folder_released.get());
    window2.close_tab_immediately(&folder_tab);
    assert!(folder_released.get());

    window2.window.destroy();
    let _ = std::fs::remove_dir_all(&data2);
}

fn deferred_hidden_explorer_case(app: &adw::Application, dir: &Path, store: &BaselineStore) {
    let folder = dir.join("hidden-explorer-dir");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("item.txt"), "hello").unwrap();
    let folder = folder.canonicalize().unwrap();

    // Hidden restored folder registers root without listing until shown.
    let data1 = test_dir();
    let layout1 = SessionLayout {
        tabs: Vec::new(),
        active: None,
        sidebar: Some(SidebarLayout {
            folder: folder.clone(),
            visible: false,
            width: 260,
        }),
    };
    layout1.save(&data1.join("session")).unwrap();

    let window = make_session_window(app, store, &data1, None, true);
    window.restore_session(false);
    window.window.present();
    wait_for(|| window.window.is_mapped());
    assert!(window.explorer.has_folder());
    assert_eq!(window.explorer.root_folder(), Some(folder.clone()));
    assert!(!window.explorer.root.is_visible());
    assert!(window.explorer.is_listing_pending());

    // Showing it performs the deferred listing.
    window.set_explorer_visible(true);
    assert!(window.explorer.root.is_visible());
    assert!(!window.explorer.is_listing_pending());
    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data1);

    // Visible restored folder registers its root immediately and completes its
    // initial directory listing asynchronously on a background thread.
    let data2 = test_dir();
    let layout2 = SessionLayout {
        tabs: Vec::new(),
        active: None,
        sidebar: Some(SidebarLayout {
            folder: folder.clone(),
            visible: true,
            width: 260,
        }),
    };
    layout2.save(&data2.join("session")).unwrap();
    let window = make_session_window(app, store, &data2, None, true);
    window.restore_session(false);
    assert!(window.explorer.has_folder());
    assert_eq!(window.explorer.root_folder(), Some(folder.clone()));
    assert!(window.explorer.is_shown());
    assert!(window.explorer.is_listing_loading());
    window.window.present();
    wait_for(|| window.window.is_mapped() && !window.explorer.is_listing_pending());
    assert!(window.explorer.root.is_visible());
    assert_eq!(window.explorer.row_count(), 1);
    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data2);

    // Navigating to another folder while a visible restored listing is in
    // flight cancels the stale worker so it cannot overwrite the new folder.
    let other_folder = dir.join("other-explorer-dir");
    std::fs::create_dir_all(&other_folder).unwrap();
    std::fs::write(other_folder.join("a.txt"), "a").unwrap();
    std::fs::write(other_folder.join("b.txt"), "b").unwrap();
    let other_folder = other_folder.canonicalize().unwrap();
    let data2b = test_dir();
    layout2.save(&data2b.join("session")).unwrap();
    let window = make_session_window(app, store, &data2b, None, true);
    window.restore_session(false);
    assert!(window.explorer.is_listing_loading());
    assert!(window.set_explorer_folder(&other_folder));
    assert!(!window.explorer.is_listing_pending());
    assert_eq!(window.explorer.root_folder(), Some(other_folder.clone()));
    assert_eq!(window.explorer.row_count(), 2);
    window.window.present();
    wait_for(|| window.window.is_mapped());
    // Pump pending main-context events so any completed stale worker runs.
    let ctx = gtk::glib::MainContext::default();
    for _ in 0..20 {
        while ctx.pending() {
            ctx.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(window.explorer.root_folder(), Some(other_folder));
    assert_eq!(window.explorer.row_count(), 2);
    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data2b);

    // Missing hidden restored folder still counts as a restore failure.
    let data3 = test_dir();
    let missing_dir = dir.join("deleted-hidden-explorer-dir");
    let layout3 = SessionLayout {
        tabs: Vec::new(),
        active: None,
        sidebar: Some(SidebarLayout {
            folder: missing_dir,
            visible: false,
            width: 260,
        }),
    };
    layout3.save(&data3.join("session")).unwrap();
    let window = make_session_window(app, store, &data3, None, true);
    window.restore_session(false);
    assert!(!window.explorer.has_folder());
    assert_toast(
        &window,
        ToastKind::Warning,
        "Could not restore 1 item from the previous session",
    );
    window.window.destroy();
    let _ = std::fs::remove_dir_all(&data3);
}
