//! Run Script dialog: discovers user scripts, builds a dynamic parameter form
//! from each script's metadata comment block, runs the script asynchronously
//! (optionally inside a bubblewrap sandbox), and delivers stdout to the editor.

mod commands_page;
mod launch;

pub(crate) use commands_page::CommandCallbacks;
pub use launch::StreamingScriptLaunch;

#[cfg(test)]
pub(super) use launch::run as run_for_smoke;

use crate::core::command_state::{CommandStateStore, RunDialogPage};

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::core::explorer;
use crate::core::recent::RecentDocuments;
use crate::core::script_state::{
    self, ResolvedBundledPreset, SavedFieldValue, ScriptDialogState, ScriptParams, ScriptStateStore,
};
#[cfg(test)]
use crate::core::scripts::FieldValue;
use crate::core::scripts::{
    self, CancelHandle, DiscoveredScript, FieldSpec, FieldType, FormEvaluation, FormTarget,
    InvocationContext, OutputMode, SandboxDefault, SandboxMode, ScriptDocument, ScriptMetadata,
    ScriptOutput, ScriptRunError, normalize_exclude_entry, resolve_existing_path,
};
use crate::ui::dialogs::{self, Response};
use crate::ui::display_path;
use crate::ui::toast::{self, ToastKind};

const SANDBOX_RO: u32 = 0;
const SANDBOX_WRITABLE: u32 = 1;
const SANDBOX_NONE: u32 = 2;
const SANDBOX_NEEDS_WRITE_CLASS: &str = "based-sandbox-needs-write";
const INVALID_PATH_CLASS: &str = "based-invalid-path";

const CHAIN_LINK_ICON_NAME: &str = "based-chain-link-symbolic";
const CHAIN_LINK_SVG: &str = include_str!("../../assets/based-chain-link-symbolic.svg");

fn ensure_chain_link_icon() {
    let icons_dir = crate::core::fsutil::data_home().join("based").join("icons");
    let svg_path = icons_dir
        .join("hicolor")
        .join("scalable")
        .join("actions")
        .join(format!("{CHAIN_LINK_ICON_NAME}.svg"));
    if fs::read_to_string(&svg_path).ok().as_deref() != Some(CHAIN_LINK_SVG)
        && let Some(parent) = svg_path.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        let _ = fs::write(&svg_path, CHAIN_LINK_SVG);
    }
    if let Some(display) = gtk::gdk::Display::default() {
        let theme = gtk::IconTheme::for_display(&display);
        if !theme.search_path().contains(&icons_dir) {
            theme.add_search_path(&icons_dir);
        }
    }
}

type OutputCallback = Box<dyn Fn(Option<ScriptDocument>, ScriptOutput)>;
type StreamScriptCallback = Box<dyn Fn(StreamingScriptLaunch)>;
type OpenDocsCallback = Box<dyn Fn()>;
type OpenScriptCallback = Box<dyn Fn(&Path)>;
type PinsChangedCallback = Box<dyn Fn()>;

fn missing_dependency_message(files: &[String]) -> Option<String> {
    match files {
        [] => None,
        [file] => Some(format!(
            "Missing dependency: “{file}”. Place it in the same folder as this script."
        )),
        _ => Some(format!(
            "Missing dependencies: “{}”. Place them in the same folder as this script.",
            files.join("”, “")
        )),
    }
}

/// Where the unified **Run Command or Script** dialog should open.
pub enum InitialRunTarget {
    Default,
    Command(String),
    ScriptPreset(PathBuf, String),
}

/// Weak handle to an open **Run Command or Script** dialog for pushing live
/// state updates without keeping the dialog alive after it closes.
#[derive(Clone)]
pub struct RunDialogHandle {
    commands_page: Option<std::rc::Weak<commands_page::CommandsPage>>,
}

impl RunDialogHandle {
    /// Refresh the Commands page's running indicators and Run/Stop button.
    /// Returns `false` if the dialog has already closed.
    pub fn refresh_running_commands(&self) -> bool {
        let Some(page) = self.commands_page.as_ref().and_then(std::rc::Weak::upgrade) else {
            return false;
        };
        page.refresh_running_state();
        true
    }

    #[cfg(test)]
    pub(super) fn for_smoke_test(
        parent: &adw::ApplicationWindow,
        store: CommandStateStore,
        initial_command: Option<String>,
        callbacks: CommandCallbacks,
    ) -> (adw::Dialog, Self) {
        let dialog = adw::Dialog::builder().content_width(600).build();
        let toasts = adw::ToastOverlay::new();
        let page = Rc::new(commands_page::CommandsPage::new_with_store(
            &dialog,
            &toasts,
            store,
            None,
            None,
            initial_command,
            callbacks,
        ));
        toasts.set_child(Some(&page.root));
        dialog.set_child(Some(&toasts));
        let handle = Self {
            commands_page: Some(Rc::downgrade(&page)),
        };
        let keep_alive = Cell::new(Some(page));
        dialog.connect_closed(move |_| {
            let _ = keep_alive.take();
        });
        dialog.present(Some(parent));
        (dialog, handle)
    }

    #[cfg(test)]
    pub(super) fn sidebar_label_for_test(&self, name: &str) -> Option<String> {
        self.commands_page
            .as_ref()
            .and_then(std::rc::Weak::upgrade)
            .and_then(|page| page.sidebar_label_for_test(name))
    }

    #[cfg(test)]
    pub(super) fn run_button_for_test(&self) -> Option<gtk::Button> {
        self.commands_page
            .as_ref()
            .and_then(std::rc::Weak::upgrade)
            .map(|page| page.run_button_for_test())
    }
}

/// Present the Run Command or Script dialog over `parent`.
#[allow(clippy::too_many_arguments)]
pub fn present_with_target(
    parent: &adw::ApplicationWindow,
    current_file: Option<PathBuf>,
    sidebar_root: Option<PathBuf>,
    target: InitialRunTarget,
    command_callbacks: CommandCallbacks,
    on_open_docs: impl Fn() + 'static,
    on_open_script: impl Fn(&Path) + 'static,
    on_output: impl Fn(Option<ScriptDocument>, ScriptOutput) + 'static,
    on_stream: impl Fn(StreamingScriptLaunch) + 'static,
    on_pins_changed: impl Fn() + 'static,
) -> RunDialogHandle {
    let initial_command = match &target {
        InitialRunTarget::Command(name) => Some(name.clone()),
        _ => None,
    };
    let state = Rc::new(DialogState::new(
        parent,
        current_file,
        sidebar_root,
        ScriptStateStore::default(),
        Some((command_callbacks, initial_command)),
        Box::new(on_open_docs),
        Box::new(on_open_script),
        Box::new(on_output),
        Box::new(on_stream),
        Box::new(on_pins_changed),
    ));
    state.wire_signals();
    match target {
        InitialRunTarget::ScriptPreset(script_path, preset_name) => {
            state.saved_state.borrow_mut().selected_script =
                Some(script_state::canonical_script_key(&script_path));
            state.load_initial_scripts();
            state.apply_preset(&preset_name);
            state.page_stack.set_visible_child_name("scripts");
        }
        InitialRunTarget::Command(name) => {
            state.load_initial_scripts();
            if let Some(page) = &state.commands_page {
                page.select_command(&name);
            }
            state.page_stack.set_visible_child_name("commands");
        }
        InitialRunTarget::Default => {
            state.load_initial_scripts();
            let last = CommandStateStore::default().load().last_page;
            let page_name = match last {
                RunDialogPage::Commands => "commands",
                RunDialogPage::Scripts => "scripts",
            };
            state.page_stack.set_visible_child_name(page_name);
        }
    }
    let handle = RunDialogHandle {
        commands_page: state.commands_page.as_ref().map(Rc::downgrade),
    };
    state.sync_header_for_page();
    state.dialog.present(Some(parent));
    if state.page_stack.visible_child_name().as_deref() == Some("commands")
        && let Some(page) = &state.commands_page
    {
        page.focus_initial();
    }
    handle
}

/// Run a pinned `(script_path, preset_name)` immediately without opening the
/// Run Script dialog. Shows a confirmation dialog if the preset uses
/// `No Sandbox`, validates the form and its active paths, runs asynchronously, and
/// delivers the resolved document (if any) via `on_output`.
#[allow(clippy::too_many_arguments)]
pub fn run_pinned_preset(
    parent: &adw::ApplicationWindow,
    script_path: PathBuf,
    preset_name: String,
    current_file: Option<PathBuf>,
    sidebar_root: Option<PathBuf>,
    on_toast: impl Fn(ToastKind, &str) + 'static,
    on_started: impl Fn(CancelHandle) + 'static,
    on_finished: impl Fn() + 'static,
    on_output: impl Fn(Option<ScriptDocument>, ScriptOutput) + 'static,
    on_stream: impl Fn(StreamingScriptLaunch) + 'static,
) {
    let state = ScriptStateStore::default().load();
    let key = script_state::canonical_script_key(&script_path);
    let Some(params) = state
        .presets_for(&key)
        .and_then(|m| m.get(&preset_name))
        .cloned()
    else {
        on_toast(ToastKind::Warning, "Pinned preset no longer exists");
        return;
    };

    let inspected = scripts::inspect_script(&script_path);
    if !inspected.executable {
        on_toast(ToastKind::Warning, "Pinned script is not executable");
        return;
    }
    if let Some(message) = missing_dependency_message(&inspected.missing_dependencies) {
        on_toast(ToastKind::Warning, &message);
        return;
    }
    let meta = match inspected.metadata {
        Ok(meta) => meta,
        Err(error) => {
            on_toast(
                ToastKind::Warning,
                &format!("Pinned script has a header error: {error}"),
            );
            return;
        }
    };

    let current_dir = current_file
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let initial_folder = current_dir
        .clone()
        .or_else(|| sidebar_root.clone())
        .unwrap_or_else(glib::home_dir);
    let bwrap_ok = scripts::bwrap_available();

    let effective_sandbox = params.sandbox.unwrap_or(meta.sandbox);
    let sandbox = if !bwrap_ok {
        SandboxMode::None
    } else {
        match effective_sandbox {
            SandboxDefault::ReadOnly => SandboxMode::ReadOnly,
            SandboxDefault::WritableDir => {
                let Some(allowed) = params
                    .writable_dir
                    .clone()
                    .or_else(|| state.writable_dir.clone())
                else {
                    on_toast(
                        ToastKind::Warning,
                        "Choose an allowed writable folder in Run Script first",
                    );
                    return;
                };
                if !allowed.is_dir() {
                    on_toast(ToastKind::Warning, "Allowed writable folder does not exist");
                    return;
                }
                SandboxMode::WritableDir(allowed)
            }
            SandboxDefault::None => SandboxMode::None,
        }
    };

    let mut form = scripts::evaluate(&meta, |id| params.fields.get(id).cloned());
    if let Some(error) = form.first_error() {
        on_toast(
            ToastKind::Warning,
            &format!(
                "Preset “{preset_name}”: {} Right-click the preset to edit it.",
                error.message
            ),
        );
        return;
    }
    if let Err(error) = scripts::validate_paths(
        &meta,
        &mut form.values,
        &initial_folder,
        &glib::home_dir(),
        &sandbox,
    ) {
        on_toast(
            ToastKind::Warning,
            &format!(
                "Preset “{preset_name}”: {} Right-click the preset to edit it.",
                error.message
            ),
        );
        return;
    }
    if let Some(warning) = form.diagnostics.first() {
        on_toast(
            ToastKind::Warning,
            &format!("Preset “{preset_name}”: {}", warning.message),
        );
    }
    let values = form.values;

    let unsandboxed = matches!(sandbox, SandboxMode::None);
    // A preset the user previously trusted skips the confirmation, but only
    // while bubblewrap is available (a forced `none` confirms again) and the
    // script (plus dependencies) still hashes to the granted content.
    let trusted = unsandboxed
        && params.trusted
        && bwrap_ok
        && params.trusted_hash.is_some()
        && scripts::trusted_content_hash(&script_path, &meta) == params.trusted_hash;
    let grant_trusted = Rc::new(Cell::new(false));
    let grant_cell = grant_trusted.clone();
    let error_parent = parent.downgrade();
    let launch = move || {
        if grant_cell.get() {
            let mut new_state = state.clone();
            if let Some(params) = new_state
                .presets
                .get_mut(&key)
                .and_then(|presets| presets.get_mut(&preset_name))
            {
                params.trusted = true;
                params.trusted_hash = scripts::trusted_content_hash(&script_path, &meta);
                if let Err(err) = ScriptStateStore::default().try_save(&new_state) {
                    on_toast(
                        ToastKind::Warning,
                        &format!("Could not save trusted preset: {err}"),
                    );
                }
            }
        }
        if unsandboxed {
            let inspected = scripts::inspect_script(&script_path);
            if !inspected.executable || inspected.metadata.as_ref() != Ok(&meta) {
                on_toast(
                    ToastKind::Warning,
                    "The pinned script changed. Launch the preset again.",
                );
                return;
            }
        }
        if let Some(message) = missing_dependency_message(&meta.missing_dependencies(&script_path))
        {
            on_toast(ToastKind::Warning, &message);
            return;
        }
        let effective_output = meta.effective_output(&values);
        let context = InvocationContext {
            current_file,
            current_dir,
            sandbox,
            output: effective_output,
        };
        if effective_output == OutputMode::Stream {
            let (args, env) = scripts::build_invocation(&meta, &values, &context);
            on_stream(StreamingScriptLaunch {
                script_path,
                preset_name: Some(preset_name.clone()),
                display_name: preset_name,
                args,
                env,
                context,
            });
            return;
        }
        let cancel = launch::run(script_path, &meta, &values, context, move |result| {
            on_finished();
            match result {
                Ok((document, output)) => on_output(document, output),
                Err(ScriptRunError::Cancelled) => {}
                Err(err) => {
                    if let Some(parent) = error_parent.upgrade() {
                        dialogs::ask(
                            &parent,
                            err.heading(),
                            &err.message(),
                            &[Response::new("close", "Close")],
                            "close",
                            "close",
                            |_| {},
                        );
                    }
                }
            }
        });
        on_started(cancel);
    };

    if trusted {
        launch();
    } else if unsandboxed {
        let confirm_cell = grant_trusted.clone();
        launch::confirm_unsandboxed(parent, true, move |trust| {
            confirm_cell.set(trust);
            launch();
        });
    } else {
        launch();
    }
}

#[cfg(test)]
pub(super) fn close_for_smoke(parent: &adw::ApplicationWindow) -> impl Fn() -> bool + use<> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let temp_root =
        std::env::temp_dir().join(format!("based-run-script-smoke-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp_root);
    let scripts_dir = temp_root.join("scripts");
    fs::create_dir_all(&scripts_dir).unwrap();
    let state_path = temp_root.join("script-state");

    let warning_pill = |form: &gtk::Box, warning: &str, index: i32, value: &str| {
        let pills = std::iter::successors(form.first_child(), |widget| widget.next_sibling())
            .filter_map(|widget| widget.downcast::<gtk::FlowBox>().ok())
            .find(|row| {
                row.child_at_index(0)
                    .and_then(|item| item.child())
                    .and_then(|widget| widget.downcast::<gtk::Label>().ok())
                    .is_some_and(|label| label.has_css_class("error") && label.text() == warning)
            })
            .unwrap();
        let pill = pills
            .child_at_index(index + 1)
            .unwrap()
            .child()
            .unwrap()
            .downcast::<gtk::Button>()
            .unwrap();
        assert!(pill.has_css_class("pill"));
        assert_eq!(
            pill.child()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap()
                .text(),
            value
        );
        if index == 0 {
            let (_, width, _, _) = pills.measure(gtk::Orientation::Horizontal, -1);
            let (_, height, _, _) = pills.measure(gtk::Orientation::Vertical, width);
            pills.allocate(width, height, -1, None);
            let label = pills
                .child_at_index(0)
                .unwrap()
                .child()
                .unwrap()
                .downcast::<gtk::Label>()
                .unwrap();
            let text_end =
                label.compute_bounds(&pills).unwrap().x() + label.layout().pixel_size().0 as f32;
            let pill_start = pill.compute_bounds(&pills).unwrap().x();
            let space = label.create_pango_layout(Some(" ")).pixel_size().0;
            assert_eq!((pill_start - text_end).round() as i32, space);
        }
        pill
    };

    let script_a = scripts_dir.join("alpha.sh");
    fs::write(
        &script_a,
        "#!/bin/sh\n# --- based-script ---\n# name = Alpha\n# [field.query]\n# type = text\n# default = init\n# [field.flag]\n# type = bool\n# default = false\n# --- end-based-script ---\necho ok\n",
    )
    .unwrap();
    fs::set_permissions(&script_a, fs::Permissions::from_mode(0o640)).unwrap();

    let script_b = scripts_dir.join("beta.sh");
    fs::write(
        &script_b,
        r#"#!/bin/sh
# --- based-script ---
# name = Beta
# [dependency.support]
# file = .support<&>.txt
# [dependency.extra]
# file = .extra.txt
# [field.count]
# type = int
# default = 5
# min = 1
# max = 20
# [section.details]
# label = Details
# [field.more]
# type = bool
# [field.notes]
# type = text
# visible_when = checked("more")
# [field.latitude]
# type = slider
# [field.latitude.option.strict]
# label = Strict Compatibility
# [field.latitude.option.radical]
# label = Radical Redesign
# [section.export]
# label = Export
# [field.export_note]
# type = text
# visible_when = checked("more")
# [rule.note_required]
# assert = !empty("notes")
# when = checked("more")
# target = section.details
# message = Fill in the notes.
# --- end-based-script ---
echo ok
"#,
    )
    .unwrap();
    fs::set_permissions(&script_b, fs::Permissions::from_mode(0o755)).unwrap();

    // First session: edit fields on Alpha, switch to Beta, edit Beta, then close.
    let state1 = Rc::new(DialogState::new(
        parent,
        None,
        None,
        ScriptStateStore::at(state_path.clone()),
        None,
        Box::new(|| {}),
        Box::new(|_| {}),
        Box::new(|_, _| {}),
        Box::new(|_| {}),
        Box::new(|| {}),
    ));
    state1.wire_signals();
    state1.load_scripts_from(&scripts_dir);
    assert_eq!(state1.selected_index.get(), Some(0));
    assert!(!state1.dependency_markers.borrow()[0].is_visible());
    {
        let markers = state1.dependency_markers.borrow();
        assert!(markers[1].is_visible());
        assert!(markers[1].has_css_class("script-missing-dependency"));
        assert_eq!(markers[1].accessible_role(), gtk::AccessibleRole::Img);
        assert_eq!(
            markers[1].tooltip_text().as_deref(),
            Some("Missing dependency")
        );
    }
    assert!(!state1.has_non_default_state());
    {
        let controls = state1.controls.borrow();
        if let FieldWidget::Text(ref entry) = controls[0].widget {
            entry.set_text("saved-query");
        }
        if let FieldWidget::Bool(ref check) = controls[1].widget {
            check.set_active(true);
        }
    }
    assert!(state1.has_non_default_state());
    let chmod_pill = warning_pill(
        &state1.form_box,
        "The script is not executable. Use this command:",
        0,
        "chmod +x",
    );
    assert_eq!(
        chmod_pill
            .cursor()
            .and_then(|cursor| cursor.name())
            .as_deref(),
        Some("pointer")
    );
    assert!(chmod_pill.tooltip_text().is_none());
    chmod_pill.emit_clicked();
    assert_ne!(
        fs::metadata(&script_a).unwrap().permissions().mode() & 0o111,
        0
    );
    assert!(state1.run_button.is_sensitive());
    assert!(state1.running_cancel.borrow().is_none());
    assert_eq!(
        state1.controls.borrow()[0].value(),
        FieldValue::Text("saved-query".into())
    );

    // Switch to Beta and modify its int field.
    if let Some(row) = state1.sidebar_list.row_at_index(1) {
        state1.sidebar_list.select_row(Some(&row));
    }
    assert_eq!(state1.selected_index.get(), Some(1));
    assert!(!state1.run_button.is_sensitive());
    for (index, name) in [".support<&>.txt", ".extra.txt"].into_iter().enumerate() {
        let pill = warning_pill(
            &state1.form_box,
            "Missing dependencies:",
            index as i32,
            name,
        );
        assert_eq!(
            pill.tooltip_text().as_deref(),
            Some("Place this file in the same folder as the script")
        );
        pill.emit_clicked();
        let copied = glib::MainContext::default()
            .block_on(parent.clipboard().read_text_future())
            .unwrap();
        assert_eq!(copied.as_deref(), Some(name));
    }
    fs::write(scripts_dir.join(".support<&>.txt"), "available").unwrap();
    fs::write(scripts_dir.join(".extra.txt"), "available").unwrap();
    state1.select_script(Some(1));
    assert!(!state1.dependency_markers.borrow()[1].is_visible());
    {
        let controls = state1.controls.borrow();
        let FieldWidget::Bool(ref check) = controls[1].widget else {
            panic!("missing controlling checkbox");
        };
        let FieldWidget::Text(ref notes) = controls[2].widget else {
            panic!("missing conditional notes field");
        };
        assert!(!controls[2].container.is_visible());
        let export_section = state1
            .sections
            .borrow()
            .iter()
            .find(|(id, _)| id == "export")
            .unwrap()
            .1
            .clone();
        assert!(!export_section.is_visible());
        assert!(!controls[4].container.is_visible());
        assert_eq!(controls[0].container.margin_top(), 0);
        assert_eq!(controls[1].container.parent().unwrap().margin_top(), 8);
        assert!(state1.run_button.is_sensitive());
        check.set_active(true);
        assert!(controls[2].container.is_visible());
        assert!(export_section.is_visible());
        assert!(controls[4].container.is_visible());
        assert_eq!(controls[2].container.margin_top(), 6);
        assert!(!state1.run_button.is_sensitive());
        assert_eq!(
            state1.diagnostics.borrow()[&FormTarget::Section("details".into())].text(),
            "Fill in the notes."
        );
        notes.set_text("Retained draft");
        assert!(state1.run_button.is_sensitive());
        check.set_active(false);
        assert!(!controls[2].container.is_visible());
        assert!(!export_section.is_visible());
        assert!(!controls[4].container.is_visible());
        assert_eq!(notes.text(), "Retained draft");
        let (_, preset) = state1.capture_current_script_params(true).unwrap();
        assert_eq!(
            preset.fields.get("latitude"),
            Some(&SavedFieldValue::Text("strict".into()))
        );
        let FieldWidget::Slider { scale, .. } = &controls[3].widget else {
            panic!("missing latitude slider");
        };
        assert_eq!(scale.parent(), Some(controls[3].container.clone().upcast()));
        let readout = scale
            .next_sibling()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap();
        assert_eq!(readout.text(), "Strict Compatibility");
        scale.set_value(1.0);
        assert_eq!(readout.text(), "Radical Redesign");
        scale.set_value(0.0);
    }
    {
        let controls = state1.controls.borrow();
        if let FieldWidget::Int(ref spin) = controls[0].widget {
            spin.set_value(12.0);
        }
    }
    state1.capture_current_script_state();
    state1.flush_state();
    drop(state1);
    // Reset the fixture so the second session can test the context-menu action too.
    fs::set_permissions(&script_a, fs::Permissions::from_mode(0o640)).unwrap();

    // Second session: Beta should be selected with count=12, and switching to Alpha restores its edits.
    let opened_scripts = Rc::new(RefCell::new(Vec::<PathBuf>::new()));
    let opened_scripts_cb = opened_scripts.clone();
    let state = Rc::new(DialogState::new(
        parent,
        None,
        None,
        ScriptStateStore::at(state_path),
        None,
        Box::new(|| {}),
        Box::new(move |path| opened_scripts_cb.borrow_mut().push(path.to_path_buf())),
        Box::new(|_, _| {}),
        Box::new(|_| {}),
        Box::new(|| {}),
    ));
    let weak = Rc::downgrade(&state);
    state.wire_signals();
    state.load_scripts_from(&scripts_dir);
    assert_eq!(state.selected_index.get(), Some(1));
    assert_eq!(state.controls.borrow()[0].value(), FieldValue::Int(12));
    assert!(state.has_non_default_state());

    // Resetting Beta restores default (5).
    state.reset_current_script();
    assert_eq!(state.controls.borrow()[0].value(), FieldValue::Int(5));
    assert!(!state.has_non_default_state());

    // Switching to Alpha restores saved-query and true.
    if let Some(row) = state.sidebar_list.row_at_index(0) {
        state.sidebar_list.select_row(Some(&row));
    }
    assert_eq!(
        state.controls.borrow()[0].value(),
        FieldValue::Text("saved-query".into())
    );
    assert_eq!(state.controls.borrow()[1].value(), FieldValue::Bool(true));

    // Save a preset on Alpha, reset Alpha, then reload, edit, Ctrl+S save, and delete it.
    let presets_label = || {
        state
            .presets_button
            .borrow()
            .as_ref()
            .and_then(|btn| btn.label())
            .map(|s| s.to_string())
    };
    assert_eq!(presets_label().as_deref(), Some("Presets"));
    assert!(state.save_preset_from_current("My Setup"));
    assert_eq!(presets_label().as_deref(), Some("My Setup"));
    state.reset_current_script();
    assert_eq!(presets_label().as_deref(), Some("Presets"));
    assert_eq!(
        state.controls.borrow()[0].value(),
        FieldValue::Text("init".into())
    );
    assert_eq!(state.controls.borrow()[1].value(), FieldValue::Bool(false));
    state.apply_preset("My Setup");
    assert_eq!(presets_label().as_deref(), Some("My Setup"));
    assert_eq!(
        state.controls.borrow()[0].value(),
        FieldValue::Text("saved-query".into())
    );
    assert_eq!(state.controls.borrow()[1].value(), FieldValue::Bool(true));
    if let FieldWidget::Bool(check) = &state.controls.borrow()[1].widget {
        check.set_active(false);
    }
    assert_eq!(presets_label().as_deref(), Some("• My Setup"));
    assert!(state.handle_save_preset_shortcut());
    assert_eq!(presets_label().as_deref(), Some("My Setup"));
    state.delete_preset("My Setup");
    assert_eq!(presets_label().as_deref(), Some("Presets"));
    assert!(
        state
            .saved_state
            .borrow()
            .presets_for(&script_state::canonical_script_key(&script_a))
            .is_none()
    );

    state.dialog.present(Some(parent));
    let selected_row = state.sidebar_list.selected_row().unwrap();
    let file_row = selected_row.child().unwrap().last_child().unwrap();
    let sidebar_subtitle = file_row
        .first_child()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(sidebar_subtitle.text(), "alpha.sh");
    let marker = sidebar_subtitle
        .next_sibling()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert!(marker.has_css_class("script-not-executable"));
    assert_eq!(marker.text(), " ■");
    assert_eq!(
        marker.tooltip_text().as_deref(),
        Some("Not installed and not executable")
    );
    assert!(!state.run_button.is_sensitive());
    let beta_row = state.sidebar_list.row_at_index(1).unwrap();
    state.sidebar_list.select_row(Some(&beta_row));
    if let FieldWidget::Int(ref spin) = state.controls.borrow()[0].widget {
        spin.set_value(9.0);
    }
    state.open_script_context_menu(&selected_row, &script_a, 8.0, 8.0);
    assert_eq!(state.selected_index.get(), Some(0));
    assert_eq!(
        state.sidebar_list.selected_row().as_ref(),
        Some(&selected_row)
    );
    let menu = selected_row
        .last_child()
        .unwrap()
        .downcast::<gtk::Popover>()
        .unwrap();
    assert!(menu.has_css_class("based-menu-popover"));
    assert!(menu.has_css_class("based-trim-popover"));
    let menu_content = menu.child().unwrap().downcast::<gtk::Box>().unwrap();
    assert_eq!(menu_content.margin_top(), 6);
    assert_eq!(menu_content.spacing(), 2);
    let open_in_tab = menu
        .child()
        .unwrap()
        .first_child()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    assert!(open_in_tab.is_focus());
    assert_eq!(
        open_in_tab
            .child()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap()
            .text(),
        "Open in editor"
    );
    menu.popdown();
    assert_eq!(
        state.handle_navigation_key(
            selected_row.upcast_ref(),
            gtk::gdk::Key::Menu,
            gtk::gdk::ModifierType::empty(),
        ),
        glib::Propagation::Stop
    );
    let keyboard_menu = selected_row
        .last_child()
        .unwrap()
        .downcast::<gtk::Popover>()
        .unwrap();
    assert!(keyboard_menu.is_visible());
    assert!(keyboard_menu.has_css_class("based-menu-popover"));
    keyboard_menu.popdown();
    // Reopen for the remaining assertions below.
    state.open_script_context_menu(&selected_row, &script_a, 8.0, 8.0);
    let menu = selected_row
        .last_child()
        .unwrap()
        .downcast::<gtk::Popover>()
        .unwrap();
    let open_in_tab = menu
        .child()
        .unwrap()
        .first_child()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    assert_eq!(
        open_in_tab
            .child()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap()
            .text(),
        "Open in editor"
    );
    open_in_tab.emit_clicked();
    assert_eq!(
        opened_scripts.borrow().as_slice(),
        std::slice::from_ref(&script_a)
    );
    let make_executable = open_in_tab
        .next_sibling()
        .unwrap()
        .next_sibling()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    assert_eq!(
        make_executable
            .child()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap()
            .text(),
        "Make executable"
    );
    make_executable.emit_clicked();
    assert_eq!(state.selected_index.get(), Some(0));
    let beta_row = state.sidebar_list.row_at_index(1).unwrap();
    state.sidebar_list.select_row(Some(&beta_row));
    assert_eq!(state.controls.borrow()[0].value(), FieldValue::Int(9));
    let alpha_row = state.sidebar_list.row_at_index(0).unwrap();
    state.sidebar_list.select_row(Some(&alpha_row));
    assert!(state.run_button.is_sensitive());
    let marker = state
        .sidebar_list
        .selected_row()
        .unwrap()
        .child()
        .unwrap()
        .last_child()
        .unwrap()
        .first_child()
        .unwrap()
        .next_sibling()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert!(marker.has_css_class("script-uninstalled"));
    assert_eq!(marker.text(), " ●");
    assert_eq!(marker.tooltip_text().as_deref(), Some("Not installed"));
    assert!(state.running_cancel.borrow().is_none());
    let mode = fs::metadata(&script_a).unwrap().permissions().mode();
    assert_ne!(mode & 0o111, 0);
    assert_eq!(mode & 0o666, 0o640);
    assert_eq!(
        state.controls.borrow()[0].value(),
        FieldValue::Text("saved-query".into())
    );

    let title_col = state.form_header.first_child().unwrap();
    let heading = title_col
        .first_child()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(heading.text(), "Alpha");
    assert_eq!(
        title_col
            .next_sibling()
            .unwrap()
            .downcast::<gtk::MenuButton>()
            .unwrap()
            .label()
            .as_deref(),
        Some("Presets")
    );

    let path_button = heading
        .next_sibling()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    assert!(path_button.tooltip_text().is_none());
    // No explicit cursor: the default arrow applies, like other buttons.
    assert!(path_button.cursor().is_none());
    let path_label = path_button
        .child()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert!(path_label.tooltip_text().is_none());
    path_button.emit_clicked();
    let copied_path = glib::MainContext::default()
        .block_on(parent.clipboard().read_text_future())
        .unwrap();
    assert_eq!(
        copied_path.as_deref(),
        Some(script_a.display().to_string().as_str())
    );

    // Test two-click arming and disarming between delete actions in the sidebar context menu,
    // and verify row marker tooltips are suppressed while the context menu is open.
    assert!(marker.has_tooltip());
    assert!(state.save_preset_from_current("Armed test"));
    let alpha_row = state.sidebar_list.row_at_index(0).unwrap();
    state.open_script_context_menu(&alpha_row, &script_a, 8.0, 8.0);
    assert!(!marker.has_tooltip());
    let armed_menu = alpha_row
        .last_child()
        .unwrap()
        .downcast::<gtk::Popover>()
        .unwrap();
    let delete_all_btn = armed_menu
        .child()
        .unwrap()
        .last_child()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    let delete_only_btn = delete_all_btn
        .prev_sibling()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    assert!(delete_all_btn.is_visible());
    assert_eq!(
        delete_only_btn
            .child()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap()
            .text(),
        "Delete script only"
    );
    delete_only_btn.emit_clicked();
    assert!(delete_only_btn.has_css_class("error"));
    assert!(!delete_all_btn.has_css_class("error"));
    assert!(armed_menu.is_visible());
    assert!(script_a.exists());
    delete_all_btn.emit_clicked();
    assert!(!delete_only_btn.has_css_class("error"));
    assert!(delete_all_btn.has_css_class("error"));
    assert!(armed_menu.is_visible());
    assert!(script_a.exists());
    armed_menu.popdown();
    assert!(marker.has_tooltip());
    assert_eq!(marker.tooltip_text().as_deref(), Some("Not installed"));
    state.delete_preset("Armed test");

    // Installing a browsed script moves its presets, active preset, draft, and pins.
    let external_dir = temp_root.join("external");
    let installed_dir = temp_root.join("installed");
    fs::create_dir_all(&external_dir).unwrap();
    let external_script = external_dir.join("gamma.sh");
    fs::write(
        &external_script,
        "#!/bin/sh\n# --- based-script ---\n# name = Gamma\n# [field.query]\n# type = text\n# default = init\n# --- end-based-script ---\necho ok\n",
    )
    .unwrap();
    fs::set_permissions(&external_script, fs::Permissions::from_mode(0o755)).unwrap();
    let gamma_idx = {
        let mut scripts = state.scripts.borrow_mut();
        scripts.push(scripts::inspect_script(&external_script));
        scripts.len() - 1
    };
    state.rebuild_sidebar(Some(gamma_idx));
    if let FieldWidget::Text(ref entry) = state.controls.borrow()[0].widget {
        entry.set_text("my-val");
    }
    assert!(state.save_preset_from_current("MyPresets"));
    state.toggle_preset_pin("MyPresets");
    if let FieldWidget::Text(ref entry) = state.controls.borrow()[0].widget {
        entry.set_text("my-val-tweaked");
    }
    assert_eq!(presets_label().as_deref(), Some("• MyPresets"));
    state.install_script_to(&external_script, &installed_dir, OsStr::new("gamma.sh"));
    let installed_script = installed_dir.join("gamma.sh");
    assert!(installed_script.exists());
    assert_eq!(state.selected_script().unwrap().path, installed_script);
    assert_eq!(
        state.controls.borrow()[0].value(),
        FieldValue::Text("my-val-tweaked".into())
    );
    assert_eq!(presets_label().as_deref(), Some("• MyPresets"));
    let external_key = script_state::canonical_script_key(&external_script);
    let installed_key = script_state::canonical_script_key(&installed_script);
    let persisted = state.state_store.load();
    assert!(persisted.presets_for(&external_key).is_none());
    assert!(!persisted.scripts.contains_key(&external_key));
    assert!(!persisted.is_pinned(&external_key, "MyPresets"));
    assert_eq!(
        persisted
            .presets_for(&installed_key)
            .and_then(|m| m.get("MyPresets"))
            .and_then(|p| p.fields.get("query")),
        Some(&SavedFieldValue::Text("my-val".into()))
    );
    assert_eq!(persisted.active_preset(&installed_key), Some("MyPresets"));
    assert_eq!(
        persisted
            .scripts
            .get(&installed_key)
            .and_then(|p| p.fields.get("query")),
        Some(&SavedFieldValue::Text("my-val-tweaked".into()))
    );
    assert!(persisted.is_pinned(&installed_key, "MyPresets"));
    state.scripts.borrow_mut().pop();
    state.rebuild_sidebar(Some(0));

    // Orphaned presets status bar: hidden when none exist, visible with count when
    // orphans exist, opens popover, supports right-pane inspect, returning to script
    // without wiping its loaded preset, relinking, and deletion.
    assert!(!state.orphan_bar.is_visible());
    assert!(state.save_preset_from_current("AlphaPreset"));
    assert_eq!(presets_label().as_deref(), Some("AlphaPreset"));
    let missing_script = temp_root.join("gone.sh");
    {
        let mut s = state.saved_state.borrow().clone();
        let mut ghost_params = ScriptParams::default();
        ghost_params
            .fields
            .insert("query".into(), SavedFieldValue::Text("ghost-query".into()));
        s.save_preset(missing_script.clone(), "GhostPreset", ghost_params)
            .unwrap();
        assert!(state.commit_preset_state(s));
    }
    state.refresh_orphan_bar();
    assert!(state.orphan_bar.is_visible());
    assert_eq!(state.orphan_label.text(), "× 1");
    assert_eq!(
        state
            .orphan_button
            .cursor()
            .and_then(|c| c.name())
            .as_deref(),
        Some("pointer")
    );
    state.open_orphan_popover();
    assert!(state.orphan_popover.is_visible());
    state.orphan_popover.popdown();
    assert!(
        state
            .writable_dir_popover
            .has_css_class("based-trim-popover")
    );

    // Inspecting an orphaned preset unselects the script row and shows the summary pane;
    // re-selecting script_a restores its loaded preset values without a dirty dot.
    state.inspect_orphaned_preset(&missing_script, "GhostPreset");
    assert!(state.sidebar_list.selected_row().is_none());
    assert_eq!(
        state.showing_orphan_preset.borrow().as_ref(),
        Some(&(missing_script.clone(), "GhostPreset".to_string()))
    );
    assert!(!state.run_button.is_sensitive());
    assert!(!state.sandbox_dropdown.is_sensitive());

    let alpha_row = state.sidebar_list.row_at_index(0).unwrap();
    state.sidebar_list.select_row(Some(&alpha_row));
    assert!(state.showing_orphan_preset.borrow().is_none());
    assert_eq!(state.selected_script().unwrap().path, script_a);
    assert_eq!(
        state.controls.borrow()[0].value(),
        FieldValue::Text("saved-query".into())
    );
    assert_eq!(presets_label().as_deref(), Some("AlphaPreset"));
    state.delete_preset("AlphaPreset");

    // Rename and relink the orphaned preset to script_a, and verify duplicate-name
    // tooltip disambiguation in the popover.
    let missing_other = temp_root.join("other-gone.sh");
    {
        let mut s = state.saved_state.borrow().clone();
        s.save_preset(
            missing_other.clone(),
            "GhostPreset",
            ScriptParams::default(),
        )
        .unwrap();
        s.save_preset(
            missing_other.clone(),
            "UniqueGhost",
            ScriptParams::default(),
        )
        .unwrap();
        assert!(state.commit_preset_state(s));
    }
    state.open_orphan_popover();
    let orphan_content = state.orphan_popover.child().unwrap();
    let orphan_header = orphan_content
        .first_child()
        .unwrap()
        .downcast::<gtk::Label>()
        .unwrap();
    assert_eq!(orphan_header.text(), "ORPHANED PRESETS");
    assert_eq!(orphan_header.margin_bottom(), 0);
    assert!(orphan_header.has_css_class("based-popover-header"));
    assert!(!orphan_header.is_focusable());
    assert_eq!(orphan_header.halign(), gtk::Align::Start);
    assert_eq!(orphan_header.ellipsize(), gtk::pango::EllipsizeMode::None);
    assert!(state.orphan_popover.has_css_class("based-trim-popover"));
    // Header label, then separator, then the preset list.
    let orphan_list = orphan_header
        .next_sibling()
        .unwrap()
        .next_sibling()
        .unwrap();
    let dup1 = orphan_list
        .first_child()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    // Header-to-separator and separator-to-first-row gaps standardize at 6px.
    gtk::test_widget_wait_for_draw(&state.orphan_popover);
    let orphan_separator = orphan_header.next_sibling().unwrap();
    let orphan_popover_widget: &gtk::Widget = state.orphan_popover.upcast_ref();
    let top_bottom = |widget: &gtk::Widget| {
        let rect = widget.compute_bounds(orphan_popover_widget).unwrap();
        (rect.y(), rect.y() + rect.height())
    };
    let (_, orphan_header_bottom) = top_bottom(orphan_header.upcast_ref());
    let (orphan_sep_top, orphan_sep_bottom) = top_bottom(&orphan_separator);
    let (dup1_top, _) = top_bottom(dup1.upcast_ref());
    assert_eq!(orphan_sep_top - orphan_header_bottom, 6.0);
    assert_eq!(dup1_top - orphan_sep_bottom, 6.0);
    let dup2 = dup1
        .next_sibling()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    let unique = dup2
        .next_sibling()
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    assert_eq!(dup1.tooltip_text().as_deref(), Some("gone.sh"));
    assert_eq!(dup2.tooltip_text().as_deref(), Some("other-gone.sh"));
    assert!(unique.tooltip_text().is_none());
    state.orphan_popover.popdown();
    state.delete_preset_for_path(&missing_other, "GhostPreset");
    state.delete_preset_for_path(&missing_other, "UniqueGhost");

    state.inspect_orphaned_preset(&missing_script, "GhostPreset");
    assert!(state.rename_preset_for_path(&missing_script, "GhostPreset", "RenamedGhost"));
    assert_eq!(
        state.showing_orphan_preset.borrow().as_ref(),
        Some(&(missing_script.clone(), "RenamedGhost".to_string()))
    );

    assert!(state.relink_preset_to(&missing_script, "RenamedGhost", &script_a));
    assert!(!state.orphan_bar.is_visible());
    assert!(state.showing_orphan_preset.borrow().is_none());
    assert_eq!(state.selected_script().unwrap().path, script_a);
    assert_eq!(
        state.controls.borrow()[0].value(),
        FieldValue::Text("ghost-query".into())
    );
    assert_eq!(presets_label().as_deref(), Some("RenamedGhost"));
    let script_a_key = script_state::canonical_script_key(&script_a);
    let after_relink = state.state_store.load();
    assert!(after_relink.presets_for(&missing_script).is_none());
    assert!(
        after_relink
            .presets_for(&script_a_key)
            .and_then(|m| m.get("RenamedGhost"))
            .is_some()
    );

    // Delete the relinked preset.
    state.delete_preset_for_path(&script_a_key, "RenamedGhost");
    assert!(
        state
            .state_store
            .load()
            .presets_for(&script_a_key)
            .is_none()
    );
    state.rebuild_sidebar(Some(0));

    // The desktop may not support trashing files on the temporary filesystem.
    let probe = temp_root.join("trash-probe");
    fs::write(&probe, "").unwrap();
    if gio::File::for_path(&probe)
        .trash(None::<&gio::Cancellable>)
        .is_ok()
    {
        for (path, delete_presets) in [(&script_a, false), (&script_b, true)] {
            let key = script_state::canonical_script_key(path);
            assert!(state.save_preset_from_current("Keep or delete"));
            state.toggle_preset_pin("Keep or delete");
            if !delete_presets {
                let beta_row = state.sidebar_list.row_at_index(1).unwrap();
                state.sidebar_list.select_row(Some(&beta_row));
            }
            state.trash_script(path, delete_presets.then_some(key.as_path()));
            assert!(!path.exists());
            let saved = state.state_store.load();
            assert_eq!(saved.presets_for(&key).is_some(), !delete_presets);
            assert_eq!(saved.is_pinned(&key, "Keep or delete"), !delete_presets);
            if !delete_presets {
                assert_eq!(state.selected_script().unwrap().path, script_b);
            }
        }
        assert!(state.scripts.borrow().is_empty());
        assert!(state.selected_index.get().is_none());
    }
    state.dialog.close();
    let _ = fs::remove_dir_all(&temp_root);
    move || weak.upgrade().is_none()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PathFilterState {
    include: Vec<PathBuf>,
    exclude: Vec<String>,
}

impl PathFilterState {
    fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExcludeEntryKind {
    Path,
    Glob,
    Pattern,
}

fn classify_exclude_entry(entry: &str) -> ExcludeEntryKind {
    if entry.contains('*') || entry.contains('?') || entry.contains('[') {
        ExcludeEntryKind::Glob
    } else if Path::new(entry).is_absolute() {
        ExcludeEntryKind::Path
    } else {
        ExcludeEntryKind::Pattern
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathRowColumn {
    Row,
    Toggle,
    Remove,
}

fn has_nav_modifier(state: gtk::gdk::ModifierType) -> bool {
    !(state
        & (gtk::gdk::ModifierType::SHIFT_MASK
            | gtk::gdk::ModifierType::CONTROL_MASK
            | gtk::gdk::ModifierType::ALT_MASK
            | gtk::gdk::ModifierType::SUPER_MASK))
        .is_empty()
}

fn grab_keyboard_focus(widget: &impl IsA<gtk::Widget>) -> bool {
    if let Some(window) = widget
        .root()
        .and_then(|root| root.downcast::<gtk::Window>().ok())
    {
        window.set_focus_visible(true);
    }
    widget.grab_focus()
}

fn grab_entry_focus_without_selecting(entry: &gtk::Entry) -> bool {
    if let Some(window) = entry
        .root()
        .and_then(|root| root.downcast::<gtk::Window>().ok())
    {
        window.set_focus_visible(true);
    }
    entry.grab_focus_without_selecting()
}

fn focus_widget(widget: &gtk::Widget) -> bool {
    if let Some(window) = widget
        .root()
        .and_then(|root| root.downcast::<gtk::Window>().ok())
    {
        window.set_focus_visible(true);
    }
    widget.grab_focus() || widget.child_focus(gtk::DirectionType::TabForward)
}

fn is_same_or_descendant(widget: &gtk::Widget, ancestor: &gtk::Widget) -> bool {
    widget == ancestor || widget.is_ancestor(ancestor)
}

fn find_paths_list(container: &gtk::Box) -> Option<gtk::ListBox> {
    let mut child = container.first_child();
    while let Some(widget) = child {
        if let Ok(list) = widget.clone().downcast::<gtk::ListBox>() {
            return Some(list);
        }
        child = widget.next_sibling();
    }
    None
}

fn focus_path_row(list: &gtk::ListBox, row_idx: i32, column: PathRowColumn) -> bool {
    let Some(list_row) = list.row_at_index(row_idx) else {
        return false;
    };
    match column {
        PathRowColumn::Row => grab_keyboard_focus(&list_row),
        PathRowColumn::Remove => list_row.child().and_then(|c| c.last_child()).map_or_else(
            || grab_keyboard_focus(&list_row),
            |w| grab_keyboard_focus(&w),
        ),
        PathRowColumn::Toggle => {
            if let Some(row_box) = list_row.child() {
                let mut child = row_box.first_child();
                while let Some(widget) = child {
                    if widget.is::<gtk::Button>()
                        && (widget.has_css_class("script-path-include-icon")
                            || widget.has_css_class("script-path-exclude-icon"))
                    {
                        return grab_keyboard_focus(&widget);
                    }
                    child = widget.next_sibling();
                }
            }
            grab_keyboard_focus(&list_row)
        }
    }
}

fn find_path_entry_for_list(list: &gtk::ListBox) -> Option<gtk::Entry> {
    let actions = list.next_sibling()?;
    let mut child = actions.first_child();
    while let Some(widget) = child {
        if let Ok(entry) = widget.clone().downcast::<gtk::Entry>() {
            return Some(entry);
        }
        child = widget.next_sibling();
    }
    None
}

fn focus_after_list_mutation(list: &gtk::ListBox, target_row: usize, column: PathRowColumn) {
    let mut count = 0i32;
    while list.row_at_index(count).is_some() {
        count += 1;
    }
    if count > 0 {
        let clamped = (target_row as i32).min(count - 1);
        focus_path_row(list, clamped, column);
    } else if let Some(entry) = find_path_entry_for_list(list) {
        grab_entry_focus_without_selecting(&entry);
    }
}

enum FieldWidget {
    Text(gtk::Entry),
    Multiline(gtk::TextBuffer),
    Int(gtk::SpinButton),
    Bool(gtk::CheckButton),
    Choice {
        dropdown: gtk::DropDown,
        options: Vec<String>,
    },
    Slider {
        scale: gtk::Scale,
        options: Vec<String>,
    },
    PathEntry(gtk::Entry),
    Paths(Rc<RefCell<PathFilterState>>),
    List(gtk::TextBuffer),
}

struct FieldControl {
    spec: FieldSpec,
    widget: FieldWidget,
    container: gtk::Box,
    invalid_saved: Rc<RefCell<Option<SavedFieldValue>>>,
    touched: Rc<Cell<bool>>,
}

impl FieldControl {
    #[cfg(test)]
    fn value(&self) -> FieldValue {
        scripts::normalize(&self.spec, Some(self.raw_saved_value())).unwrap()
    }

    fn raw_saved_value(&self) -> SavedFieldValue {
        if let Some(value) = self.invalid_saved.borrow().as_ref() {
            return value.clone();
        }
        match &self.widget {
            FieldWidget::Text(entry) | FieldWidget::PathEntry(entry) => {
                SavedFieldValue::Text(entry.text().to_string())
            }
            FieldWidget::Multiline(buffer) | FieldWidget::List(buffer) => {
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
                SavedFieldValue::Text(text.to_string())
            }
            FieldWidget::Int(spin) => SavedFieldValue::Text(spin.text().to_string()),
            FieldWidget::Bool(check) => {
                SavedFieldValue::Text(if check.is_active() { "true" } else { "false" }.to_string())
            }
            FieldWidget::Choice { dropdown, options } => {
                let idx = dropdown.selected() as usize;
                SavedFieldValue::Text(options.get(idx).cloned().unwrap_or_default())
            }
            FieldWidget::Slider { scale, options } => {
                SavedFieldValue::Text(slider_option(scale, options).cloned().unwrap_or_default())
            }
            FieldWidget::Paths(paths) => {
                let state = paths.borrow();
                SavedFieldValue::Paths {
                    include: state
                        .include
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect(),
                    exclude: state.exclude.clone(),
                }
            }
        }
    }

    fn is_default(&self) -> bool {
        if self.invalid_saved.borrow().is_some() {
            return false;
        }
        match &self.widget {
            FieldWidget::Text(entry) if self.spec.field_type == FieldType::Int => {
                entry.text().parse::<i64>().ok() == Some(scripts::default_int(&self.spec))
            }
            FieldWidget::Text(entry) | FieldWidget::PathEntry(entry) => {
                entry.text().as_str() == self.spec.default.as_deref().unwrap_or("")
            }
            FieldWidget::Multiline(buffer) | FieldWidget::List(buffer) => {
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
                text.as_str() == self.spec.default.as_deref().unwrap_or("")
            }
            FieldWidget::Int(spin) => {
                spin.text().parse::<i64>().ok() == Some(scripts::default_int(&self.spec))
            }
            FieldWidget::Bool(check) => check.is_active() == default_bool_value(&self.spec),
            FieldWidget::Choice { dropdown, options } => {
                dropdown.selected() as usize == default_option_index(&self.spec, options)
            }
            FieldWidget::Slider { scale, options } => {
                slider_option(scale, options)
                    == options.get(default_option_index(&self.spec, options))
            }
            FieldWidget::Paths(paths) => paths.borrow().is_empty(),
        }
    }
}

fn slider_option<'a, T>(scale: &gtk::Scale, options: &'a [T]) -> Option<&'a T> {
    let index = usize::try_from(scale.value().round() as i64).ok()?;
    options.get(index.min(options.len().saturating_sub(1)))
}

fn default_bool_value(spec: &FieldSpec) -> bool {
    matches!(spec.default.as_deref(), Some("true" | "1"))
}

fn default_option_index(spec: &FieldSpec, options: &[String]) -> usize {
    let max_idx = options.len().saturating_sub(1);
    spec.default
        .as_deref()
        .and_then(|def| options.iter().position(|o| o == def))
        .unwrap_or(0)
        .min(max_idx)
}

struct DialogState {
    dialog: adw::Dialog,
    toolbar: adw::ToolbarView,
    toasts: adw::ToastOverlay,
    page_stack: gtk::Stack,
    commands_page: Option<Rc<commands_page::CommandsPage>>,
    has_missing_bundled: Cell<bool>,
    browse_button: gtk::Button,
    install_bundled_button: gtk::MenuButton,
    guide_button: gtk::Button,
    run_button: gtk::Button,
    sidebar_scroll: gtk::ScrolledWindow,
    sidebar_list: gtk::ListBox,
    orphan_bar: gtk::Box,
    orphan_button: gtk::Button,
    orphan_label: gtk::Label,
    orphan_popover: gtk::Popover,
    showing_orphan_preset: RefCell<Option<(PathBuf, String)>>,
    dependency_markers: RefCell<Vec<gtk::Box>>,
    form_header: gtk::Box,
    form_scroll: gtk::ScrolledWindow,
    form_box: gtk::Box,
    footer: gtk::Box,
    sandbox_dropdown: gtk::DropDown,
    writable_dir_button: gtk::Button,
    writable_dir_popover: gtk::Popover,
    running_box: gtk::Box,
    spinner: gtk::Spinner,
    current_file: Option<PathBuf>,
    current_dir: Option<PathBuf>,
    sidebar_root: Option<PathBuf>,
    writable_dir_override: RefCell<Option<PathBuf>>,
    bwrap_ok: bool,
    scripts: RefCell<Vec<DiscoveredScript>>,
    selected_index: Cell<Option<usize>>,
    controls: RefCell<Vec<FieldControl>>,
    sections: RefCell<Vec<(String, gtk::Box)>>,
    diagnostics: RefCell<HashMap<FormTarget, gtk::Label>>,
    presets_button: RefCell<Option<gtk::MenuButton>>,
    state_store: ScriptStateStore,
    saved_state: RefCell<ScriptDialogState>,
    duplicate_flash_gens: RefCell<HashMap<usize, u64>>,
    rebuilding_sidebar: Cell<bool>,
    running_cancel: RefCell<Option<CancelHandle>>,
    on_open_docs: OpenDocsCallback,
    on_open_script: OpenScriptCallback,
    on_output: OutputCallback,
    on_stream: StreamScriptCallback,
    on_pins_changed: PinsChangedCallback,
}

/// True when the active form has a non-empty `writable` output folder but the
/// sandbox selector is on Read-Only, so running would be rejected. Inactive
/// (hidden or disabled) fields are absent from `form.values`, matching the
/// launch-time validation in `scripts::validate_paths`.
fn sandbox_needs_write_warning(
    bwrap_ok: bool,
    selected: u32,
    metadata: &ScriptMetadata,
    form: &FormEvaluation,
) -> bool {
    bwrap_ok
        && selected == SANDBOX_RO
        && metadata
            .fields
            .iter()
            .filter(|field| field.writable)
            .any(|field| {
                form.values.iter().any(|(id, value)| {
                    id == &field.id
                        && matches!(value, scripts::FieldValue::Text(text) if !text.is_empty())
                })
            })
}

/// True when an active `writable` output folder resolves to an existing
/// directory outside `allowed`, so running in WritableDir mode would be
/// rejected. Destinations that do not resolve to an existing folder are not
/// this mismatch; they fail with their own diagnostic at launch.
fn writable_dest_outside_allowed(
    metadata: &ScriptMetadata,
    form: &FormEvaluation,
    allowed: &Path,
    base: &Path,
    home: &Path,
) -> bool {
    let Some(allowed) = allowed.canonicalize().ok() else {
        return false;
    };
    metadata
        .fields
        .iter()
        .filter(|field| field.writable)
        .any(|field| {
            form.values.iter().any(|(id, value)| {
                id == &field.id
                    && matches!(value, scripts::FieldValue::Text(text)
                    if !text.is_empty()
                        && resolve_existing_path(text, base, home).is_some_and(|resolved| {
                            resolved.is_dir() && !resolved.starts_with(&allowed)
                        }))
            })
        })
}

/// True when a `dir`/`file` entry's text is empty (optional fields may stay
/// blank) or resolves to an existing folder/file, matching the existence
/// check `validate_paths` applies at launch.
fn path_field_value_is_valid(is_dir: bool, text: &str, base: &Path, home: &Path) -> bool {
    text.trim().is_empty()
        || resolve_existing_path(text, base, home).is_some_and(|resolved| {
            if is_dir {
                resolved.is_dir()
            } else {
                resolved.is_file()
            }
        })
}

impl DialogState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        _parent: &adw::ApplicationWindow,
        current_file: Option<PathBuf>,
        sidebar_root: Option<PathBuf>,
        state_store: ScriptStateStore,
        commands_init: Option<(CommandCallbacks, Option<String>)>,
        on_open_docs: OpenDocsCallback,
        on_open_script: OpenScriptCallback,
        on_output: OutputCallback,
        on_stream: StreamScriptCallback,
        on_pins_changed: PinsChangedCallback,
    ) -> Self {
        let current_dir = current_file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let bwrap_ok = scripts::bwrap_available();
        let saved_state = state_store.load();
        let initial_writable = saved_state.writable_dir.clone();

        let dialog = adw::Dialog::builder()
            .title("Run Command or Script")
            .content_width(820)
            .content_height(620)
            .build();

        let browse_button = gtk::Button::with_label("Browse…");
        browse_button.add_css_class("based-browse-button");
        let install_bundled_button = gtk::MenuButton::builder()
            .label("Install")
            .visible(false)
            .build();
        let install_bundled_popover = gtk::Popover::new();
        install_bundled_popover.add_css_class("based-trim-popover");
        install_bundled_button.set_popover(Some(&install_bundled_popover));
        let guide_button = gtk::Button::from_icon_name("text-x-generic-symbolic");
        guide_button.add_css_class("flat");
        guide_button.add_css_class("circular");
        guide_button.set_valign(gtk::Align::Center);
        guide_button.set_tooltip_text(Some("Open the script authoring guide"));
        guide_button.update_property(&[gtk::accessible::Property::Label(
            "Open the script authoring guide",
        )]);

        let run_button = gtk::Button::with_label("Run");
        run_button.add_css_class("suggested-action");
        run_button.set_sensitive(false);

        let page_stack = gtk::Stack::new();
        let switcher = gtk::StackSwitcher::new();
        switcher.set_stack(Some(&page_stack));

        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&switcher));
        header.pack_start(&browse_button);
        header.pack_start(&install_bundled_button);
        header.pack_end(&guide_button);

        // Left sidebar: discovered scripts list above conditional orphaned-presets status bar.
        let sidebar_list = gtk::ListBox::new();
        sidebar_list.set_selection_mode(gtk::SelectionMode::Single);
        sidebar_list.add_css_class("navigation-sidebar");
        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .width_request(230)
            .child(&sidebar_list)
            .build();

        let orphan_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let face = gtk::Image::from_icon_name("face-sad-symbolic");
        face.set_pixel_size(14);
        face.add_css_class("orphan-preset-icon");
        orphan_box.append(&face);
        let orphan_label = gtk::Label::new(Some("× 0"));
        orphan_label.set_xalign(0.0);
        orphan_label.add_css_class("caption");
        orphan_box.append(&orphan_label);
        let orphan_button = gtk::Button::new();
        orphan_button.set_child(Some(&orphan_box));
        orphan_button.add_css_class("flat");
        orphan_button.add_css_class("status-bar-button");
        orphan_button.add_css_class("orphan-presets-button");
        orphan_button.set_focus_on_click(false);
        orphan_button.set_valign(gtk::Align::Center);
        orphan_button.set_cursor_from_name(Some("pointer"));
        orphan_button.set_tooltip_text(Some("Orphaned presets"));
        let orphan_popover = gtk::Popover::new();
        orphan_popover.add_css_class("based-trim-popover");
        orphan_popover.set_parent(&orphan_button);
        crate::ui::suppress_tooltip_while_popover_open(&orphan_button, &orphan_popover);
        {
            let popover = orphan_popover.clone();
            orphan_button.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }
        let orphan_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        orphan_bar.add_css_class("status-bar");
        orphan_bar.set_visible(false);
        orphan_bar.append(&orphan_button);

        let left_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        left_pane.set_width_request(230);
        left_pane.set_hexpand(false);
        left_pane.set_vexpand(true);
        left_pane.append(&sidebar_scroll);
        left_pane.append(&orphan_bar);

        // Right pane: sticky header (title + Presets) above scrollable form.
        let form_header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        form_header.add_css_class("script-header");
        form_header.set_visible(false);

        let form_box = gtk::Box::new(gtk::Orientation::Vertical, 14);
        form_box.set_margin_top(16);
        form_box.set_margin_bottom(16);
        form_box.set_margin_start(18);
        form_box.set_margin_end(18);
        form_box.set_hexpand(true);
        let form_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .child(&form_box)
            .build();

        let right_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        right_pane.set_hexpand(true);
        right_pane.set_vexpand(true);
        right_pane.append(&form_header);
        right_pane.append(&form_scroll);

        let split = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        split.set_vexpand(true);
        split.append(&left_pane);
        split.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        split.append(&right_pane);

        // Footer bar: running indicator on left; safety controls + Run right-aligned.
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        footer.add_css_class("script-footer");

        let spinner = gtk::Spinner::new();
        let running_label = gtk::Label::new(Some("Running…"));
        running_label.add_css_class("dim-label");
        let running_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        running_box.append(&spinner);
        running_box.append(&running_label);
        running_box.set_visible(false);
        footer.append(&running_box);

        if !bwrap_ok {
            let hint = gtk::Label::new(Some("Bubblewrap sandboxing is unavailable"));
            hint.add_css_class("caption");
            hint.add_css_class("dim-label");
            footer.append(&hint);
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

        let home = glib::home_dir();
        let (writable_label, writable_tooltip) = match initial_writable.as_deref() {
            Some(dir) => (display_path(dir, &home), dir.display().to_string()),
            None => (
                "Choose folder…".to_string(),
                "Choose a folder scripts are allowed to write to".to_string(),
            ),
        };
        let writable_dir_button = gtk::Button::with_label(&writable_label);
        writable_dir_button.set_tooltip_text(Some(&writable_tooltip));
        writable_dir_button.set_visible(false);
        let writable_dir_popover = gtk::Popover::new();
        writable_dir_popover.add_css_class("based-trim-popover");
        writable_dir_popover.set_parent(&writable_dir_button);
        crate::ui::suppress_tooltip_while_popover_open(&writable_dir_button, &writable_dir_popover);
        {
            let popover = writable_dir_popover.clone();
            writable_dir_button.connect_destroy(move |_| {
                if popover.parent().is_some() {
                    popover.unparent();
                }
            });
        }

        footer.append(&sandbox_dropdown);
        footer.append(&writable_dir_button);
        footer.append(&run_button);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&split);
        body.append(&footer);

        let toasts = adw::ToastOverlay::new();
        let commands_page = commands_init.map(|(callbacks, initial_command)| {
            let page = Rc::new(commands_page::CommandsPage::new(
                &dialog,
                &toasts,
                current_dir.clone(),
                sidebar_root.clone(),
                initial_command,
                callbacks,
            ));
            header.pack_start(&page.new_button);
            page_stack.add_titled(&page.root, Some("commands"), "Commands");
            page
        });
        page_stack.add_titled(&body, Some("scripts"), "Scripts");
        page_stack.set_visible_child_name("scripts");

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&page_stack));

        toasts.set_child(Some(&toolbar));
        dialog.set_child(Some(&toasts));

        Self {
            dialog,
            toolbar,
            toasts,
            page_stack,
            commands_page,
            has_missing_bundled: Cell::new(false),
            browse_button,
            install_bundled_button,
            guide_button,
            run_button,
            sidebar_scroll,
            sidebar_list,
            orphan_bar,
            orphan_button,
            orphan_label,
            orphan_popover,
            showing_orphan_preset: RefCell::new(None),
            dependency_markers: RefCell::new(Vec::new()),
            form_header,
            form_scroll,
            form_box,
            footer,
            sandbox_dropdown,
            writable_dir_button,
            writable_dir_popover,
            running_box,
            spinner,
            current_file,
            current_dir,
            sidebar_root,
            writable_dir_override: RefCell::new(initial_writable),
            bwrap_ok,
            scripts: RefCell::new(Vec::new()),
            selected_index: Cell::new(None),
            controls: RefCell::new(Vec::new()),
            sections: RefCell::new(Vec::new()),
            diagnostics: RefCell::new(HashMap::new()),
            presets_button: RefCell::new(None),
            state_store,
            saved_state: RefCell::new(saved_state),
            duplicate_flash_gens: RefCell::new(HashMap::new()),
            rebuilding_sidebar: Cell::new(false),
            running_cancel: RefCell::new(None),
            on_open_docs,
            on_open_script,
            on_output,
            on_stream,
            on_pins_changed,
        }
    }

    fn load_initial_scripts(self: &Rc<Self>) {
        self.load_scripts_from(&scripts::scripts_directory());
    }

    fn load_scripts_from(self: &Rc<Self>, dir: &Path) {
        let (mut found, _diags) = scripts::discover(dir);
        let saved_selected = self.saved_state.borrow().selected_script.clone();
        let initial_idx = if let Some(ref target) = saved_selected {
            if let Some(pos) = found
                .iter()
                .position(|s| script_state::canonical_script_key(&s.path) == *target)
            {
                Some(pos)
            } else if target.is_file() {
                found.push(scripts::inspect_script(target));
                Some(found.len() - 1)
            } else {
                (!found.is_empty()).then_some(0)
            }
        } else {
            (!found.is_empty()).then_some(0)
        };
        *self.scripts.borrow_mut() = found;
        self.rebuild_sidebar(initial_idx);
        self.refresh_orphan_bar();
    }

    fn sync_header_for_page(&self) {
        let on_scripts = self.page_stack.visible_child_name().as_deref() == Some("scripts");
        self.browse_button.set_visible(on_scripts);
        self.guide_button.set_visible(on_scripts);
        self.install_bundled_button
            .set_visible(on_scripts && self.has_missing_bundled.get());
        if let Some(page) = &self.commands_page {
            page.new_button.set_visible(!on_scripts);
        }
    }

    fn wire_signals(self: &Rc<Self>) {
        self.install_keyboard_navigation();

        {
            let weak = Rc::downgrade(self);
            self.page_stack
                .connect_visible_child_name_notify(move |stack| {
                    let Some(this) = weak.upgrade() else {
                        return;
                    };
                    this.sync_header_for_page();
                    if this.commands_page.is_some() {
                        let next_page = match stack.visible_child_name().as_deref() {
                            Some("commands") => RunDialogPage::Commands,
                            _ => RunDialogPage::Scripts,
                        };
                        let store = CommandStateStore::default();
                        let mut state = store.load();
                        if state.last_page != next_page {
                            state.last_page = next_page;
                            let _ = store.save(&state);
                        }
                        if next_page == RunDialogPage::Commands
                            && let Some(page) = &this.commands_page
                        {
                            page.focus_initial();
                        }
                    }
                });
        }

        // Sidebar selection.
        {
            let weak = Rc::downgrade(self);
            self.sidebar_list.connect_row_selected(move |_, row| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                let index = row.map(|r| r.index() as usize);
                this.select_script(index);
            });
        }

        // Orphaned presets status bar button.
        {
            let weak = Rc::downgrade(self);
            self.orphan_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_orphan_popover();
                }
            });
        }

        // Header Install menu: populate missing bundled scripts before popup.
        if let Some(popover) = self.install_bundled_button.popover() {
            let weak = Rc::downgrade(self);
            let pop_weak = popover.downgrade();
            self.install_bundled_button.set_create_popup_func(move |_| {
                if let (Some(this), Some(pop)) = (weak.upgrade(), pop_weak.upgrade()) {
                    this.populate_install_bundled_popover(&pop);
                }
            });
            crate::ui::install_menu_button_popover_navigation(
                &self.install_bundled_button,
                Some("based-install-bundled-menu-keys"),
            );
        }

        // The guide button opens docs/scripts.md.
        {
            let weak = Rc::downgrade(self);
            self.guide_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    (this.on_open_docs)();
                }
            });
        }

        // Browse button.
        {
            let weak = Rc::downgrade(self);
            self.browse_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.browse_for_script();
                }
            });
        }

        // Sandbox dropdown.
        {
            let weak = Rc::downgrade(self);
            self.sandbox_dropdown
                .connect_selected_notify(move |dropdown| {
                    if let Some(this) = weak.upgrade() {
                        this.writable_dir_button
                            .set_visible(this.bwrap_ok && dropdown.selected() == SANDBOX_WRITABLE);
                        this.refresh_presets_button_label();
                        this.refresh_sandbox_needs_write();
                    }
                });
        }

        // Writable folder picker popover.
        {
            let weak = Rc::downgrade(self);
            self.writable_dir_popover.connect_visible_notify(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.refresh_writable_dir_tooltip();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.writable_dir_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open_writable_dir_popover();
                }
            });
        }

        // Run / Cancel button.
        {
            let weak = Rc::downgrade(self);
            self.run_button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    if let Some(cancel) = this.running_cancel.borrow().as_ref() {
                        cancel.cancel();
                    } else {
                        this.request_run();
                    }
                }
            });
        }

        // Sole strong owner of `DialogState`; released when the dialog closes.
        let keep_alive = Cell::new(Some(self.clone()));
        self.dialog.connect_closed(move |_| {
            let Some(keep_alive) = keep_alive.take() else {
                return;
            };
            keep_alive.capture_current_script_state();
            keep_alive.flush_state();
            if let Some(cancel) = keep_alive.running_cancel.borrow().as_ref() {
                cancel.cancel();
            };
        });
    }

    fn rebuild_sidebar(self: &Rc<Self>, select_idx: Option<usize>) {
        self.rebuilding_sidebar.set(true);
        self.dependency_markers.borrow_mut().clear();
        self.selected_index.set(None);
        while let Some(child) = self.sidebar_list.first_child() {
            self.sidebar_list.remove(&child);
        }

        let mut scripts = self.scripts.borrow_mut();
        if scripts.is_empty() {
            drop(scripts);
            self.rebuilding_sidebar.set(false);
            self.select_script(None);
            return;
        }

        let directory = scripts::scripts_directory();
        for script in scripts.iter_mut() {
            script.refresh_dependencies();
            let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
            row.set_margin_top(6);
            row.set_margin_bottom(6);
            row.set_margin_start(6);
            row.set_margin_end(6);

            let title = gtk::Label::new(Some(&script.display_name()));
            title.set_xalign(0.0);
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            title.add_css_class("heading");

            let subtitle_text = if script.metadata.is_err() {
                format!("{} (header error)", script.file_name())
            } else {
                script.file_name()
            };
            let subtitle = gtk::Label::new(Some(&subtitle_text));
            subtitle.set_xalign(0.0);
            subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
            subtitle.add_css_class("caption");
            subtitle.add_css_class("dim-label");

            let file_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            file_row.append(&subtitle);
            let status = match (
                scripts::is_installed(&script.path, &directory),
                script.executable,
            ) {
                (false, false) => Some("Not installed and not executable"),
                (false, true) => Some("Not installed"),
                (true, false) => Some("Not executable"),
                (true, true) => None,
            };
            if let Some(status) = status {
                let (symbol, style) = if script.executable {
                    (" ●", "script-uninstalled")
                } else {
                    (" ■", "script-not-executable")
                };
                let marker = gtk::Label::new(Some(symbol));
                marker.add_css_class("caption");
                marker.add_css_class(style);
                marker.set_tooltip_text(Some(status));
                marker.update_property(&[gtk::accessible::Property::Label(status)]);
                file_row.append(&marker);
            }
            let dependency = gtk::Box::builder()
                .accessible_role(gtk::AccessibleRole::Img)
                .margin_start(4)
                .valign(gtk::Align::Center)
                .build();
            dependency.add_css_class("script-missing-dependency");
            dependency.set_tooltip_text(Some("Missing dependency"));
            dependency.update_property(&[gtk::accessible::Property::Label("Missing dependency")]);
            dependency.set_visible(!script.missing_dependencies.is_empty());
            file_row.append(&dependency);
            self.dependency_markers.borrow_mut().push(dependency);
            row.append(&title);
            row.append(&file_row);

            let list_row = gtk::ListBoxRow::new();
            list_row.set_child(Some(&row));
            let right_click = gtk::GestureClick::new();
            right_click.set_button(gtk::gdk::BUTTON_SECONDARY);
            let weak = Rc::downgrade(self);
            let row_ref = list_row.downgrade();
            let path = script.path.clone();
            right_click.connect_pressed(move |gesture, _, x, y| {
                let (Some(this), Some(row)) = (weak.upgrade(), row_ref.upgrade()) else {
                    return;
                };
                gesture.set_state(gtk::EventSequenceState::Claimed);
                this.open_script_context_menu(&row, &path, x, y);
            });
            list_row.add_controller(right_click);
            self.sidebar_list.append(&list_row);
        }
        let count = scripts.len();
        drop(scripts);
        self.rebuilding_sidebar.set(false);

        if let Some(idx) = select_idx.filter(|&i| i < count)
            && let Some(row) = self.sidebar_list.row_at_index(idx as i32)
        {
            self.sidebar_list.select_row(Some(&row));
        }
        self.update_install_bundled_visibility();
    }

    fn orphaned_presets(&self) -> Vec<(PathBuf, String)> {
        let state = self.saved_state.borrow();
        let mut orphans = Vec::new();
        for (script_path, preset_map) in &state.presets {
            if !script_path.is_file() {
                for preset_name in preset_map.keys() {
                    orphans.push((script_path.clone(), preset_name.clone()));
                }
            }
        }
        orphans.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        orphans
    }

    fn refresh_orphan_bar(&self) {
        let count = self.orphaned_presets().len();
        if count == 0 {
            self.orphan_popover.popdown();
            self.orphan_bar.set_visible(false);
        } else {
            self.orphan_label.set_text(&format!("× {count}"));
            self.orphan_bar.set_visible(true);
        }
    }

    fn open_orphan_popover(self: &Rc<Self>) {
        if self.orphan_popover.is_visible() {
            self.orphan_popover.popdown();
            return;
        }
        if !self.populate_orphan_popover() {
            return;
        }
        crate::ui::install_popover_menu_navigation(
            &self.orphan_popover,
            Some("based-orphan-presets-keys"),
        );
        crate::ui::popup_menu_popover(&self.orphan_popover, None);
    }

    fn populate_orphan_popover(self: &Rc<Self>) -> bool {
        let orphans = self.orphaned_presets();
        if orphans.is_empty() {
            self.orphan_popover.popdown();
            self.orphan_bar.set_visible(false);
            return false;
        }

        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        let mut name_counts: HashMap<&str, usize> = HashMap::new();
        for (_, preset_name) in &orphans {
            *name_counts.entry(preset_name.as_str()).or_insert(0) += 1;
        }

        let list_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        for (script_path, preset_name) in &orphans {
            let btn = gtk::Button::new();
            btn.add_css_class("flat");
            btn.add_css_class("orphan-preset-row");
            if name_counts
                .get(preset_name.as_str())
                .is_some_and(|&count| count > 1)
                && let Some(file_name) = script_path.file_name()
            {
                btn.set_tooltip_text(Some(&file_name.to_string_lossy()));
            }
            let name_label = gtk::Label::new(Some(preset_name));
            name_label.set_xalign(0.0);
            name_label.set_max_width_chars(36);
            name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            btn.set_child(Some(&name_label));
            let weak = Rc::downgrade(self);
            let path = script_path.clone();
            let name = preset_name.clone();
            btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.orphan_popover.popdown();
                    this.inspect_orphaned_preset(&path, &name);
                }
            });
            list_box.append(&btn);
        }

        content.append(&crate::ui::popover_header_label("Orphaned presets"));
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        if orphans.len() > 6 {
            let scroller = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_width(true)
                .propagate_natural_height(true)
                .max_content_height(240)
                .child(&list_box)
                .build();
            content.append(&scroller);
        } else {
            content.append(&list_box);
        }
        crate::ui::clear_initial_popover_prelight(&content);
        self.orphan_popover.set_child(Some(&content));
        true
    }

    fn inspect_orphaned_preset(self: &Rc<Self>, script_path: &Path, preset_name: &str) {
        self.capture_current_script_state();
        *self.showing_orphan_preset.borrow_mut() =
            Some((script_path.to_path_buf(), preset_name.to_string()));
        self.rebuilding_sidebar.set(true);
        self.sidebar_list.unselect_all();
        self.rebuilding_sidebar.set(false);
        self.show_orphaned_preset_pane(script_path, preset_name);
    }

    fn ensure_script_in_sidebar(self: &Rc<Self>, path: &Path) -> usize {
        let key = script_state::canonical_script_key(path);
        if let Some(pos) = self
            .scripts
            .borrow()
            .iter()
            .position(|s| script_state::canonical_script_key(&s.path) == key)
        {
            return pos;
        }
        let inspected = scripts::inspect_script(path);
        let idx = {
            let mut scripts = self.scripts.borrow_mut();
            scripts.push(inspected);
            scripts.len() - 1
        };
        let keep_selected = self.selected_index.get();
        self.rebuild_sidebar(keep_selected);
        idx
    }

    fn show_orphaned_preset_pane(self: &Rc<Self>, script_path: &Path, preset_name: &str) {
        self.clear_form();
        self.run_button.set_sensitive(false);
        self.writable_dir_button.set_visible(false);
        self.sandbox_dropdown.set_sensitive(false);

        let title_col = gtk::Box::new(gtk::Orientation::Vertical, 2);
        title_col.set_hexpand(true);
        let heading = gtk::Label::new(Some(preset_name));
        heading.set_xalign(0.0);
        heading.set_wrap(true);
        heading.add_css_class("title-3");
        title_col.append(&heading);

        let home = glib::home_dir();
        let path_button = gtk::Button::new();
        path_button.add_css_class("flat");
        path_button.add_css_class("based-copy-path-button");
        path_button.set_halign(gtk::Align::Start);
        path_button.update_property(&[gtk::accessible::Property::Label("Copy script path")]);
        let path_label = gtk::Label::new(Some(&display_path(script_path, &home)));
        path_label.set_xalign(0.0);
        path_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        path_label.add_css_class("caption");
        path_label.add_css_class("dim-label");
        path_button.set_child(Some(&path_label));
        {
            let full_path = script_path.display().to_string();
            let weak = Rc::downgrade(self);
            path_button.connect_clicked(move |btn| {
                btn.clipboard().set_text(&full_path);
                if let Some(this) = weak.upgrade() {
                    this.toasts
                        .add_toast(toast::new(ToastKind::Info, "Copied full path"));
                }
            });
        }
        title_col.append(&path_button);

        let actions_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions_box.set_valign(gtk::Align::Center);

        let rename_btn = gtk::Button::from_icon_name("document-edit-symbolic");
        rename_btn.set_valign(gtk::Align::Center);
        {
            let weak = Rc::downgrade(self);
            let path = script_path.to_path_buf();
            let name = preset_name.to_string();
            rename_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.prompt_rename_preset(path.clone(), name.clone());
                }
            });
        }
        actions_box.append(&rename_btn);

        ensure_chain_link_icon();
        let link_btn = gtk::Button::from_icon_name(CHAIN_LINK_ICON_NAME);
        link_btn.set_valign(gtk::Align::Center);
        {
            let weak = Rc::downgrade(self);
            let path = script_path.to_path_buf();
            let name = preset_name.to_string();
            link_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.relink_preset_with_chooser(path.clone(), name.clone());
                }
            });
        }
        actions_box.append(&link_btn);

        let delete_btn = gtk::Button::from_icon_name("user-trash-symbolic");
        delete_btn.set_valign(gtk::Align::Center);
        let delete_armed = Rc::new(Cell::new(false));
        {
            let weak = Rc::downgrade(self);
            let path = script_path.to_path_buf();
            let name = preset_name.to_string();
            delete_btn.connect_clicked(move |btn| {
                if delete_armed.get() {
                    delete_armed.set(false);
                    btn.remove_css_class("destructive-action");
                    if let Some(this) = weak.upgrade() {
                        this.delete_preset_for_path(&path, &name);
                    }
                } else {
                    delete_armed.set(true);
                    btn.add_css_class("destructive-action");
                }
            });
        }
        actions_box.append(&delete_btn);

        self.form_header.append(&title_col);
        self.form_header.append(&actions_box);
        self.form_header.set_visible(true);

        let notice = gtk::Label::new(Some(
            "Associated script file not found. Link this preset to an existing script or delete it.",
        ));
        notice.set_xalign(0.0);
        notice.set_wrap(true);
        notice.add_css_class("error");
        self.form_box.append(&notice);
        self.form_box
            .append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let params = self
            .saved_state
            .borrow()
            .presets_for(script_path)
            .and_then(|map| map.get(preset_name))
            .cloned()
            .unwrap_or_default();

        if params.is_empty() {
            let empty = gtk::Label::new(Some("All fields use script defaults."));
            empty.set_xalign(0.0);
            empty.set_wrap(true);
            empty.add_css_class("dim-label");
            self.form_box.append(&empty);
            return;
        }

        let add_row = |key: &str, value: &str| {
            let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let key_label = gtk::Label::new(Some(key));
            key_label.set_xalign(0.0);
            key_label.add_css_class("caption-heading");
            let val_label = gtk::Label::new(Some(value));
            val_label.set_xalign(0.0);
            val_label.set_wrap(true);
            val_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            val_label.set_selectable(true);
            val_label.add_css_class("dim-label");
            row.append(&key_label);
            row.append(&val_label);
            self.form_box.append(&row);
        };

        if let Some(sandbox) = params.sandbox {
            let label = match sandbox {
                SandboxDefault::ReadOnly => "Read-Only Sandbox",
                SandboxDefault::WritableDir => "Allow Writing to Folder…",
                SandboxDefault::None => "No Sandbox",
            };
            add_row("Sandbox", label);
        }
        if let Some(ref dir) = params.writable_dir {
            add_row("Writable folder", &display_path(dir, &home));
        }
        for (field_id, value) in &params.fields {
            match value {
                SavedFieldValue::Text(text) => {
                    let shown = if text.is_empty() { "(empty)" } else { text };
                    add_row(field_id, shown);
                }
                SavedFieldValue::Paths { include, exclude } => {
                    let mut lines = Vec::new();
                    for item in include {
                        lines.push(item.clone());
                    }
                    for item in exclude {
                        lines.push(format!("Exclude: {item}"));
                    }
                    let shown = if lines.is_empty() {
                        "(empty)".to_string()
                    } else {
                        lines.join("\n")
                    };
                    add_row(field_id, &shown);
                }
            }
        }
    }

    fn prompt_rename_preset(self: &Rc<Self>, script_path: PathBuf, old_name: String) {
        let dialog = dialogs::build(
            "Rename Preset",
            "Enter a new name for this preset.",
            &[
                Response::new("cancel", "Cancel"),
                Response::suggested("rename", "Rename"),
            ],
            "rename",
            "cancel",
        );
        let entry = gtk::Entry::new();
        entry.set_text(&old_name);
        entry.select_region(0, -1);
        entry.set_activates_default(true);
        dialog.set_extra_child(Some(&entry));
        dialog.set_focus(Some(&entry));
        let weak = Rc::downgrade(self);
        dialogs::choose(&dialog, &self.dialog, move |response| {
            if response == "rename"
                && let Some(this) = weak.upgrade()
            {
                let _ = this.rename_preset_for_path(&script_path, &old_name, entry.text().trim());
            }
        });
    }

    fn rename_preset_for_path(
        self: &Rc<Self>,
        script_path: &Path,
        old_name: &str,
        raw_new_name: &str,
    ) -> bool {
        let mut state = self.saved_state.borrow().clone();
        let new_name = match state.rename_preset(script_path, old_name, raw_new_name) {
            Ok(name) => name,
            Err(msg) => {
                self.toasts.add_toast(toast::new(ToastKind::Warning, msg));
                return false;
            }
        };
        if new_name == old_name {
            return true;
        }
        if !self.commit_preset_state(state) {
            return false;
        }
        (self.on_pins_changed)();
        let is_orphan_shown = self
            .showing_orphan_preset
            .borrow()
            .as_ref()
            .is_some_and(|(p, n)| p == script_path && n == old_name);
        if is_orphan_shown {
            *self.showing_orphan_preset.borrow_mut() =
                Some((script_path.to_path_buf(), new_name.clone()));
            self.show_orphaned_preset_pane(script_path, &new_name);
        } else {
            self.refresh_presets_button_label();
        }
        if self.orphan_popover.is_visible() {
            self.populate_orphan_popover();
        }
        self.toasts
            .add_toast(toast::new(ToastKind::Success, "Preset renamed"));
        true
    }

    fn relink_preset_with_chooser(self: &Rc<Self>, from_path: PathBuf, preset_name: String) {
        let start = if scripts::scripts_directory().is_dir() {
            scripts::scripts_directory()
        } else {
            self.initial_folder()
        };
        let request = crate::ui::file_chooser_dialog::ChooserRequest::open_file("Choose Script")
            .initial_folder(Some(start))
            .context_folders(self.chooser_context_folders());
        let weak = Rc::downgrade(self);
        crate::ui::file_chooser_dialog::choose_file(&self.dialog, request, move |result| {
            let (Some(this), Some(dest_path)) = (weak.upgrade(), result) else {
                return;
            };
            let _ = this.relink_preset_to(&from_path, &preset_name, &dest_path);
        });
    }

    fn relink_preset_to(
        self: &Rc<Self>,
        from_path: &Path,
        preset_name: &str,
        dest_path: &Path,
    ) -> bool {
        let to_key = script_state::canonical_script_key(dest_path);
        let mut state = self.saved_state.borrow().clone();
        if let Err(msg) = state.relink_preset(from_path, preset_name, to_key.clone()) {
            self.toasts.add_toast(toast::new(ToastKind::Warning, msg));
            return false;
        }
        if !from_path.is_file() && state.presets_for(from_path).is_none() {
            state.scripts.remove(from_path);
        }
        if !self.commit_preset_state(state) {
            return false;
        }
        (self.on_pins_changed)();
        let script_idx = self.ensure_script_in_sidebar(dest_path);
        if self.selected_index.get() != Some(script_idx) {
            if let Some(row) = self.sidebar_list.row_at_index(script_idx as i32) {
                self.sidebar_list.select_row(Some(&row));
            }
        } else {
            self.select_script(Some(script_idx));
        }
        self.apply_preset(preset_name);
        self.refresh_orphan_bar();
        if self.orphan_popover.is_visible() {
            self.populate_orphan_popover();
        }
        self.toasts
            .add_toast(toast::new(ToastKind::Success, "Preset linked to script"));
        true
    }

    fn delete_preset_for_path(self: &Rc<Self>, script_path: &Path, preset_name: &str) {
        let mut state = self.saved_state.borrow().clone();
        if !state.delete_preset(script_path, preset_name) {
            return;
        }
        if !script_path.is_file() && state.presets_for(script_path).is_none() {
            state.scripts.remove(script_path);
        }
        if !self.commit_preset_state(state) {
            return;
        }
        (self.on_pins_changed)();
        self.refresh_orphan_bar();
        if self.orphan_popover.is_visible() {
            self.populate_orphan_popover();
        }
        let was_showing_orphan = self
            .showing_orphan_preset
            .borrow()
            .as_ref()
            .is_some_and(|(p, n)| p == script_path && n == preset_name);
        if was_showing_orphan {
            let target = self
                .selected_index
                .get()
                .or_else(|| (!self.scripts.borrow().is_empty()).then_some(0));
            if let Some(idx) = target
                && let Some(row) = self.sidebar_list.row_at_index(idx as i32)
            {
                self.sidebar_list.select_row(Some(&row));
            } else {
                self.select_script(target);
            }
        } else if self.showing_orphan_preset.borrow().is_none() {
            self.refresh_presets_button_label();
        }
        self.toasts
            .add_toast(toast::new(ToastKind::Info, "Preset deleted"));
    }

    fn clear_form(&self) {
        self.sandbox_dropdown
            .remove_css_class(SANDBOX_NEEDS_WRITE_CLASS);
        self.writable_dir_button
            .remove_css_class(SANDBOX_NEEDS_WRITE_CLASS);
        self.controls.borrow_mut().clear();
        self.sections.borrow_mut().clear();
        self.diagnostics.borrow_mut().clear();
        *self.presets_button.borrow_mut() = None;
        while let Some(child) = self.form_header.first_child() {
            self.form_header.remove(&child);
        }
        self.form_header.set_visible(false);
        while let Some(child) = self.form_box.first_child() {
            self.form_box.remove(&child);
        }
    }

    fn select_script(self: &Rc<Self>, index: Option<usize>) {
        if self.rebuilding_sidebar.get() {
            return;
        }
        self.capture_current_script_state();
        *self.showing_orphan_preset.borrow_mut() = None;
        self.sandbox_dropdown.set_sensitive(self.bwrap_ok);
        self.selected_index.set(index);
        self.clear_form();

        let Some(idx) = index else {
            if self.scripts.borrow().is_empty() {
                self.saved_state.borrow_mut().selected_script = None;
                self.flush_state();
            }
            self.show_empty_state();
            self.update_run_sensitivity();
            return;
        };

        let script = {
            let mut scripts = self.scripts.borrow_mut();
            scripts.get_mut(idx).map(|script| {
                script.refresh_dependencies();
                script.clone()
            })
        };
        let Some(script) = script else {
            self.show_empty_state();
            self.update_run_sensitivity();
            return;
        };
        if let Some(marker) = self.dependency_markers.borrow().get(idx) {
            marker.set_visible(!script.missing_dependencies.is_empty());
        }

        let key = script_state::canonical_script_key(&script.path);
        self.saved_state.borrow_mut().selected_script = Some(key.clone());
        self.flush_state();
        let saved_params = self.saved_state.borrow().scripts.get(&key).cloned();

        let home = glib::home_dir();
        let heading = gtk::Label::new(Some(&script.display_name()));
        heading.set_xalign(0.0);
        heading.set_hexpand(true);
        heading.set_wrap(true);
        heading.add_css_class("title-2");

        let path_label = gtk::Label::new(Some(&display_path(&script.path, &home)));
        path_label.set_xalign(0.0);
        path_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        path_label.add_css_class("caption");
        path_label.add_css_class("dim-label");
        let path_button = gtk::Button::new();
        path_button.set_child(Some(&path_label));
        path_button.set_halign(gtk::Align::Start);
        path_button.add_css_class("flat");
        path_button.add_css_class("based-copy-path-button");
        path_button.update_property(&[gtk::accessible::Property::Label("Copy script path")]);
        {
            let full_path = script.path.display().to_string();
            let toasts = self.toasts.downgrade();
            path_button.connect_clicked(move |button| {
                button.clipboard().set_text(&full_path);
                if let Some(toasts) = toasts.upgrade() {
                    let toast = toast::new(ToastKind::Success, "Copied full path");
                    toast.set_timeout(2);
                    toasts.add_toast(toast);
                }
            });
        }

        let title_col = gtk::Box::new(gtk::Orientation::Vertical, 2);
        title_col.set_hexpand(true);
        title_col.set_valign(gtk::Align::Center);
        title_col.append(&heading);
        title_col.append(&path_button);
        self.form_header.append(&title_col);

        if script.metadata.is_ok() {
            let presets_btn = gtk::MenuButton::builder().label("Presets").build();
            presets_btn.set_valign(gtk::Align::Center);
            let popover = gtk::Popover::new();
            popover.add_css_class("based-trim-popover");
            presets_btn.set_popover(Some(&popover));
            let weak = Rc::downgrade(self);
            let pop_weak = popover.downgrade();
            presets_btn.set_create_popup_func(move |_| {
                if let (Some(this), Some(pop)) = (weak.upgrade(), pop_weak.upgrade()) {
                    this.populate_presets_popover(&pop);
                }
            });
            self.form_header.append(&presets_btn);
            *self.presets_button.borrow_mut() = Some(presets_btn);
        }
        self.form_header.set_visible(true);

        if !script.executable {
            let pill = Self::script_pill("chmod +x", "Make executable (chmod +x)");
            pill.set_cursor_from_name(Some("pointer"));
            let weak = Rc::downgrade(self);
            let path = script.path.clone();
            pill.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.make_script_executable(&path);
                }
            });
            self.append_script_error("The script is not executable. Use this command:", &[pill]);
        }
        if !script.missing_dependencies.is_empty() {
            let toasts = self.toasts.downgrade();
            let pills: Vec<_> = script
                .missing_dependencies
                .iter()
                .map(|file| {
                    let pill = Self::script_pill(file, &format!("Copy {file}"));
                    pill.set_tooltip_text(Some("Place this file in the same folder as the script"));
                    let toasts = toasts.clone();
                    let file = file.clone();
                    pill.connect_clicked(move |button| {
                        button.clipboard().set_text(&file);
                        if let Some(toasts) = toasts.upgrade() {
                            let toast = toast::new(ToastKind::Success, "Copied to clipboard");
                            toast.set_timeout(2);
                            toasts.add_toast(toast);
                        }
                    });
                    pill
                })
                .collect();
            self.append_script_error("Missing dependencies:", &pills);
        }

        match &script.metadata {
            Err(err) => {
                self.append_script_error(&format!("Metadata header error:\n{err}"), &[]);
            }
            Ok(meta) => {
                if !meta.description.is_empty() {
                    let desc = gtk::Label::new(Some(&meta.description));
                    desc.set_xalign(0.0);
                    desc.set_wrap(true);
                    self.form_box.append(&desc);
                }

                *self.writable_dir_override.borrow_mut() = saved_params
                    .as_ref()
                    .and_then(|p| p.writable_dir.clone())
                    .or_else(|| {
                        let state = self.saved_state.borrow();
                        state
                            .active_preset(&key)
                            .and_then(|name| state.presets_for(&key)?.get(name))
                            .and_then(|p| p.writable_dir.clone())
                    })
                    .or_else(|| self.saved_state.borrow().writable_dir.clone());
                self.refresh_writable_dir_button();

                if self.bwrap_ok {
                    let effective_sandbox = saved_params
                        .as_ref()
                        .and_then(|p| p.sandbox)
                        .unwrap_or(meta.sandbox);
                    let sandbox_idx = match effective_sandbox {
                        SandboxDefault::ReadOnly => SANDBOX_RO,
                        SandboxDefault::WritableDir => SANDBOX_WRITABLE,
                        SandboxDefault::None => SANDBOX_NONE,
                    };
                    self.sandbox_dropdown.set_selected(sandbox_idx);
                    self.writable_dir_button
                        .set_visible(sandbox_idx == SANDBOX_WRITABLE);
                }

                self.add_diagnostic_label(FormTarget::Form, &self.form_box);
                if meta.fields.is_empty() && meta.sections.is_empty() {
                    let none_label = gtk::Label::new(Some("This script defines no input fields."));
                    none_label.set_xalign(0.0);
                    none_label.set_wrap(true);
                    none_label.add_css_class("dim-label");
                    self.form_box.append(&none_label);
                } else {
                    self.form_box
                        .append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                    let mut controls = Vec::with_capacity(meta.fields.len());
                    let mut sections = Vec::with_capacity(meta.sections.len());
                    for section in std::iter::once(None).chain(meta.sections.iter().map(Some)) {
                        let group = if let Some(section) = section {
                            let group = gtk::Box::new(gtk::Orientation::Vertical, 8);
                            group.set_margin_top(8);
                            let heading = gtk::Label::new(Some(&section.label));
                            heading.set_xalign(0.0);
                            heading.set_wrap(true);
                            heading.add_css_class("title-4");
                            group.append(&heading);
                            if let Some(help) = &section.help {
                                let caption = gtk::Label::new(Some(help));
                                caption.set_xalign(0.0);
                                caption.set_wrap(true);
                                caption.add_css_class("dim-label");
                                group.append(&caption);
                            }
                            self.form_box.append(&group);
                            sections.push((section.id.clone(), group.clone()));
                            group
                        } else {
                            self.form_box.clone()
                        };
                        let section_id = section.map(|section| section.id.as_str());
                        for spec in meta
                            .fields
                            .iter()
                            .filter(|field| field.section.as_deref() == section_id)
                        {
                            let saved = saved_params.as_ref().and_then(|p| p.fields.get(&spec.id));
                            let control = self.build_field_row(spec, saved);
                            self.add_diagnostic_label(
                                FormTarget::Field(spec.id.clone()),
                                &control.container,
                            );
                            group.append(&control.container);
                            controls.push(control);
                        }
                        if let Some(section) = section {
                            self.add_diagnostic_label(
                                FormTarget::Section(section.id.clone()),
                                &group,
                            );
                        }
                    }
                    *self.controls.borrow_mut() = controls;
                    *self.sections.borrow_mut() = sections;
                }
            }
        }

        self.update_run_sensitivity();
    }

    fn script_pill(value: &str, action: &str) -> gtk::Button {
        let text = gtk::Label::new(Some(value));
        text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        text.set_max_width_chars(48);
        let button = gtk::Button::builder()
            .child(&text)
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Center)
            .build();
        button.add_css_class("pill");
        button.add_css_class("script-warning-pill");
        button.update_property(&[gtk::accessible::Property::Label(action)]);
        button
    }

    fn append_script_error(&self, message: &str, pills: &[gtk::Button]) {
        let label = gtk::Label::new(Some(message));
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.add_css_class("error");
        if pills.is_empty() {
            label.set_selectable(true);
            self.form_box.append(&label);
            return;
        }

        let row = gtk::FlowBox::new();
        row.add_css_class("script-warning-row");
        row.set_halign(gtk::Align::Start);
        row.set_selection_mode(gtk::SelectionMode::None);
        row.set_activate_on_single_click(false);
        row.set_row_spacing(4);
        let (space_width, _) = label.create_pango_layout(Some(" ")).pixel_size();
        row.set_column_spacing(space_width as u32);
        let items = std::iter::once(label.upcast_ref())
            .chain(pills.iter().map(|pill| pill.upcast_ref::<gtk::Widget>()));
        for widget in items {
            let item = gtk::FlowBoxChild::new();
            item.set_focusable(false);
            item.set_child(Some(widget));
            row.append(&item);
        }
        self.form_box.append(&row);
    }

    fn make_script_executable(self: &Rc<Self>, path: &Path) {
        if self.script_index(path).is_none() {
            return;
        }
        if let Err(err) = scripts::make_executable(path) {
            self.toasts.add_toast(toast::new(
                ToastKind::Error,
                &format!("Could not make script executable: {err}"),
            ));
            return;
        }
        self.capture_current_script_state();
        let key = script_state::canonical_script_key(path);
        for script in self.scripts.borrow_mut().iter_mut() {
            if script_state::canonical_script_key(&script.path) == key {
                script.executable = true;
            }
        }
        self.rebuild_sidebar(self.selected_index.get());
    }

    fn script_index(&self, path: &Path) -> Option<usize> {
        if self.running_cancel.borrow().is_some() {
            return None;
        }
        self.scripts
            .borrow()
            .iter()
            .position(|script| script.path == path)
    }

    fn open_script_context_menu(
        self: &Rc<Self>,
        row: &gtk::ListBoxRow,
        path: &Path,
        x: f64,
        y: f64,
    ) {
        self.sidebar_list.select_row(Some(row));
        let popover = self.script_actions_popover(path);
        popover.set_has_arrow(false);
        popover.set_parent(row);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        crate::ui::install_popover_menu_navigation(&popover, Some("based-script-menu-keys"));
        suppress_row_tooltips_while_popover_open(row, &popover);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            let parent = popover.parent();
            glib::idle_add_local_once(move || {
                if parent.is_some() && popover.parent().is_some() {
                    popover.unparent();
                }
            });
        });
        crate::ui::popup_menu_popover(&popover, None);
    }

    fn open_script_context_menu_for_focus(self: &Rc<Self>, focus: &gtk::Widget) -> bool {
        let row = focus
            .ancestor(gtk::ListBoxRow::static_type())
            .and_downcast::<gtk::ListBoxRow>()
            .or_else(|| self.sidebar_list.selected_row());
        let Some(row) = row else {
            return false;
        };
        let Ok(index) = usize::try_from(row.index()) else {
            return false;
        };
        let path = {
            let scripts = self.scripts.borrow();
            scripts.get(index).map(|script| script.path.clone())
        };
        let Some(path) = path else {
            return false;
        };
        self.open_script_context_menu(
            &row,
            &path,
            f64::from(row.width().max(16) / 2),
            f64::from(row.height().max(16) / 2),
        );
        true
    }

    fn update_install_bundled_visibility(&self) {
        let has_missing =
            !scripts::missing_bundled_scripts(&scripts::scripts_directory()).is_empty();
        self.has_missing_bundled.set(has_missing);
        let on_scripts = self.page_stack.visible_child_name().as_deref() == Some("scripts");
        self.install_bundled_button
            .set_visible(has_missing && on_scripts);
    }

    fn populate_install_bundled_popover(self: &Rc<Self>, popover: &gtk::Popover) {
        let missing = scripts::missing_bundled_scripts(&scripts::scripts_directory());
        if missing.is_empty() {
            self.install_bundled_button.set_visible(false);
            popover.set_child(gtk::Widget::NONE);
            popover.popdown();
            return;
        }

        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        for bundled in &missing {
            let button = gtk::Button::new();
            button.add_css_class("flat");
            button.set_tooltip_text(Some(bundled.filename));
            let title = gtk::Label::new(Some(&bundled.display_name()));
            title.set_xalign(0.0);
            button.set_child(Some(&title));

            let weak = Rc::downgrade(self);
            let pop = popover.downgrade();
            let bundled = *bundled;
            button.connect_clicked(move |_| {
                if let Some(pop) = pop.upgrade() {
                    pop.popdown();
                }
                if let Some(this) = weak.upgrade() {
                    this.install_missing_bundled_script(bundled);
                }
            });
            content.append(&button);
        }

        if missing.len() > 1 {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let all_btn = gtk::Button::new();
            let label = gtk::Label::new(Some("Install all missing"));
            label.set_xalign(0.0);
            all_btn.set_child(Some(&label));
            all_btn.add_css_class("flat");
            let weak = Rc::downgrade(self);
            let pop = popover.downgrade();
            all_btn.connect_clicked(move |_| {
                if let Some(pop) = pop.upgrade() {
                    pop.popdown();
                }
                if let Some(this) = weak.upgrade() {
                    this.install_all_missing_bundled_scripts();
                }
            });
            content.append(&all_btn);
        }

        crate::ui::clear_initial_popover_prelight(&content);
        popover.set_child(Some(&content));
    }

    fn install_missing_bundled_script(self: &Rc<Self>, bundled: &'static scripts::BundledScript) {
        let directory = scripts::scripts_directory();
        match scripts::install_bundled_script(bundled, &directory) {
            Ok(destination) => {
                self.capture_current_script_state();
                self.seed_missing_bundled_presets_for_paths(std::slice::from_ref(&destination));
                let select_idx = self.upsert_installed_scripts(&[destination]);
                self.rebuild_sidebar(select_idx);
                self.refresh_orphan_bar();
                (self.on_pins_changed)();
                self.toasts
                    .add_toast(toast::new(ToastKind::Success, "Script installed"));
            }
            Err(err) => {
                self.toasts.add_toast(toast::new(
                    ToastKind::Error,
                    &format!("Could not install script: {err}"),
                ));
            }
        }
    }

    fn install_all_missing_bundled_scripts(self: &Rc<Self>) {
        let directory = scripts::scripts_directory();
        let missing = scripts::missing_bundled_scripts(&directory);
        let mut installed = Vec::new();
        let mut first_error = None;
        for bundled in missing {
            match scripts::install_bundled_script(bundled, &directory) {
                Ok(dest) => installed.push(dest),
                Err(err) if first_error.is_none() => first_error = Some(err),
                Err(_) => {}
            }
        }
        if !installed.is_empty() {
            let count = installed.len();
            self.capture_current_script_state();
            self.seed_missing_bundled_presets_for_paths(&installed);
            let select_idx = self.upsert_installed_scripts(&installed);
            self.rebuild_sidebar(select_idx);
            self.refresh_orphan_bar();
            (self.on_pins_changed)();
            let msg = if count == 1 {
                "Script installed".to_string()
            } else {
                format!("Installed {count} bundled scripts")
            };
            self.toasts.add_toast(toast::new(ToastKind::Success, &msg));
        }
        if let Some(err) = first_error {
            self.toasts.add_toast(toast::new(
                ToastKind::Error,
                &format!("Could not install script: {err}"),
            ));
        }
    }

    fn seed_missing_bundled_presets_for_paths(&self, paths: &[PathBuf]) {
        let scripts_dir = scripts::scripts_directory();
        let docs_dir = scripts::docs_directory();
        let needs_docs = paths.iter().any(|path| {
            script_state::diff_bundled_presets(
                &self.saved_state.borrow(),
                path,
                &scripts_dir,
                &docs_dir,
            )
            .missing
            .iter()
            .any(|preset| preset.uses_docs_dir)
        });
        if needs_docs && let Err(err) = scripts::ensure_bundled_scripts_doc(&docs_dir) {
            self.toasts.add_toast(toast::new(
                ToastKind::Warning,
                &format!("Could not install scripting guide: {err}"),
            ));
        }

        let mut state = self.saved_state.borrow().clone();
        let mut added = 0usize;
        let mut first_err: Option<&'static str> = None;
        for path in paths {
            let diff = script_state::diff_bundled_presets(&state, path, &scripts_dir, &docs_dir);
            if diff.missing.is_empty() {
                continue;
            }
            let key = script_state::canonical_script_key(path);
            for preset in diff.missing {
                match state.save_preset(key.clone(), &preset.name, preset.params) {
                    Ok(_) => added += 1,
                    Err(err) if first_err.is_none() => first_err = Some(err),
                    Err(_) => {}
                }
            }
        }
        if added > 0 {
            self.commit_preset_state(state);
        }
        if let Some(err) = first_err {
            let t = toast::new(ToastKind::Warning, err);
            t.set_timeout(3);
            self.toasts.add_toast(t);
        }
    }

    fn reinstall_presets(self: &Rc<Self>, path: &Path) {
        let scripts_dir = scripts::scripts_directory();
        let docs_dir = scripts::docs_directory();
        let mut diff = script_state::diff_bundled_presets(
            &self.saved_state.borrow(),
            path,
            &scripts_dir,
            &docs_dir,
        );
        if diff.is_empty() {
            return;
        }
        let needs_docs = diff
            .missing
            .iter()
            .chain(diff.modified.iter())
            .any(|preset| preset.uses_docs_dir);
        if needs_docs {
            if let Err(err) = scripts::ensure_bundled_scripts_doc(&docs_dir) {
                self.toasts.add_toast(toast::new(
                    ToastKind::Error,
                    &format!("Could not install scripting guide: {err}"),
                ));
                return;
            }
            diff = script_state::diff_bundled_presets(
                &self.saved_state.borrow(),
                path,
                &scripts_dir,
                &docs_dir,
            );
        }

        let key = script_state::canonical_script_key(path);
        let mut restored_names = Vec::new();
        if !diff.missing.is_empty() {
            let mut state = self.saved_state.borrow().clone();
            let mut first_err: Option<&'static str> = None;
            for preset in diff.missing {
                match state.save_preset(key.clone(), &preset.name, preset.params) {
                    Ok(_) => restored_names.push(preset.name),
                    Err(err) if first_err.is_none() => first_err = Some(err),
                    Err(_) => {}
                }
            }
            if !restored_names.is_empty() {
                if !self.commit_preset_state(state) {
                    return;
                }
                self.refresh_presets_button_label();
                self.refresh_orphan_bar();
                (self.on_pins_changed)();
            }
            if let Some(err) = first_err {
                let t = toast::new(ToastKind::Warning, err);
                t.set_timeout(3);
                self.toasts.add_toast(t);
            }
        }

        self.confirm_reinstall_modified_presets(key, VecDeque::from(diff.modified), restored_names);
    }

    fn confirm_reinstall_modified_presets(
        self: &Rc<Self>,
        key: PathBuf,
        mut remaining: VecDeque<ResolvedBundledPreset>,
        restored_names: Vec<String>,
    ) {
        let Some(preset) = remaining.pop_front() else {
            if !restored_names.is_empty() {
                let msg = if restored_names.len() == 1 {
                    format!("Reinstalled preset \"{}\"", restored_names[0])
                } else {
                    format!("Reinstalled {} presets", restored_names.len())
                };
                self.toasts.add_toast(toast::new(ToastKind::Success, &msg));
            }
            return;
        };

        let body = format!(
            "<b>“{}”</b>\n\nThis preset has been modified. Overwrite it with the bundled copy?",
            glib::markup_escape_text(&preset.name),
        );
        let dialog = dialogs::build(
            "Overwrite Preset?",
            &body,
            &[
                Response::new("skip", "Skip"),
                Response::destructive("overwrite", "Overwrite"),
            ],
            "skip",
            "skip",
        );
        dialog.set_body_use_markup(true);
        let weak = Rc::downgrade(self);
        dialogs::choose(&dialog, &self.dialog, move |response| {
            let Some(this) = weak.upgrade() else {
                return;
            };
            let mut restored_names = restored_names;
            if response == "overwrite" {
                let mut state = this.saved_state.borrow().clone();
                match state.save_preset(key.clone(), &preset.name, preset.params) {
                    Ok(_) => {
                        if this.commit_preset_state(state) {
                            restored_names.push(preset.name);
                            this.refresh_presets_button_label();
                            this.refresh_orphan_bar();
                            (this.on_pins_changed)();
                        }
                    }
                    Err(err) => {
                        let t = toast::new(ToastKind::Warning, err);
                        t.set_timeout(3);
                        this.toasts.add_toast(t);
                    }
                }
            }
            this.confirm_reinstall_modified_presets(key, remaining, restored_names);
        });
    }

    fn upsert_installed_scripts(&self, paths: &[PathBuf]) -> Option<usize> {
        let mut list = self.scripts.borrow_mut();
        for path in paths {
            let inspected = scripts::inspect_script(path);
            if let Some(existing) = list.iter_mut().find(|s| s.path == *path) {
                *existing = inspected;
            } else {
                list.push(inspected);
            }
        }
        for script in list.iter_mut() {
            script.refresh_dependencies();
        }
        scripts::sort_discovered_scripts(&mut list);
        paths
            .first()
            .and_then(|target| list.iter().position(|s| s.path == *target))
    }

    fn confirm_reinstall_script(self: &Rc<Self>, path: &Path) {
        let directory = scripts::scripts_directory();
        let Some(bundled) = scripts::differs_from_bundled(path, &directory) else {
            return;
        };
        let body = format!(
            "The local copy of {} will be overwritten.",
            bundled.filename
        );
        let weak = Rc::downgrade(self);
        let path = path.to_path_buf();
        dialogs::ask(
            &self.dialog,
            "Reinstall bundled script?",
            &body,
            &[
                Response::new("cancel", "Cancel"),
                Response::destructive("reinstall", "Reinstall script"),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response == "reinstall"
                    && let Some(this) = weak.upgrade()
                {
                    this.reinstall_script(&path, bundled);
                }
            },
        );
    }

    fn reinstall_script(self: &Rc<Self>, path: &Path, bundled: &'static scripts::BundledScript) {
        let directory = scripts::scripts_directory();
        match scripts::reinstall_bundled_script(bundled, &directory) {
            Ok(destination) => {
                self.capture_current_script_state();
                let select_idx = self.upsert_installed_scripts(&[destination]);
                let fallback = self.script_index(path);
                self.rebuild_sidebar(select_idx.or(fallback));
                (self.on_pins_changed)();
                self.toasts
                    .add_toast(toast::new(ToastKind::Success, "Script reinstalled"));
            }
            Err(err) => {
                self.toasts.add_toast(toast::new(
                    ToastKind::Error,
                    &format!("Could not reinstall script: {err}"),
                ));
            }
        }
    }

    fn install_script(self: &Rc<Self>, path: &Path) {
        if let Some(name) = path.file_name() {
            self.install_script_as(path, name);
        }
    }

    fn install_script_as(self: &Rc<Self>, path: &Path, name: &OsStr) {
        let directory = scripts::scripts_directory();
        self.install_script_to(path, &directory, name);
    }

    fn install_script_to(self: &Rc<Self>, path: &Path, directory: &Path, name: &OsStr) {
        let Some(index) = self.script_index(path) else {
            return;
        };
        if scripts::is_installed(path, directory) {
            return;
        }
        match scripts::install_script(path, directory, name) {
            Ok(destination) => {
                self.capture_current_script_state();
                let old_key = script_state::canonical_script_key(path);
                let new_key = script_state::canonical_script_key(&destination);
                let mut state = self.saved_state.borrow().clone();
                let had_presets = state.presets_for(&old_key).is_some()
                    || state.pinned.iter().any(|(k, _)| k == &old_key);
                let transferred = state.transfer_script_state(&old_key, new_key);
                let (toast_kind, toast_message) = if transferred {
                    match self.state_store.try_save(&state) {
                        Ok(()) => {
                            *self.saved_state.borrow_mut() = state;
                            (ToastKind::Success, "Script installed".to_string())
                        }
                        Err(err) if had_presets => (
                            ToastKind::Error,
                            format!("Script installed, but could not save preset changes: {err}"),
                        ),
                        Err(_) => {
                            *self.saved_state.borrow_mut() = state;
                            (ToastKind::Success, "Script installed".to_string())
                        }
                    }
                } else {
                    (ToastKind::Success, "Script installed".to_string())
                };
                self.scripts.borrow_mut()[index] = scripts::inspect_script(&destination);
                self.rebuild_sidebar(Some(index));
                self.refresh_orphan_bar();
                (self.on_pins_changed)();
                self.toasts
                    .add_toast(toast::new(toast_kind, &toast_message));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                self.prompt_install_name(path, name);
            }
            Err(err) => {
                self.toasts.add_toast(toast::new(
                    ToastKind::Error,
                    &format!("Could not install script: {err}"),
                ));
            }
        }
    }

    fn prompt_install_name(self: &Rc<Self>, path: &Path, name: &OsStr) {
        let dialog = dialogs::build(
            "Choose a different file name",
            "A file with this name already exists in the Based scripts folder.",
            &[
                Response::new("cancel", "Cancel"),
                Response::suggested("install", "Install"),
            ],
            "install",
            "cancel",
        );
        let entry = gtk::Entry::new();
        entry.set_text(&name.to_string_lossy());
        entry.set_activates_default(true);
        dialog.set_extra_child(Some(&entry));
        let weak = Rc::downgrade(self);
        let path = path.to_path_buf();
        dialogs::choose(&dialog, &self.dialog, move |response| {
            if response == "install"
                && let Some(this) = weak.upgrade()
            {
                this.install_script_as(&path, OsStr::new(entry.text().trim()));
            }
        });
    }

    fn script_actions_popover(self: &Rc<Self>, path: &Path) -> gtk::Popover {
        let popover = gtk::Popover::new();
        popover.add_css_class("based-trim-popover");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        let add_action = |text, action: fn(&Rc<Self>, &Path)| {
            let choice = gtk::Button::new();
            let label = gtk::Label::new(Some(text));
            label.set_xalign(0.0);
            choice.set_child(Some(&label));
            choice.add_css_class("flat");
            content.append(&choice);
            let weak = Rc::downgrade(self);
            let popover = popover.downgrade();
            let path = path.to_path_buf();
            choice.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                if let Some(this) = weak.upgrade() {
                    action(&this, &path);
                }
            });
            (choice, label)
        };
        add_action("Open in editor", |this, path| {
            (this.on_open_script)(path);
        });
        let directory = scripts::scripts_directory();
        let docs_dir = scripts::docs_directory();
        if !scripts::is_installed(path, &directory) {
            add_action("Install script", Self::install_script);
        } else {
            if scripts::differs_from_bundled(path, &directory).is_some() {
                add_action("Reinstall script", Self::confirm_reinstall_script);
            }
            if !script_state::diff_bundled_presets(
                &self.saved_state.borrow(),
                path,
                &directory,
                &docs_dir,
            )
            .is_empty()
            {
                add_action("Reinstall presets", Self::reinstall_presets);
            }
        }
        if self
            .scripts
            .borrow()
            .iter()
            .any(|script| script.path == path && !script.executable)
        {
            add_action("Make executable", Self::make_script_executable);
        }
        let armed: Rc<RefCell<Option<(u8, gtk::Button)>>> = Rc::new(RefCell::new(None));
        let add_armed_action = |id: u8, text, action: fn(&Rc<Self>, &Path)| {
            let choice = gtk::Button::new();
            let label = gtk::Label::new(Some(text));
            label.set_xalign(0.0);
            choice.set_child(Some(&label));
            choice.add_css_class("flat");
            content.append(&choice);
            let weak = Rc::downgrade(self);
            let popover = popover.downgrade();
            let path = path.to_path_buf();
            let armed = armed.clone();
            choice.connect_clicked(move |btn| {
                let is_armed = armed
                    .borrow()
                    .as_ref()
                    .is_some_and(|(armed_id, _)| *armed_id == id);
                if is_armed {
                    armed.borrow_mut().take();
                    btn.remove_css_class("error");
                    if let Some(popover) = popover.upgrade() {
                        popover.popdown();
                    }
                    if let Some(this) = weak.upgrade() {
                        action(&this, &path);
                    }
                } else {
                    if let Some((_, previous)) = armed.borrow_mut().take() {
                        previous.remove_css_class("error");
                    }
                    btn.add_css_class("error");
                    *armed.borrow_mut() = Some((id, btn.clone()));
                }
            });
            (choice, label)
        };
        let key = script_state::canonical_script_key(path);
        let has_presets = self.saved_state.borrow().presets_for(&key).is_some();
        add_armed_action(
            0,
            if has_presets {
                "Delete script only"
            } else {
                "Delete script"
            },
            |this, path| this.trash_script(path, None),
        );
        if has_presets {
            add_armed_action(1, "Delete script and presets", |this, path| {
                let key = script_state::canonical_script_key(path);
                this.trash_script(path, Some(&key));
            });
        }

        crate::ui::clear_initial_popover_prelight(&content);
        popover.set_child(Some(&content));
        popover
    }

    fn trash_script(self: &Rc<Self>, path: &Path, preset_key: Option<&Path>) {
        let Some(index) = self.script_index(path) else {
            return;
        };

        let selected = self.selected_script().map(|script| script.path);
        self.capture_current_script_state();
        let result = fs::symlink_metadata(path)
            .map_err(|err| err.to_string())
            .and_then(|metadata| {
                if !metadata.is_file() && !metadata.is_symlink() {
                    return Err("The selected path is no longer a script file.".into());
                }
                if preset_key.is_some_and(|key| script_state::canonical_script_key(path) != key) {
                    return Err("The script path changed. Choose the script again.".into());
                }
                gio::File::for_path(path)
                    .trash(None::<&gio::Cancellable>)
                    .map_err(|err| err.to_string())
            });
        if let Err(err) = result {
            self.toasts.add_toast(toast::new(
                ToastKind::Error,
                &format!("Could not move script to Trash: {err}"),
            ));
            return;
        }

        let (kind, message) = if let Some(key) = preset_key {
            let mut state = self.saved_state.borrow().clone();
            state.presets.remove(key);
            state.active_presets.remove(key);
            state.pinned.retain(|(path, _)| path != key);
            state.scripts.remove(key);
            match self.state_store.try_save(&state) {
                Ok(()) => {
                    *self.saved_state.borrow_mut() = state;
                    (
                        ToastKind::Info,
                        "Script moved to Trash and presets deleted".to_string(),
                    )
                }
                Err(err) => (
                    ToastKind::Error,
                    format!("Script moved to Trash, but could not save preset changes: {err}"),
                ),
            }
        } else {
            (ToastKind::Info, "Script moved to Trash".to_string())
        };

        let next = {
            let mut scripts = self.scripts.borrow_mut();
            scripts.remove(index);
            let next = scripts[..index]
                .iter()
                .filter(|script| script.path.is_file())
                .count();
            scripts.retain(|script| script.path.is_file());
            scripts
                .iter()
                .position(|script| selected.as_ref() == Some(&script.path))
                .or_else(|| scripts.len().checked_sub(1).map(|last| next.min(last)))
        };
        self.rebuild_sidebar(next);
        self.refresh_orphan_bar();
        (self.on_pins_changed)();
        self.toasts.add_toast(toast::new(kind, &message));
    }

    fn show_empty_state(&self) {
        let dir = display_path(&scripts::scripts_directory(), &glib::home_dir());
        let status = adw::StatusPage::builder()
            .icon_name("utilities-terminal-symbolic")
            .title("No Scripts Found")
            .description(format!(
                "Place executable scripts in {dir} or click Browse… to run any script on disk."
            ))
            .vexpand(true)
            .build();
        self.form_box.append(&status);
    }

    fn build_field_row(
        self: &Rc<Self>,
        spec: &FieldSpec,
        saved: Option<&SavedFieldValue>,
    ) -> FieldControl {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let invalid_saved =
            Rc::new(RefCell::new(saved.cloned().filter(|value| {
                scripts::normalize(spec, Some(value.clone())).is_err()
            })));
        let touched = Rc::new(Cell::new(saved.is_some()));
        let weak = Rc::downgrade(self);
        let changed = {
            let invalid_saved = invalid_saved.clone();
            let touched = touched.clone();
            move || {
                invalid_saved.borrow_mut().take();
                touched.set(true);
                if let Some(this) = weak.upgrade() {
                    this.update_run_sensitivity();
                }
            }
        };

        if spec.field_type != FieldType::Bool {
            let label_text = if spec.required {
                format!("{} *", spec.label)
            } else {
                spec.label.clone()
            };
            let label = gtk::Label::new(Some(&label_text));
            label.set_xalign(0.0);
            label.add_css_class("heading");
            container.append(&label);
        }

        let saved_text = match saved {
            Some(SavedFieldValue::Text(s)) => Some(s.as_str()),
            _ => None,
        };

        // GtkSpinButton stores a double; use text for ranges where it cannot
        // represent every integer exactly.
        const EXACT_SPIN_LIMIT: i64 = 1 << 53;
        let widget_type = match spec.field_type {
            FieldType::Int
                if scripts::int_min(spec) < -EXACT_SPIN_LIMIT
                    || scripts::int_max(spec) > EXACT_SPIN_LIMIT =>
            {
                FieldType::Text
            }
            other => other,
        };
        let widget = match widget_type {
            FieldType::Text => {
                let entry = gtk::Entry::new();
                if spec.field_type == FieldType::Int {
                    entry.set_input_purpose(gtk::InputPurpose::Number);
                    let value = saved_text
                        .map_or_else(|| scripts::default_int(spec).to_string(), str::to_owned);
                    entry.set_text(&value);
                } else if let Some(val) = saved_text.or(spec.default.as_deref()) {
                    entry.set_text(val);
                }
                if spec.monospace {
                    entry.add_css_class("monospace");
                }
                if let Some(ref ph) = spec.placeholder {
                    entry.set_placeholder_text(Some(ph));
                }
                entry.connect_changed(move |_| changed());
                container.append(&entry);
                FieldWidget::Text(entry)
            }
            FieldType::Multiline | FieldType::List => {
                let buffer = gtk::TextBuffer::new(None);
                if let Some(val) = saved_text.or(spec.default.as_deref()) {
                    buffer.set_text(val);
                }
                let view = gtk::TextView::with_buffer(&buffer);
                if spec.monospace {
                    view.set_monospace(true);
                }
                view.set_wrap_mode(gtk::WrapMode::WordChar);
                view.set_top_margin(6);
                view.set_bottom_margin(6);
                view.set_left_margin(8);
                view.set_right_margin(8);
                let scroll = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .min_content_height(if spec.field_type == FieldType::Multiline {
                        88
                    } else {
                        64
                    })
                    .child(&view)
                    .build();
                scroll.add_css_class("script-text-frame");
                scroll_wheel_only_when_focused(&scroll, &view);
                buffer.connect_changed(move |_| changed());
                container.append(&scroll);
                if let Some(ref ph) = spec.placeholder {
                    let ph_label = gtk::Label::new(Some(ph));
                    ph_label.set_xalign(0.0);
                    ph_label.set_wrap(true);
                    ph_label.add_css_class("caption");
                    ph_label.add_css_class("dim-label");
                    container.append(&ph_label);
                }
                if spec.field_type == FieldType::Multiline {
                    FieldWidget::Multiline(buffer)
                } else {
                    FieldWidget::List(buffer)
                }
            }
            FieldType::Int => {
                let lo = scripts::int_min(spec);
                let hi = scripts::int_max(spec);
                let initial = saved_text
                    .and_then(|s| s.parse::<i64>().ok())
                    .map(|n| n.clamp(lo, hi))
                    .unwrap_or_else(|| scripts::default_int(spec))
                    as f64;
                let adj = gtk::Adjustment::new(initial, lo as f64, hi as f64, 1.0, 10.0, 0.0);
                let spin = gtk::SpinButton::new(Some(&adj), 1.0, 0);
                spin.set_halign(gtk::Align::Start);
                spin.set_numeric(true);
                if invalid_saved.borrow().is_some()
                    && let Some(text) = saved_text
                {
                    spin.set_text(text);
                }
                crate::ui::restrict_int_input(&spin, lo < 0);
                if lo >= 0 {
                    let key_ctl = gtk::EventControllerKey::new();
                    key_ctl.set_propagation_phase(gtk::PropagationPhase::Capture);
                    let spin_weak = spin.downgrade();
                    key_ctl.connect_key_pressed(move |_, key, _, state| {
                        let cmd_mods = state
                            & (gtk::gdk::ModifierType::CONTROL_MASK
                                | gtk::gdk::ModifierType::ALT_MASK
                                | gtk::gdk::ModifierType::SUPER_MASK);
                        if cmd_mods.is_empty() {
                            match key {
                                gtk::gdk::Key::plus | gtk::gdk::Key::KP_Add => {
                                    if let Some(spin) = spin_weak.upgrade() {
                                        spin.spin(gtk::SpinType::StepForward, 1.0);
                                    }
                                    return glib::Propagation::Stop;
                                }
                                gtk::gdk::Key::minus | gtk::gdk::Key::KP_Subtract => {
                                    if let Some(spin) = spin_weak.upgrade() {
                                        spin.spin(gtk::SpinType::StepBackward, 1.0);
                                    }
                                    return glib::Propagation::Stop;
                                }
                                _ => {}
                            }
                        }
                        glib::Propagation::Proceed
                    });
                    spin.add_controller(key_ctl);
                }
                spin.connect_changed(move |_| changed());
                crate::ui::disable_scroll_wheel(&spin);
                container.append(&spin);
                FieldWidget::Int(spin)
            }
            FieldType::Bool => {
                let check = gtk::CheckButton::new();
                let label = gtk::Label::new(None);
                label.set_xalign(0.0);
                label.set_wrap(true);
                label.set_markup(&format_bool_label_markup(&spec.label));
                check.set_child(Some(&label));
                check.add_css_class("based-labeled-check");
                let active = match saved_text {
                    Some("true" | "1") => true,
                    Some("false" | "0") => false,
                    _ => default_bool_value(spec),
                };
                check.set_active(active);
                check.set_inconsistent(invalid_saved.borrow().is_some());
                check.connect_toggled(move |check| {
                    check.set_inconsistent(false);
                    changed();
                });
                container.append(&check);
                FieldWidget::Bool(check)
            }
            FieldType::Choice => {
                let refs: Vec<&str> = spec.option_labels.iter().map(String::as_str).collect();
                let dropdown = gtk::DropDown::from_strings(&refs);
                dropdown.set_halign(gtk::Align::Start);
                let initial = saved_text
                    .and_then(|val| spec.options.iter().position(|o| o == val))
                    .unwrap_or_else(|| default_option_index(spec, &spec.options));
                dropdown.set_selected(if invalid_saved.borrow().is_some() {
                    gtk::INVALID_LIST_POSITION
                } else {
                    initial as u32
                });
                dropdown.connect_selected_notify(move |_| changed());
                container.append(&dropdown);
                FieldWidget::Choice {
                    dropdown,
                    options: spec.options.clone(),
                }
            }
            FieldType::Slider => {
                let max_idx = spec.options.len().saturating_sub(1);
                let stale = invalid_saved.borrow().is_some();
                let initial = saved_text
                    .and_then(|val| spec.options.iter().position(|o| o == val))
                    .unwrap_or_else(|| default_option_index(spec, &spec.options))
                    .min(max_idx);
                let scale = gtk::Scale::with_range(
                    gtk::Orientation::Horizontal,
                    if stale { -1.0 } else { 0.0 },
                    max_idx.max(1) as f64,
                    1.0,
                );
                scale.set_hexpand(true);
                scale.set_draw_value(false);
                scale.set_digits(0);
                scale.set_round_digits(0);
                scale.adjustment().set_page_increment(1.0);
                crate::ui::disable_scroll_wheel(&scale);
                if max_idx == 0 && !stale {
                    scale.set_sensitive(false);
                } else {
                    for i in 0..=max_idx {
                        scale.add_mark(i as f64, gtk::PositionType::Bottom, None);
                    }
                }
                scale.set_value(if stale { -1.0 } else { initial as f64 });

                let options_for_label = spec.option_labels.clone();
                let value_label = gtk::Label::new(Some(
                    slider_option(&scale, &options_for_label)
                        .map_or("Select an option", String::as_str),
                ));
                value_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                value_label.set_xalign(0.0);
                value_label.set_tooltip_text(Some(&value_label.text()));
                value_label.add_css_class("script-slider-value");
                scale.update_property(&[
                    gtk::accessible::Property::Label(&spec.label),
                    gtk::accessible::Property::ValueText(&value_label.text()),
                ]);

                let label_ref = value_label.clone();
                scale.connect_value_changed(move |scale| {
                    let label = slider_option(scale, &options_for_label);
                    if label.is_some() && scale.adjustment().lower() < 0.0 {
                        scale.adjustment().set_lower(0.0);
                        if max_idx == 0 {
                            scale.set_sensitive(false);
                        }
                    }
                    let text = label.map_or("Select an option", String::as_str);
                    label_ref.set_text(text);
                    label_ref.set_tooltip_text(Some(text));
                    scale.update_property(&[gtk::accessible::Property::ValueText(text)]);
                    changed();
                });

                container.append(&scale);
                container.append(&value_label);
                FieldWidget::Slider {
                    scale,
                    options: spec.options.clone(),
                }
            }
            FieldType::File | FieldType::Dir => {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let entry = gtk::Entry::new();
                entry.set_hexpand(true);
                if let Some(val) = saved_text.or(spec.default.as_deref()) {
                    entry.set_text(val);
                }
                if let Some(ref ph) = spec.placeholder {
                    entry.set_placeholder_text(Some(ph));
                }
                entry.connect_changed(move |_| changed());

                let is_dir = spec.field_type == FieldType::Dir;
                // Mark a path that does not resolve on focus-out; once marked,
                // clear the mark live as soon as the text resolves (or empties).
                {
                    let weak = Rc::downgrade(self);
                    let entry_ref = entry.clone();
                    let focus_ctl = gtk::EventControllerFocus::new();
                    focus_ctl.connect_leave(move |_| {
                        if let Some(this) = weak.upgrade()
                            && !path_field_value_is_valid(
                                is_dir,
                                entry_ref.text().as_str(),
                                &this.initial_folder(),
                                &glib::home_dir(),
                            )
                        {
                            entry_ref.add_css_class(INVALID_PATH_CLASS);
                        }
                    });
                    entry.add_controller(focus_ctl);
                }
                {
                    let weak = Rc::downgrade(self);
                    let entry_ref = entry.clone();
                    entry.connect_changed(move |_| {
                        if entry_ref.has_css_class(INVALID_PATH_CLASS)
                            && let Some(this) = weak.upgrade()
                            && path_field_value_is_valid(
                                is_dir,
                                entry_ref.text().as_str(),
                                &this.initial_folder(),
                                &glib::home_dir(),
                            )
                        {
                            entry_ref.remove_css_class(INVALID_PATH_CLASS);
                        }
                    });
                }
                // Enter commits the entry: flash red, as the paths entries do,
                // when the path does not resolve. Valid or empty is a no-op.
                {
                    let weak = Rc::downgrade(self);
                    let flash_gen = Rc::new(Cell::new(0u64));
                    entry.connect_activate(move |entry| {
                        if let Some(this) = weak.upgrade() {
                            let text = entry.text();
                            if !text.trim().is_empty()
                                && !path_field_value_is_valid(
                                    is_dir,
                                    text.as_str(),
                                    &this.initial_folder(),
                                    &glib::home_dir(),
                                )
                            {
                                flash_entry_error(entry, &flash_gen);
                            }
                        }
                    });
                }

                let browse = gtk::Button::with_label("Browse…");
                browse.add_css_class("based-browse-button");
                let weak = Rc::downgrade(self);
                let entry_ref = entry.clone();
                browse.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.pick_single_path(&entry_ref, is_dir);
                    }
                });

                row.append(&entry);
                row.append(&browse);
                container.append(&row);
                FieldWidget::PathEntry(entry)
            }
            FieldType::Paths => {
                let supports_excludes = spec.excludes;
                let mut initial = PathFilterState::default();
                if let Some(SavedFieldValue::Paths { include, exclude }) = saved {
                    for item in include {
                        let p = PathBuf::from(item);
                        if !initial.include.contains(&p) {
                            initial.include.push(p);
                        }
                    }
                    if supports_excludes {
                        for item in exclude {
                            let trimmed = item.trim();
                            if !trimmed.is_empty() && !initial.exclude.iter().any(|e| e == trimmed)
                            {
                                initial.exclude.push(trimmed.to_owned());
                            }
                        }
                    }
                }
                let paths = Rc::new(RefCell::new(initial));
                let list = gtk::ListBox::new();
                list.set_selection_mode(gtk::SelectionMode::None);
                list.add_css_class("boxed-list");
                list.set_visible(false);
                if !paths.borrow().is_empty() {
                    self.rebuild_paths_list(&paths, &list, supports_excludes);
                }

                let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let exclude_mode = Rc::new(Cell::new(false));
                let path_entry = gtk::Entry::new();
                path_entry.set_placeholder_text(Some("Enter a path"));
                path_entry.set_hexpand(true);
                let add_files = gtk::Button::with_label("+ File…");
                let add_folder = gtk::Button::with_label("+ Folder…");

                let mut action_stops: Vec<gtk::Widget> = Vec::with_capacity(4);
                if supports_excludes {
                    let mode_toggle = gtk::ToggleButton::new();
                    let mode_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    let mode_icon = gtk::Image::from_icon_name("view-reveal-symbolic");
                    let mode_label = gtk::Label::new(Some("Include"));
                    mode_box.append(&mode_icon);
                    mode_box.append(&mode_label);
                    mode_toggle.set_child(Some(&mode_box));
                    mode_toggle.add_css_class("script-path-mode-include");

                    let exclude_mode_ref = exclude_mode.clone();
                    let path_entry_ref = path_entry.clone();
                    let add_files_ref = add_files.clone();
                    let add_folder_ref = add_folder.clone();
                    mode_toggle.connect_toggled(move |btn| {
                        let is_exclude = btn.is_active();
                        exclude_mode_ref.set(is_exclude);
                        if is_exclude {
                            mode_icon.set_icon_name(Some("view-conceal-symbolic"));
                            mode_label.set_text("Exclude");
                            btn.remove_css_class("script-path-mode-include");
                            btn.add_css_class("script-path-mode-exclude");
                            path_entry_ref.set_placeholder_text(Some("Enter path or glob to skip"));
                            path_entry_ref.remove_css_class("based-open-location-error");
                            add_files_ref.set_label("− File…");
                            add_folder_ref.set_label("− Folder…");
                        } else {
                            mode_icon.set_icon_name(Some("view-reveal-symbolic"));
                            mode_label.set_text("Include");
                            btn.remove_css_class("script-path-mode-exclude");
                            btn.add_css_class("script-path-mode-include");
                            path_entry_ref.set_placeholder_text(Some("Enter a path"));
                            add_files_ref.set_label("+ File…");
                            add_folder_ref.set_label("+ Folder…");
                        }
                    });
                    actions.append(&mode_toggle);
                    action_stops.push(mode_toggle.upcast());
                }

                actions.append(&path_entry);
                actions.append(&add_files);
                actions.append(&add_folder);
                action_stops.push(path_entry.clone().upcast());
                action_stops.push(add_files.clone().upcast());
                action_stops.push(add_folder.clone().upcast());

                {
                    let key_ctl = gtk::EventControllerKey::new();
                    key_ctl.set_propagation_phase(gtk::PropagationPhase::Capture);
                    let weak = Rc::downgrade(self);
                    let actions_weak = actions.downgrade();
                    let container_weak = container.downgrade();
                    let list_weak = list.downgrade();
                    let paths_ref = paths.clone();
                    let path_entry_ref = path_entry.clone();
                    key_ctl.connect_key_pressed(move |_, key, _, state| {
                        if has_nav_modifier(state) {
                            return glib::Propagation::Proceed;
                        }
                        let (Some(this), Some(actions)) = (weak.upgrade(), actions_weak.upgrade())
                        else {
                            return glib::Propagation::Proceed;
                        };
                        let Some(focus) = actions.root().and_then(|root| root.focus()) else {
                            return glib::Propagation::Proceed;
                        };
                        let Some(idx) = action_stops
                            .iter()
                            .position(|w| &focus == w || focus.is_ancestor(w))
                        else {
                            return glib::Propagation::Proceed;
                        };
                        let entry_widget = path_entry_ref.upcast_ref::<gtk::Widget>();
                        let in_entry = &action_stops[idx] == entry_widget;
                        match key {
                            gtk::gdk::Key::Left | gtk::gdk::Key::KP_Left => {
                                if in_entry
                                    && (path_entry_ref.selection_bounds().is_some()
                                        || path_entry_ref.position() > 0)
                                {
                                    return glib::Propagation::Proceed;
                                }
                                let next_idx = (idx + action_stops.len() - 1) % action_stops.len();
                                let target = &action_stops[next_idx];
                                if target == entry_widget {
                                    grab_entry_focus_without_selecting(&path_entry_ref);
                                    path_entry_ref.set_position(-1);
                                } else {
                                    grab_keyboard_focus(target);
                                }
                                glib::Propagation::Stop
                            }
                            gtk::gdk::Key::Right | gtk::gdk::Key::KP_Right => {
                                if in_entry {
                                    let len = path_entry_ref.text().chars().count() as i32;
                                    if path_entry_ref.selection_bounds().is_some()
                                        || path_entry_ref.position() < len
                                    {
                                        return glib::Propagation::Proceed;
                                    }
                                }
                                let next_idx = (idx + 1) % action_stops.len();
                                let target = &action_stops[next_idx];
                                if target == entry_widget {
                                    grab_entry_focus_without_selecting(&path_entry_ref);
                                    path_entry_ref.set_position(0);
                                } else {
                                    grab_keyboard_focus(target);
                                }
                                glib::Propagation::Stop
                            }
                            gtk::gdk::Key::Up | gtk::gdk::Key::KP_Up => {
                                let count = {
                                    let st = paths_ref.borrow();
                                    st.include.len()
                                        + if supports_excludes {
                                            st.exclude.len()
                                        } else {
                                            0
                                        }
                                };
                                if count > 0
                                    && let Some(list) = list_weak.upgrade()
                                    && focus_path_row(&list, (count - 1) as i32, PathRowColumn::Row)
                                {
                                    return glib::Propagation::Stop;
                                }
                                if let Some(container) = container_weak.upgrade()
                                    && this.navigate_from_field(&container, false)
                                {
                                    return glib::Propagation::Stop;
                                }
                                glib::Propagation::Proceed
                            }
                            gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down => {
                                if let Some(container) = container_weak.upgrade()
                                    && this.navigate_from_field(&container, true)
                                {
                                    return glib::Propagation::Stop;
                                }
                                glib::Propagation::Proceed
                            }
                            _ => glib::Propagation::Proceed,
                        }
                    });
                    actions.add_controller(key_ctl);
                }

                {
                    let weak = Rc::downgrade(self);
                    let paths = paths.clone();
                    let list = list.clone();
                    let exclude_mode = exclude_mode.clone();
                    let flash_gen = Rc::new(Cell::new(0u64));
                    path_entry.connect_activate(move |entry| {
                        let Some(this) = weak.upgrade() else {
                            return;
                        };
                        let text = entry.text();
                        if text.trim().is_empty() {
                            return;
                        }
                        let home = glib::home_dir();
                        if exclude_mode.get() {
                            if let Some(pattern) = normalize_exclude_entry(text.as_str(), &home) {
                                flash_gen.set(flash_gen.get().wrapping_add(1));
                                entry.remove_css_class("based-open-location-error");
                                this.append_exclude_entry(&paths, &list, pattern);
                                entry.set_text("");
                            }
                            return;
                        }
                        let base_dir = this.initial_folder();
                        if let Some(path) = resolve_existing_path(text.as_str(), &base_dir, &home) {
                            flash_gen.set(flash_gen.get().wrapping_add(1));
                            entry.remove_css_class("based-open-location-error");
                            this.append_path(&paths, &list, path, supports_excludes);
                            entry.set_text("");
                        } else {
                            entry.add_css_class("based-open-location-error");
                            let generation = flash_gen.get().wrapping_add(1);
                            flash_gen.set(generation);
                            let entry_weak = entry.downgrade();
                            let flash_ref = flash_gen.clone();
                            glib::timeout_add_local_once(Duration::from_secs(1), move || {
                                if flash_ref.get() == generation
                                    && let Some(entry) = entry_weak.upgrade()
                                {
                                    entry.remove_css_class("based-open-location-error");
                                }
                            });
                        }
                    });
                }
                {
                    let weak = Rc::downgrade(self);
                    let paths = paths.clone();
                    let list = list.clone();
                    let exclude_mode = exclude_mode.clone();
                    add_files.connect_clicked(move |_| {
                        if let Some(this) = weak.upgrade() {
                            this.pick_multiple_files(
                                paths.clone(),
                                list.clone(),
                                exclude_mode.get(),
                                supports_excludes,
                            );
                        }
                    });
                }
                {
                    let weak = Rc::downgrade(self);
                    let paths = paths.clone();
                    let list = list.clone();
                    let exclude_mode = exclude_mode.clone();
                    add_folder.connect_clicked(move |_| {
                        if let Some(this) = weak.upgrade() {
                            this.pick_folder_into_list(
                                paths.clone(),
                                list.clone(),
                                exclude_mode.get(),
                                supports_excludes,
                            );
                        }
                    });
                }

                container.append(&list);
                container.append(&actions);
                FieldWidget::Paths(paths)
            }
        };

        if let Some(ref help) = spec.help {
            let caption = gtk::Label::new(Some(help));
            caption.set_xalign(0.0);
            caption.set_wrap(true);
            caption.add_css_class("caption");
            caption.add_css_class("dim-label");
            container.append(&caption);
        }

        FieldControl {
            spec: spec.clone(),
            widget,
            container,
            invalid_saved,
            touched,
        }
    }

    fn append_path(
        self: &Rc<Self>,
        paths: &Rc<RefCell<PathFilterState>>,
        list: &gtk::ListBox,
        path: PathBuf,
        supports_excludes: bool,
    ) {
        let existing_idx = {
            let mut state = paths.borrow_mut();
            if let Some(idx) = state.include.iter().position(|p| p == &path) {
                Some(idx)
            } else {
                let path_str = path.to_string_lossy();
                state.exclude.retain(|e| e != path_str.as_ref());
                state.include.push(path);
                None
            }
        };
        if let Some(idx) = existing_idx {
            if let Some(row) = list.row_at_index(idx as i32) {
                self.flash_duplicate_path_row(&row);
            }
            return;
        }
        self.rebuild_paths_list(paths, list, supports_excludes);
        self.paths_changed(paths);
    }

    fn append_exclude_entry(
        self: &Rc<Self>,
        paths: &Rc<RefCell<PathFilterState>>,
        list: &gtk::ListBox,
        entry: String,
    ) {
        let existing_row_idx = {
            let mut state = paths.borrow_mut();
            if let Some(idx) = state.exclude.iter().position(|e| e == &entry) {
                Some(state.include.len() + idx)
            } else {
                let entry_path = Path::new(&entry);
                state.include.retain(|p| p != entry_path);
                state.exclude.push(entry);
                None
            }
        };
        if let Some(idx) = existing_row_idx {
            if let Some(row) = list.row_at_index(idx as i32) {
                self.flash_duplicate_path_row(&row);
            }
            return;
        }
        self.rebuild_paths_list(paths, list, true);
        self.paths_changed(paths);
    }

    fn paths_changed(&self, paths: &Rc<RefCell<PathFilterState>>) {
        if let Some(control) = self.controls.borrow().iter().find(|control| {
            matches!(&control.widget, FieldWidget::Paths(field) if Rc::ptr_eq(field, paths))
        }) {
            control.invalid_saved.borrow_mut().take();
            control.touched.set(true);
        }
        self.update_run_sensitivity();
    }

    fn flash_duplicate_path_row(self: &Rc<Self>, row: &gtk::ListBoxRow) {
        let key = row.as_ptr() as usize;
        let generation = {
            let mut gens = self.duplicate_flash_gens.borrow_mut();
            let next = gens.get(&key).copied().unwrap_or(0).wrapping_add(1);
            gens.insert(key, next);
            next
        };
        row.add_css_class("script-path-duplicate");
        let weak = Rc::downgrade(self);
        let row_weak = row.downgrade();
        glib::timeout_add_local_once(Duration::from_secs(1), move || {
            if let Some(this) = weak.upgrade() {
                let mut gens = this.duplicate_flash_gens.borrow_mut();
                if gens.get(&key).copied() == Some(generation) {
                    gens.remove(&key);
                    if let Some(row) = row_weak.upgrade() {
                        row.remove_css_class("script-path-duplicate");
                    }
                }
            }
        });
    }

    fn rebuild_paths_list(
        self: &Rc<Self>,
        paths: &Rc<RefCell<PathFilterState>>,
        list: &gtk::ListBox,
        supports_excludes: bool,
    ) {
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        let home = glib::home_dir();
        let captured = paths.borrow().clone();
        list.set_visible(!captured.is_empty());

        for (idx, path) in captured.include.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.set_margin_top(4);
            row.set_margin_bottom(4);
            row.set_margin_start(8);
            row.set_margin_end(4);

            let display_text = display_path(path, &home);
            let slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            slot.set_hexpand(true);
            let label = gtk::Label::new(Some(&display_text));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            label.set_tooltip_text(Some(&path.display().to_string()));
            slot.append(&label);
            row.append(&slot);

            let start_edit: Rc<dyn Fn()> = {
                let weak = Rc::downgrade(self);
                let paths_ref = paths.clone();
                let list_ref = list.clone();
                let slot = slot.clone();
                let label = label.clone();
                let initial_text = display_text.clone();
                Rc::new(move || {
                    if let Some(this) = weak.upgrade() {
                        this.begin_inline_path_edit(
                            &slot,
                            &label,
                            &initial_text,
                            &paths_ref,
                            &list_ref,
                            idx,
                            false,
                            supports_excludes,
                        );
                    }
                })
            };
            {
                let dbl_click = gtk::GestureClick::new();
                dbl_click.set_button(gtk::gdk::BUTTON_PRIMARY);
                let start_edit = start_edit.clone();
                dbl_click.connect_pressed(move |gesture, n_press, _, _| {
                    if n_press == 2 {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        start_edit();
                    }
                });
                slot.add_controller(dbl_click);
            }

            let toggle_button = if supports_excludes {
                let toggle = gtk::Button::from_icon_name("view-reveal-symbolic");
                toggle.add_css_class("flat");
                toggle.add_css_class("script-path-include-icon");
                toggle.set_valign(gtk::Align::Center);
                toggle.update_property(&[gtk::accessible::Property::Label("Exclude path")]);
                let weak = Rc::downgrade(self);
                let paths_ref = paths.clone();
                let list_ref = list.clone();
                toggle.connect_clicked(move |btn| {
                    if let Some(this) = weak.upgrade() {
                        let col = if btn.has_focus() {
                            PathRowColumn::Toggle
                        } else {
                            PathRowColumn::Row
                        };
                        let moved = {
                            let mut state = paths_ref.borrow_mut();
                            if idx < state.include.len() {
                                let p = state.include.remove(idx);
                                let s = p.to_string_lossy().into_owned();
                                if !state.exclude.iter().any(|e| e == &s) {
                                    state.exclude.push(s);
                                }
                                true
                            } else {
                                false
                            }
                        };
                        if moved {
                            this.rebuild_paths_list(&paths_ref, &list_ref, true);
                            this.paths_changed(&paths_ref);
                            focus_after_list_mutation(&list_ref, idx, col);
                        }
                    }
                });
                row.append(&toggle);
                Some(toggle)
            } else {
                None
            };

            let remove = gtk::Button::from_icon_name("window-close-symbolic");
            remove.add_css_class("flat");
            remove.set_valign(gtk::Align::Center);
            remove.update_property(&[gtk::accessible::Property::Label("Remove path")]);
            let weak = Rc::downgrade(self);
            let paths_ref = paths.clone();
            let list_ref = list.clone();
            remove.connect_clicked(move |btn| {
                if let Some(this) = weak.upgrade() {
                    let col = if btn.has_focus() {
                        PathRowColumn::Remove
                    } else {
                        PathRowColumn::Row
                    };
                    if idx < paths_ref.borrow().include.len() {
                        paths_ref.borrow_mut().include.remove(idx);
                    }
                    this.rebuild_paths_list(&paths_ref, &list_ref, supports_excludes);
                    this.paths_changed(&paths_ref);
                    focus_after_list_mutation(&list_ref, idx, col);
                }
            });
            row.append(&remove);

            let list_row = gtk::ListBoxRow::new();
            list_row.add_css_class("script-path-row");
            list_row.set_activatable(false);
            list_row.set_selectable(false);
            list_row.set_focusable(true);
            list_row.set_child(Some(&row));
            self.attach_path_row_key_controller(
                &list_row,
                list,
                &label,
                toggle_button.as_ref(),
                &remove,
                start_edit.clone(),
            );

            {
                let weak = Rc::downgrade(self);
                let start_edit = start_edit.clone();
                crate::ui::attach_editable_copy_path_menu(
                    &list_row,
                    path.clone(),
                    path.is_dir(),
                    move || start_edit(),
                    move |kind| {
                        if let Some(this) = weak.upgrade() {
                            let t = toast::new(ToastKind::Success, kind.toast_message());
                            t.set_timeout(2);
                            this.toasts.add_toast(t);
                        }
                    },
                );
            }
            list.append(&list_row);
        }

        if !supports_excludes {
            return;
        }

        let mut pattern_pills: Vec<(String, glib::WeakRef<gtk::Label>)> = Vec::new();

        for (idx, entry) in captured.exclude.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.set_margin_top(4);
            row.set_margin_bottom(4);
            row.set_margin_start(8);
            row.set_margin_end(4);

            let kind = classify_exclude_entry(entry);
            let is_concrete_path = kind == ExcludeEntryKind::Path;
            let entry_path = Path::new(entry);
            let resolved_existing = if is_concrete_path {
                entry_path
                    .canonicalize()
                    .ok()
                    .filter(|p| p.is_file() || p.is_dir())
            } else {
                None
            };
            let display_text = if is_concrete_path {
                display_path(entry_path, &home)
            } else {
                entry.clone()
            };

            let slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            slot.set_hexpand(true);
            let label = gtk::Label::new(Some(&display_text));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            label.add_css_class("script-path-excluded-label");
            if is_concrete_path {
                label.set_tooltip_text(Some(entry));
            }
            slot.append(&label);
            row.append(&slot);

            let start_edit: Rc<dyn Fn()> = {
                let weak = Rc::downgrade(self);
                let paths_ref = paths.clone();
                let list_ref = list.clone();
                let slot = slot.clone();
                let label = label.clone();
                let initial_text = display_text.clone();
                Rc::new(move || {
                    if let Some(this) = weak.upgrade() {
                        this.begin_inline_path_edit(
                            &slot,
                            &label,
                            &initial_text,
                            &paths_ref,
                            &list_ref,
                            idx,
                            true,
                            true,
                        );
                    }
                })
            };
            {
                let dbl_click = gtk::GestureClick::new();
                dbl_click.set_button(gtk::gdk::BUTTON_PRIMARY);
                let start_edit = start_edit.clone();
                dbl_click.connect_pressed(move |gesture, n_press, _, _| {
                    if n_press == 2 {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        start_edit();
                    }
                });
                slot.add_controller(dbl_click);
            }

            if let Some(tag_text) = match kind {
                ExcludeEntryKind::Glob => Some("glob"),
                ExcludeEntryKind::Pattern => Some("pattern"),
                ExcludeEntryKind::Path => None,
            } {
                let pill = gtk::Label::new(Some(tag_text));
                pill.add_css_class("script-path-tag-pill");
                pill.set_valign(gtk::Align::Center);
                row.append(&pill);
                pattern_pills.push((entry.clone(), pill.downgrade()));
            }

            let row_idx = captured.include.len() + idx;
            let toggle_button = if let Some(target_path) = resolved_existing.clone() {
                let toggle = gtk::Button::from_icon_name("view-conceal-symbolic");
                toggle.add_css_class("flat");
                toggle.add_css_class("script-path-exclude-icon");
                toggle.set_valign(gtk::Align::Center);
                toggle.update_property(&[gtk::accessible::Property::Label("Include path")]);
                let weak = Rc::downgrade(self);
                let paths_ref = paths.clone();
                let list_ref = list.clone();
                toggle.connect_clicked(move |btn| {
                    if let Some(this) = weak.upgrade() {
                        let col = if btn.has_focus() {
                            PathRowColumn::Toggle
                        } else {
                            PathRowColumn::Row
                        };
                        let moved = {
                            let mut state = paths_ref.borrow_mut();
                            if idx < state.exclude.len() {
                                state.exclude.remove(idx);
                                if !state.include.contains(&target_path) {
                                    state.include.push(target_path.clone());
                                }
                                true
                            } else {
                                false
                            }
                        };
                        if moved {
                            this.rebuild_paths_list(&paths_ref, &list_ref, true);
                            this.paths_changed(&paths_ref);
                            focus_after_list_mutation(&list_ref, row_idx, col);
                        }
                    }
                });
                row.append(&toggle);
                Some(toggle)
            } else {
                let icon = gtk::Image::from_icon_name("view-conceal-symbolic");
                icon.add_css_class("script-path-exclude-icon");
                icon.add_css_class("script-path-status-icon");
                icon.set_valign(gtk::Align::Center);
                row.append(&icon);
                None
            };

            let remove = gtk::Button::from_icon_name("window-close-symbolic");
            remove.add_css_class("flat");
            remove.set_valign(gtk::Align::Center);
            remove.update_property(&[gtk::accessible::Property::Label("Remove exclude entry")]);
            let weak = Rc::downgrade(self);
            let paths_ref = paths.clone();
            let list_ref = list.clone();
            remove.connect_clicked(move |btn| {
                if let Some(this) = weak.upgrade() {
                    let col = if btn.has_focus() {
                        PathRowColumn::Remove
                    } else {
                        PathRowColumn::Row
                    };
                    if idx < paths_ref.borrow().exclude.len() {
                        paths_ref.borrow_mut().exclude.remove(idx);
                    }
                    this.rebuild_paths_list(&paths_ref, &list_ref, true);
                    this.paths_changed(&paths_ref);
                    focus_after_list_mutation(&list_ref, row_idx, col);
                }
            });
            row.append(&remove);

            let list_row = gtk::ListBoxRow::new();
            list_row.add_css_class("script-path-row");
            list_row.set_activatable(false);
            list_row.set_selectable(false);
            list_row.set_focusable(true);
            list_row.set_child(Some(&row));
            self.attach_path_row_key_controller(
                &list_row,
                list,
                &label,
                toggle_button.as_ref(),
                &remove,
                start_edit.clone(),
            );

            {
                let weak = Rc::downgrade(self);
                let start_edit = start_edit.clone();
                if is_concrete_path {
                    let path_for_menu = resolved_existing
                        .clone()
                        .unwrap_or_else(|| entry_path.to_path_buf());
                    let is_dir = path_for_menu.is_dir();
                    crate::ui::attach_editable_copy_path_menu(
                        &list_row,
                        path_for_menu,
                        is_dir,
                        move || start_edit(),
                        move |kind| {
                            if let Some(this) = weak.upgrade() {
                                let t = toast::new(ToastKind::Success, kind.toast_message());
                                t.set_timeout(2);
                                this.toasts.add_toast(t);
                            }
                        },
                    );
                } else {
                    crate::ui::attach_copy_text_menu(
                        &list_row,
                        "Copy pattern",
                        entry.clone(),
                        move || start_edit(),
                        move || {
                            if let Some(this) = weak.upgrade() {
                                let t = toast::new(ToastKind::Success, "Pattern copied");
                                t.set_timeout(2);
                                this.toasts.add_toast(t);
                            }
                        },
                    );
                }
            }
            list.append(&list_row);
        }

        if !pattern_pills.is_empty() && !captured.include.is_empty() {
            let include = captured.include;
            let patterns: Vec<String> = pattern_pills.iter().map(|(p, _)| p.clone()).collect();
            let pills: Vec<glib::WeakRef<gtk::Label>> =
                pattern_pills.into_iter().map(|(_, w)| w).collect();
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let unmatched = scripts::unmatched_exclude_patterns(&include, &patterns, 50_000);
                let _ = tx.send(unmatched);
            });
            glib::timeout_add_local(Duration::from_millis(20), move || match rx.try_recv() {
                Ok(unmatched) => {
                    for (pill_weak, is_unmatched) in pills.iter().zip(unmatched) {
                        if is_unmatched && let Some(pill) = pill_weak.upgrade() {
                            pill.add_css_class("script-path-tag-unmatched");
                            pill.set_tooltip_text(Some("No matches"));
                        }
                    }
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if pills.iter().any(|w| w.upgrade().is_some()) {
                        glib::ControlFlow::Continue
                    } else {
                        glib::ControlFlow::Break
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_inline_path_edit(
        self: &Rc<Self>,
        slot: &gtk::Box,
        label: &gtk::Label,
        initial_text: &str,
        paths: &Rc<RefCell<PathFilterState>>,
        list: &gtk::ListBox,
        idx: usize,
        is_exclude: bool,
        supports_excludes: bool,
    ) {
        if !label.is_visible() {
            return;
        }
        label.set_visible(false);
        let entry = gtk::Entry::new();
        entry.set_hexpand(true);
        entry.set_text(initial_text);
        slot.append(&entry);
        entry.grab_focus();
        entry.select_region(0, -1);

        let done = Rc::new(Cell::new(false));
        let cancel: Rc<dyn Fn(bool)> = {
            let done = done.clone();
            let slot_weak = slot.downgrade();
            let entry_weak = entry.downgrade();
            let label_weak = label.downgrade();
            Rc::new(move |restore_focus| {
                if done.replace(true) {
                    return;
                }
                let slot_weak = slot_weak.clone();
                let entry_weak = entry_weak.clone();
                let label_weak = label_weak.clone();
                glib::idle_add_local_once(move || {
                    let row_to_focus = if restore_focus {
                        slot_weak.upgrade().and_then(|slot| {
                            slot.ancestor(gtk::ListBoxRow::static_type())
                                .and_then(|w| w.downcast::<gtk::ListBoxRow>().ok())
                        })
                    } else {
                        None
                    };
                    if let (Some(slot), Some(entry)) = (slot_weak.upgrade(), entry_weak.upgrade())
                        && entry.parent().as_ref() == Some(slot.upcast_ref::<gtk::Widget>())
                    {
                        entry.select_region(0, 0);
                        slot.remove(&entry);
                    }
                    if let Some(label) = label_weak.upgrade() {
                        label.set_visible(true);
                    }
                    if let Some(row) = row_to_focus {
                        grab_keyboard_focus(&row);
                    }
                });
            })
        };

        {
            let outside_click = gtk::GestureClick::new();
            outside_click.set_propagation_phase(gtk::PropagationPhase::Capture);
            outside_click.set_button(0);
            let dialog_weak = self.dialog.downgrade();
            let entry_weak = entry.downgrade();
            let cancel = cancel.clone();
            outside_click.connect_pressed(move |_, _, x, y| {
                let (Some(dialog), Some(entry)) = (dialog_weak.upgrade(), entry_weak.upgrade())
                else {
                    return;
                };
                let entry_widget = entry.upcast_ref::<gtk::Widget>();
                let inside = dialog
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|picked| {
                        &picked == entry_widget || picked.is_ancestor(entry_widget)
                    });
                if !inside {
                    cancel(false);
                }
            });
            self.dialog.add_controller(outside_click.clone());
            let dialog_weak = self.dialog.downgrade();
            entry.connect_destroy(move |_| {
                if let Some(dialog) = dialog_weak.upgrade() {
                    dialog.remove_controller(&outside_click);
                }
            });
        }

        {
            let key_ctl = gtk::EventControllerKey::new();
            let cancel = cancel.clone();
            key_ctl.connect_key_pressed(move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    cancel(true);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            entry.add_controller(key_ctl);
        }

        {
            let focus_ctl = gtk::EventControllerFocus::new();
            let cancel = cancel.clone();
            focus_ctl.connect_leave(move |_| {
                cancel(false);
            });
            entry.add_controller(focus_ctl);
        }

        {
            let weak = Rc::downgrade(self);
            let paths = paths.clone();
            let list = list.clone();
            let done = done.clone();
            let cancel = cancel.clone();
            let flash_gen = Rc::new(Cell::new(0u64));
            entry.connect_activate(move |entry| {
                if done.get() {
                    return;
                }
                let Some(this) = weak.upgrade() else {
                    cancel(false);
                    return;
                };
                let text = entry.text();
                if text.trim().is_empty() {
                    cancel(true);
                    return;
                }
                let home = glib::home_dir();
                if is_exclude {
                    let Some(new_entry) = normalize_exclude_entry(text.as_str(), &home) else {
                        cancel(true);
                        return;
                    };
                    let outcome = {
                        let mut state = paths.borrow_mut();
                        if idx >= state.exclude.len() || state.exclude[idx] == new_entry {
                            Err(None)
                        } else if let Some(dup) = state
                            .exclude
                            .iter()
                            .enumerate()
                            .find(|&(i, e)| i != idx && e == &new_entry)
                            .map(|(i, _)| state.include.len() + i)
                        {
                            Err(Some(dup))
                        } else {
                            let new_path = Path::new(&new_entry);
                            state.include.retain(|p| p != new_path);
                            state.exclude[idx] = new_entry;
                            Ok(())
                        }
                    };
                    match outcome {
                        Ok(()) => {
                            done.set(true);
                            let weak = Rc::downgrade(&this);
                            let paths = paths.clone();
                            let list = list.clone();
                            glib::idle_add_local_once(move || {
                                if let Some(this) = weak.upgrade() {
                                    let target_row = paths.borrow().include.len() + idx;
                                    this.rebuild_paths_list(&paths, &list, true);
                                    this.paths_changed(&paths);
                                    focus_after_list_mutation(
                                        &list,
                                        target_row,
                                        PathRowColumn::Row,
                                    );
                                }
                            });
                        }
                        Err(Some(dup_row)) => {
                            cancel(true);
                            if let Some(row) = list.row_at_index(dup_row as i32) {
                                this.flash_duplicate_path_row(&row);
                            }
                        }
                        Err(None) => cancel(true),
                    }
                } else {
                    let base_dir = this.initial_folder();
                    let Some(resolved) = resolve_existing_path(text.as_str(), &base_dir, &home)
                    else {
                        entry.add_css_class("based-open-location-error");
                        let generation = flash_gen.get().wrapping_add(1);
                        flash_gen.set(generation);
                        let entry_weak = entry.downgrade();
                        let flash_ref = flash_gen.clone();
                        glib::timeout_add_local_once(Duration::from_secs(1), move || {
                            if flash_ref.get() == generation
                                && let Some(entry) = entry_weak.upgrade()
                            {
                                entry.remove_css_class("based-open-location-error");
                            }
                        });
                        return;
                    };
                    let outcome = {
                        let mut state = paths.borrow_mut();
                        if idx >= state.include.len() || state.include[idx] == resolved {
                            Err(None)
                        } else if let Some(dup) = state
                            .include
                            .iter()
                            .enumerate()
                            .find(|&(i, p)| i != idx && p == &resolved)
                            .map(|(i, _)| i)
                        {
                            Err(Some(dup))
                        } else {
                            let resolved_str = resolved.to_string_lossy();
                            state.exclude.retain(|e| e != resolved_str.as_ref());
                            state.include[idx] = resolved;
                            Ok(())
                        }
                    };
                    match outcome {
                        Ok(()) => {
                            done.set(true);
                            let weak = Rc::downgrade(&this);
                            let paths = paths.clone();
                            let list = list.clone();
                            glib::idle_add_local_once(move || {
                                if let Some(this) = weak.upgrade() {
                                    this.rebuild_paths_list(&paths, &list, supports_excludes);
                                    this.paths_changed(&paths);
                                    focus_after_list_mutation(&list, idx, PathRowColumn::Row);
                                }
                            });
                        }
                        Err(Some(dup_row)) => {
                            cancel(true);
                            if let Some(row) = list.row_at_index(dup_row as i32) {
                                this.flash_duplicate_path_row(&row);
                            }
                        }
                        Err(None) => cancel(true),
                    }
                }
            });
        }
    }

    fn attach_path_row_key_controller(
        self: &Rc<Self>,
        list_row: &gtk::ListBoxRow,
        list: &gtk::ListBox,
        label: &gtk::Label,
        toggle: Option<&gtk::Button>,
        remove: &gtk::Button,
        start_edit: Rc<dyn Fn()>,
    ) {
        let key_ctl = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        let row_weak = list_row.downgrade();
        let list_weak = list.downgrade();
        let label_weak = label.downgrade();
        let toggle_weak = toggle.map(glib::object::ObjectExt::downgrade);
        let remove_weak = remove.downgrade();
        key_ctl.connect_key_pressed(move |_, key, _, state| {
            if has_nav_modifier(state) {
                return glib::Propagation::Proceed;
            }
            let (Some(this), Some(list_row), Some(list), Some(label), Some(remove)) = (
                weak.upgrade(),
                row_weak.upgrade(),
                list_weak.upgrade(),
                label_weak.upgrade(),
                remove_weak.upgrade(),
            ) else {
                return glib::Propagation::Proceed;
            };
            // Do not intercept keys while an inline Entry is active in this row.
            if !label.is_visible() {
                return glib::Propagation::Proceed;
            }
            let toggle = toggle_weak.as_ref().and_then(|w| w.upgrade());
            let focus = list_row.root().and_then(|root| root.focus());
            let column = match focus {
                Some(ref w)
                    if w == remove.upcast_ref::<gtk::Widget>()
                        || w.is_ancestor(remove.upcast_ref::<gtk::Widget>()) =>
                {
                    PathRowColumn::Remove
                }
                Some(ref w)
                    if toggle.as_ref().is_some_and(|t| {
                        w == t.upcast_ref::<gtk::Widget>()
                            || w.is_ancestor(t.upcast_ref::<gtk::Widget>())
                    }) =>
                {
                    PathRowColumn::Toggle
                }
                _ => PathRowColumn::Row,
            };
            match key {
                gtk::gdk::Key::Left | gtk::gdk::Key::KP_Left => {
                    match column {
                        PathRowColumn::Remove => {
                            if let Some(toggle) = toggle {
                                grab_keyboard_focus(&toggle);
                            } else {
                                grab_keyboard_focus(&list_row);
                            }
                        }
                        PathRowColumn::Toggle => {
                            grab_keyboard_focus(&list_row);
                        }
                        PathRowColumn::Row => {
                            grab_keyboard_focus(&remove);
                        }
                    }
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Right | gtk::gdk::Key::KP_Right => {
                    match column {
                        PathRowColumn::Row => {
                            if let Some(toggle) = toggle {
                                grab_keyboard_focus(&toggle);
                            } else {
                                grab_keyboard_focus(&remove);
                            }
                        }
                        PathRowColumn::Toggle => {
                            grab_keyboard_focus(&remove);
                        }
                        PathRowColumn::Remove => {
                            grab_keyboard_focus(&list_row);
                        }
                    }
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Up | gtk::gdk::Key::KP_Up => {
                    let row_idx = list_row.index();
                    if row_idx > 0 {
                        focus_path_row(&list, row_idx - 1, column);
                        return glib::Propagation::Stop;
                    }
                    if let Some(container) =
                        list.parent().and_then(|p| p.downcast::<gtk::Box>().ok())
                        && this.navigate_from_field(&container, false)
                    {
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                }
                gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down => {
                    let row_idx = list_row.index();
                    if list.row_at_index(row_idx + 1).is_some() {
                        focus_path_row(&list, row_idx + 1, column);
                        return glib::Propagation::Stop;
                    }
                    if let Some(entry) = find_path_entry_for_list(&list) {
                        grab_entry_focus_without_selecting(&entry);
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                }
                gtk::gdk::Key::F2 => {
                    start_edit();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    if column == PathRowColumn::Row {
                        start_edit();
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gtk::gdk::Key::space => {
                    if column == PathRowColumn::Row {
                        if let Some(toggle) = toggle {
                            toggle.emit_clicked();
                        }
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                gtk::gdk::Key::Delete | gtk::gdk::Key::KP_Delete => {
                    remove.emit_clicked();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::BackSpace => {
                    if column == PathRowColumn::Row {
                        remove.emit_clicked();
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
                _ => glib::Propagation::Proceed,
            }
        });
        list_row.add_controller(key_ctl);
    }

    fn install_keyboard_navigation(self: &Rc<Self>) {
        let key_ctl = gtk::EventControllerKey::new();
        key_ctl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        key_ctl.connect_key_pressed(move |_, key, _, state| {
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let Some(focus) = this.toolbar.root().and_then(|root| root.focus()) else {
                return glib::Propagation::Proceed;
            };
            this.handle_navigation_key(&focus, key, state)
        });
        self.toolbar.add_controller(key_ctl);
    }

    fn handle_navigation_key(
        self: &Rc<Self>,
        focus: &gtk::Widget,
        key: gtk::gdk::Key,
        state: gtk::gdk::ModifierType,
    ) -> glib::Propagation {
        use gtk::gdk::{Key, ModifierType};

        if focus.ancestor(gtk::Popover::static_type()).is_some() {
            return glib::Propagation::Proceed;
        }

        if self.page_stack.visible_child_name().as_deref() == Some("commands") {
            let mods = state
                & (ModifierType::SHIFT_MASK
                    | ModifierType::CONTROL_MASK
                    | ModifierType::ALT_MASK
                    | ModifierType::SUPER_MASK);
            if mods == ModifierType::CONTROL_MASK
                && matches!(key, Key::s | Key::S)
                && let Some(page) = &self.commands_page
                && page.handle_ctrl_s()
            {
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }

        let mods = state
            & (ModifierType::SHIFT_MASK
                | ModifierType::CONTROL_MASK
                | ModifierType::ALT_MASK
                | ModifierType::SUPER_MASK);

        let is_tab = matches!(key, Key::Tab | Key::KP_Tab | Key::ISO_Left_Tab);
        let is_up = matches!(key, Key::Up | Key::KP_Up);
        let is_down = matches!(key, Key::Down | Key::KP_Down);
        let is_left = matches!(key, Key::Left | Key::KP_Left);
        let is_right = matches!(key, Key::Right | Key::KP_Right);
        let is_page_up = matches!(key, Key::Page_Up | Key::KP_Page_Up);
        let is_page_down = matches!(key, Key::Page_Down | Key::KP_Page_Down);

        let in_sidebar = is_same_or_descendant(focus, self.sidebar_scroll.upcast_ref());
        let in_orphan_bar = is_same_or_descendant(focus, self.orphan_bar.upcast_ref());

        if mods.contains(ModifierType::CONTROL_MASK)
            && !mods.intersects(ModifierType::ALT_MASK | ModifierType::SUPER_MASK)
        {
            if !mods.contains(ModifierType::SHIFT_MASK)
                && matches!(key, Key::s | Key::S)
                && self.handle_save_preset_shortcut()
            {
                return glib::Propagation::Stop;
            }
            if is_tab {
                let backward = key == Key::ISO_Left_Tab || mods.contains(ModifierType::SHIFT_MASK);
                self.switch_script_by(if backward { -1 } else { 1 }, in_sidebar);
                return glib::Propagation::Stop;
            }
            if !mods.contains(ModifierType::SHIFT_MASK) && (is_page_up || is_page_down) {
                self.switch_script_by(if is_page_up { -1 } else { 1 }, in_sidebar);
                return glib::Propagation::Stop;
            }
            if !mods.contains(ModifierType::SHIFT_MASK) && (is_up || is_down) {
                let scroller = if in_sidebar || in_orphan_bar {
                    &self.sidebar_scroll
                } else {
                    &self.form_scroll
                };
                let scroll_type = if is_down {
                    gtk::ScrollType::StepForward
                } else {
                    gtk::ScrollType::StepBackward
                };
                let _ = scroller.emit_by_name::<bool>("scroll-child", &[&scroll_type, &false]);
                return glib::Propagation::Stop;
            }
        }

        if mods.intersects(
            ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK,
        ) {
            return glib::Propagation::Proceed;
        }

        if crate::ui::is_context_menu_key(key, state)
            && in_sidebar
            && self.open_script_context_menu_for_focus(focus)
        {
            return glib::Propagation::Stop;
        }

        if is_tab {
            if let Some(window) = self
                .toolbar
                .root()
                .and_then(|root| root.downcast::<gtk::Window>().ok())
            {
                window.set_focus_visible(true);
            }
            return glib::Propagation::Proceed;
        }

        if mods.contains(ModifierType::SHIFT_MASK) || !(is_up || is_down || is_left || is_right) {
            return glib::Propagation::Proceed;
        }

        if in_orphan_bar {
            if is_up
                && let Some(row) = self
                    .sidebar_list
                    .selected_row()
                    .or_else(|| self.sidebar_list.row_at_index(0))
            {
                grab_keyboard_focus(&row);
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }

        if in_sidebar {
            return glib::Propagation::Proceed;
        }

        let in_form = is_same_or_descendant(focus, self.form_box.upcast_ref())
            || is_same_or_descendant(focus, self.form_header.upcast_ref());
        let in_footer = is_same_or_descendant(focus, self.footer.upcast_ref());
        if !in_form && !in_footer {
            return glib::Propagation::Proceed;
        }

        // Let Paths fields handle their own internal row/column traversal,
        // inline editing, and Left/Right wraparound.
        if in_form && self.is_inside_paths_field(focus) {
            return glib::Propagation::Proceed;
        }

        let rows = self.collect_form_rows();
        let Some((row_idx, col_idx)) = rows.iter().enumerate().find_map(|(r, row)| {
            row.iter()
                .position(|w| is_same_or_descendant(focus, w))
                .map(|c| (r, c))
        }) else {
            return glib::Propagation::Proceed;
        };

        if is_up || is_down {
            if let Some(view) = focus.downcast_ref::<gtk::TextView>() {
                let buf = view.buffer();
                if buf.has_selection() {
                    return glib::Propagation::Proceed;
                }
                let mut probe = buf.iter_at_mark(&buf.get_insert());
                let at_boundary = if is_down {
                    view.forward_display_line_end(&mut probe);
                    probe.is_end()
                } else {
                    view.backward_display_line_start(&mut probe);
                    probe.is_start()
                };
                if !at_boundary {
                    return glib::Propagation::Proceed;
                }
            }
            if is_down {
                if row_idx + 1 < rows.len() {
                    self.focus_form_row(&rows[row_idx + 1], true);
                } else if col_idx + 1 < rows[row_idx].len() {
                    focus_widget(&rows[row_idx][col_idx + 1]);
                } else if let Some(first_row) = rows.first() {
                    self.focus_form_row(first_row, true);
                }
            } else if row_idx > 0 {
                self.focus_form_row(&rows[row_idx - 1], false);
            } else if col_idx > 0 {
                focus_widget(&rows[row_idx][col_idx - 1]);
            } else if let Some(last_row) = rows.last() {
                self.focus_form_row(last_row, false);
            }
            return glib::Propagation::Stop;
        }

        if is_left || is_right {
            let row = &rows[row_idx];
            if row.len() <= 1 {
                return glib::Propagation::Proceed;
            }
            let current = &row[col_idx];
            if let Some(entry) = current.downcast_ref::<gtk::Entry>() {
                if is_left {
                    if entry.selection_bounds().is_some() || entry.position() > 0 {
                        return glib::Propagation::Proceed;
                    }
                } else {
                    let len = entry.text().chars().count() as i32;
                    if entry.selection_bounds().is_some() || entry.position() < len {
                        return glib::Propagation::Proceed;
                    }
                }
            }
            let next_col = if is_left {
                (col_idx + row.len() - 1) % row.len()
            } else {
                (col_idx + 1) % row.len()
            };
            let target = &row[next_col];
            if let Some(entry) = target.downcast_ref::<gtk::Entry>() {
                grab_entry_focus_without_selecting(entry);
                entry.set_position(if is_left { -1 } else { 0 });
            } else {
                focus_widget(target);
            }
            return glib::Propagation::Stop;
        }

        glib::Propagation::Proceed
    }

    fn switch_script_by(self: &Rc<Self>, delta: isize, keep_sidebar_focus: bool) {
        let count = self.scripts.borrow().len();
        if count <= 1 {
            return;
        }
        let current = self.selected_index.get().unwrap_or(0);
        let next = (current as isize + delta).rem_euclid(count as isize) as usize;
        if let Some(row) = self.sidebar_list.row_at_index(next as i32) {
            self.sidebar_list.select_row(Some(&row));
            if keep_sidebar_focus {
                grab_keyboard_focus(&row);
            } else {
                let rows = self.collect_form_rows();
                if let Some(first_row) = rows.first() {
                    self.focus_form_row(first_row, true);
                } else {
                    grab_keyboard_focus(&row);
                }
            }
        }
    }

    fn is_inside_paths_field(&self, focus: &gtk::Widget) -> bool {
        self.controls.borrow().iter().any(|control| {
            matches!(control.widget, FieldWidget::Paths(_))
                && is_same_or_descendant(focus, control.container.upcast_ref())
        })
    }

    fn collect_form_rows(&self) -> Vec<Vec<gtk::Widget>> {
        let mut rows: Vec<Vec<gtk::Widget>> = Vec::new();
        let controls = self.controls.borrow();
        let field_containers: Vec<gtk::Widget> = controls
            .iter()
            .map(|c| c.container.clone().upcast())
            .collect();

        // Collect interactive header/empty/error controls inside form_header
        // and form_box that live outside the field containers (such as Presets
        // and Copy path).
        Self::collect_non_field_form_rows(&self.form_header, &field_containers, &mut rows);
        Self::collect_non_field_form_rows(&self.form_box, &field_containers, &mut rows);

        // Append each visible, sensitive field control in form order.
        for control in controls.iter() {
            if !control.container.is_visible() || !control.container.is_sensitive() {
                continue;
            }
            // Skip controls inside a hidden parent section.
            if let Some(parent) = control.container.parent()
                && !parent.is_visible()
            {
                continue;
            }
            match &control.widget {
                FieldWidget::PathEntry(entry) => {
                    let mut row_widgets = Vec::new();
                    if let Some(parent) = entry.parent() {
                        let mut child = parent.first_child();
                        while let Some(w) = child {
                            if w.is_visible() && w.is_sensitive() && w.is_focusable() {
                                row_widgets.push(w.clone());
                            }
                            child = w.next_sibling();
                        }
                    }
                    if row_widgets.is_empty() {
                        row_widgets.push(entry.clone().upcast());
                    }
                    rows.push(row_widgets);
                }
                FieldWidget::Paths(_) => {
                    rows.push(vec![control.container.clone().upcast()]);
                }
                FieldWidget::Text(entry) => rows.push(vec![entry.clone().upcast()]),
                FieldWidget::Int(spin) => rows.push(vec![spin.clone().upcast()]),
                FieldWidget::Bool(check) => rows.push(vec![check.clone().upcast()]),
                FieldWidget::Choice { dropdown, .. } => rows.push(vec![dropdown.clone().upcast()]),
                FieldWidget::Slider { scale, .. } => rows.push(vec![scale.clone().upcast()]),
                FieldWidget::Multiline(_) | FieldWidget::List(_) => {
                    if let Some(view) = Self::find_text_view(&control.container) {
                        rows.push(vec![view.upcast()]);
                    }
                }
            }
        }

        // Footer row: visible and sensitive footer controls left-to-right.
        let mut footer_row: Vec<gtk::Widget> = Vec::new();
        for widget in [
            self.sandbox_dropdown.clone().upcast::<gtk::Widget>(),
            self.writable_dir_button.clone().upcast::<gtk::Widget>(),
            self.run_button.clone().upcast::<gtk::Widget>(),
        ] {
            if widget.is_visible() && widget.is_sensitive() {
                footer_row.push(widget);
            }
        }
        if !footer_row.is_empty() {
            rows.push(footer_row);
        }
        rows
    }

    fn collect_non_field_form_rows(
        root: &impl IsA<gtk::Widget>,
        field_containers: &[gtk::Widget],
        rows: &mut Vec<Vec<gtk::Widget>>,
    ) {
        let mut child = root.first_child();
        while let Some(widget) = child {
            if widget.is_visible()
                && widget.is_sensitive()
                && !widget.is::<gtk::Popover>()
                && !field_containers.contains(&widget)
            {
                if widget.is::<gtk::Button>() || widget.is::<gtk::MenuButton>() {
                    rows.push(vec![widget.clone()]);
                } else {
                    Self::collect_non_field_form_rows(&widget, field_containers, rows);
                }
            }
            child = widget.next_sibling();
        }
    }

    fn find_text_view(widget: &impl IsA<gtk::Widget>) -> Option<gtk::TextView> {
        if let Ok(view) = widget
            .clone()
            .upcast::<gtk::Widget>()
            .downcast::<gtk::TextView>()
        {
            return Some(view);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(view) = Self::find_text_view(&current) {
                return Some(view);
            }
            child = current.next_sibling();
        }
        None
    }

    fn focus_form_row(&self, row: &[gtk::Widget], from_above: bool) -> bool {
        let Some(target) = (if from_above { row.first() } else { row.last() }) else {
            return false;
        };
        if row.len() == 1
            && let Some(container) = target.downcast_ref::<gtk::Box>()
            && self
                .controls
                .borrow()
                .iter()
                .any(|c| matches!(c.widget, FieldWidget::Paths(_)) && c.container == *container)
            && let Some(list) = find_paths_list(container)
        {
            if from_above && focus_path_row(&list, 0, PathRowColumn::Row) {
                return true;
            }
            if let Some(entry) = find_path_entry_for_list(&list) {
                return grab_entry_focus_without_selecting(&entry);
            }
        }
        focus_widget(target)
    }

    fn navigate_from_field(&self, container: &gtk::Box, forward: bool) -> bool {
        let rows = self.collect_form_rows();
        let Some(row_idx) = rows.iter().position(|row| {
            row.iter()
                .any(|w| is_same_or_descendant(w, container.upcast_ref()))
        }) else {
            return false;
        };
        let next_idx = if forward {
            (row_idx + 1) % rows.len()
        } else {
            (row_idx + rows.len() - 1) % rows.len()
        };
        self.focus_form_row(&rows[next_idx], forward)
    }

    fn initial_folder(&self) -> PathBuf {
        self.current_dir
            .clone()
            .or_else(|| self.sidebar_root.clone())
            .unwrap_or_else(glib::home_dir)
    }

    fn chooser_context_folders(&self) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        if let Some(ref root) = self.sidebar_root {
            out.push(("Sidebar Folder".to_string(), root.clone()));
        }
        if let Some(ref dir) = self.current_dir {
            out.push(("Current Document".to_string(), dir.clone()));
        }
        out
    }

    fn pick_single_path(&self, entry: &gtk::Entry, is_dir: bool) {
        let entry = entry.clone();
        if is_dir {
            let request =
                crate::ui::file_chooser_dialog::ChooserRequest::select_folder("Select Folder")
                    .initial_folder(Some(self.initial_folder()))
                    .context_folders(self.chooser_context_folders());
            crate::ui::file_chooser_dialog::choose_folder(&self.dialog, request, move |result| {
                if let Some(path) = result {
                    entry.set_text(&path.display().to_string());
                }
            });
        } else {
            let request = crate::ui::file_chooser_dialog::ChooserRequest::open_file("Select File")
                .initial_folder(Some(self.initial_folder()))
                .context_folders(self.chooser_context_folders());
            crate::ui::file_chooser_dialog::choose_file(&self.dialog, request, move |result| {
                if let Some(path) = result {
                    entry.set_text(&path.display().to_string());
                }
            });
        }
    }

    fn pick_multiple_files(
        self: &Rc<Self>,
        paths: Rc<RefCell<PathFilterState>>,
        list: gtk::ListBox,
        exclude_mode: bool,
        supports_excludes: bool,
    ) {
        let title = if exclude_mode {
            "Exclude Files"
        } else {
            "Add Files"
        };
        let request = crate::ui::file_chooser_dialog::ChooserRequest::open_multiple(title)
            .initial_folder(Some(self.initial_folder()))
            .context_folders(self.chooser_context_folders());
        let weak = Rc::downgrade(self);
        crate::ui::file_chooser_dialog::choose_files(&self.dialog, request, move |result| {
            let (Some(this), Some(selected)) = (weak.upgrade(), result) else {
                return;
            };
            for path in selected {
                if exclude_mode {
                    let canonical = path.canonicalize().unwrap_or(path);
                    this.append_exclude_entry(
                        &paths,
                        &list,
                        canonical.to_string_lossy().into_owned(),
                    );
                } else {
                    this.append_path(&paths, &list, path, supports_excludes);
                }
            }
        });
    }

    fn pick_folder_into_list(
        self: &Rc<Self>,
        paths: Rc<RefCell<PathFilterState>>,
        list: gtk::ListBox,
        exclude_mode: bool,
        supports_excludes: bool,
    ) {
        let title = if exclude_mode {
            "Exclude Folder"
        } else {
            "Add Folder"
        };
        let request = crate::ui::file_chooser_dialog::ChooserRequest::select_folder(title)
            .initial_folder(Some(self.initial_folder()))
            .context_folders(self.chooser_context_folders());
        let weak = Rc::downgrade(self);
        crate::ui::file_chooser_dialog::choose_folder(&self.dialog, request, move |result| {
            if let (Some(this), Some(path)) = (weak.upgrade(), result) {
                if exclude_mode {
                    let canonical = path.canonicalize().unwrap_or(path);
                    this.append_exclude_entry(
                        &paths,
                        &list,
                        canonical.to_string_lossy().into_owned(),
                    );
                } else {
                    this.append_path(&paths, &list, path, supports_excludes);
                }
            }
        });
    }

    fn browse_for_script(self: &Rc<Self>) {
        let start = if scripts::scripts_directory().is_dir() {
            scripts::scripts_directory()
        } else {
            self.initial_folder()
        };
        let request = crate::ui::file_chooser_dialog::ChooserRequest::open_file("Choose Script")
            .initial_folder(Some(start))
            .context_folders(self.chooser_context_folders());
        let weak = Rc::downgrade(self);
        crate::ui::file_chooser_dialog::choose_file(&self.dialog, request, move |result| {
            let (Some(this), Some(path)) = (weak.upgrade(), result) else {
                return;
            };
            this.capture_current_script_state();
            let inspected = scripts::inspect_script(&path);
            let idx = {
                let mut scripts = this.scripts.borrow_mut();
                if let Some(pos) = scripts.iter().position(|s| s.path == inspected.path) {
                    scripts[pos] = inspected;
                    pos
                } else {
                    scripts.push(inspected);
                    scripts.len() - 1
                }
            };
            this.rebuild_sidebar(Some(idx));
        });
    }

    fn effective_writable_dir(&self) -> Option<PathBuf> {
        self.writable_dir_override.borrow().clone()
    }

    fn refresh_writable_dir_button(&self) {
        let home = glib::home_dir();
        match self.effective_writable_dir() {
            Some(dir) => {
                self.writable_dir_button
                    .set_label(&display_path(&dir, &home));
            }
            None => {
                self.writable_dir_button.set_label("Choose folder…");
            }
        }
        self.refresh_writable_dir_tooltip();
        self.refresh_presets_button_label();
    }

    fn refresh_writable_dir_tooltip(&self) {
        if self.writable_dir_popover.is_visible() {
            self.writable_dir_button.set_tooltip_text(None);
        } else {
            match self.effective_writable_dir() {
                Some(dir) => {
                    self.writable_dir_button
                        .set_tooltip_text(Some(&dir.display().to_string()));
                }
                None => {
                    self.writable_dir_button
                        .set_tooltip_text(Some("Choose a folder scripts are allowed to write to"));
                }
            }
        }
    }

    fn set_writable_dir(&self, path: PathBuf) {
        *self.writable_dir_override.borrow_mut() = Some(path.clone());
        self.saved_state.borrow_mut().writable_dir = Some(path);
        self.flush_state();
        self.writable_dir_button.remove_css_class("error");
        self.refresh_writable_dir_button();
        self.refresh_sandbox_needs_write();
    }

    fn open_writable_dir_popover(self: &Rc<Self>) {
        if self.writable_dir_popover.is_visible() {
            self.writable_dir_popover.popdown();
            return;
        }
        let current = self.effective_writable_dir();
        let base_dir = current.clone().unwrap_or_else(|| self.initial_folder());
        let home = glib::home_dir();

        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_margin_top(6);
        content.set_margin_bottom(6);
        content.set_margin_start(6);
        content.set_margin_end(6);

        let location_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let path_entry = gtk::Entry::new();
        path_entry.set_placeholder_text(Some("Enter a path"));
        path_entry.set_width_chars(26);
        path_entry.set_hexpand(true);
        {
            let weak = Rc::downgrade(self);
            let flash_gen = Rc::new(Cell::new(0u64));
            path_entry.connect_activate(move |entry| {
                let Some(this) = weak.upgrade() else {
                    return;
                };
                let text = entry.text();
                if text.trim().is_empty() {
                    return;
                }
                let home = glib::home_dir();
                if let Some(target) =
                    explorer::resolve_folder_input(text.as_str(), &base_dir, &home)
                {
                    this.writable_dir_popover.popdown();
                    this.set_writable_dir(target);
                } else {
                    flash_entry_error(entry, &flash_gen);
                }
            });
        }

        let browse_btn = gtk::Button::with_label("Browse…");
        browse_btn.add_css_class("flat");
        browse_btn.add_css_class("explorer-other-folder-button");
        browse_btn.add_css_class("based-browse-button");
        {
            let weak = Rc::downgrade(self);
            browse_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.writable_dir_popover.popdown();
                    this.choose_writable_dir();
                }
            });
        }
        location_row.append(&path_entry);
        location_row.append(&browse_btn);
        content.append(&location_row);

        let recent_dirs: Vec<PathBuf> = RecentDocuments::default_folders()
            .pruned_directories()
            .into_iter()
            .filter(|dir| current.as_ref() != Some(dir))
            .collect();
        if !recent_dirs.is_empty() {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let recent_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
            for dir in recent_dirs {
                let open_btn = gtk::Button::new();
                open_btn.add_css_class("flat");
                open_btn.set_halign(gtk::Align::Fill);
                open_btn.set_hexpand(true);

                let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
                labels.set_hexpand(true);

                let name = explorer::folder_display_name(&dir);
                let name_label = gtk::Label::new(Some(&name));
                name_label.set_xalign(0.0);
                name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                name_label.set_max_width_chars(38);
                let attrs = gtk::pango::AttrList::new();
                attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
                name_label.set_attributes(Some(&attrs));
                labels.append(&name_label);

                if let Some(parent) = dir.parent() {
                    let mut parent_text = display_path(parent, &home);
                    if !parent_text.ends_with('/') {
                        parent_text.push('/');
                    }
                    let parent_label = gtk::Label::new(Some(&parent_text));
                    parent_label.set_xalign(0.0);
                    parent_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                    parent_label.set_max_width_chars(44);
                    parent_label.add_css_class("caption");
                    parent_label.add_css_class("dim-label");
                    labels.append(&parent_label);
                }

                open_btn.set_child(Some(&labels));
                let weak = Rc::downgrade(self);
                let target = dir.clone();
                open_btn.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.writable_dir_popover.popdown();
                        this.set_writable_dir(target.clone());
                    }
                });
                recent_list.append(&open_btn);
            }
            if recent_list.first_child().is_some() {
                let scroller = gtk::ScrolledWindow::new();
                scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
                scroller.set_propagate_natural_height(true);
                scroller.set_max_content_height(240);
                scroller.set_child(Some(&recent_list));
                content.append(&scroller);
            }
        }

        self.writable_dir_popover.set_child(Some(&content));
        self.writable_dir_popover.popup();
        let entry_weak = path_entry.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(entry) = entry_weak.upgrade() {
                crate::ui::focus_popover_menu_item(&entry);
            }
        });
    }

    fn choose_writable_dir(self: &Rc<Self>) {
        let current = self
            .effective_writable_dir()
            .unwrap_or_else(|| self.initial_folder());
        let request = crate::ui::file_chooser_dialog::ChooserRequest::select_folder(
            "Allow Writing to Folder",
        )
        .initial_folder(Some(current))
        .context_folders(self.chooser_context_folders());
        let weak = Rc::downgrade(self);
        crate::ui::file_chooser_dialog::choose_folder(&self.dialog, request, move |result| {
            if let (Some(this), Some(path)) = (weak.upgrade(), result) {
                this.set_writable_dir(path);
            }
        });
    }

    fn set_sandbox_needs_write(&self, dropdown_needed: bool, folder_needed: bool) {
        fn set_class(widget: &gtk::Widget, needed: bool) {
            if needed {
                if !widget.has_css_class(SANDBOX_NEEDS_WRITE_CLASS) {
                    widget.add_css_class(SANDBOX_NEEDS_WRITE_CLASS);
                }
            } else if widget.has_css_class(SANDBOX_NEEDS_WRITE_CLASS) {
                widget.remove_css_class(SANDBOX_NEEDS_WRITE_CLASS);
            }
        }
        set_class(self.sandbox_dropdown.upcast_ref(), dropdown_needed);
        set_class(self.writable_dir_button.upcast_ref(), folder_needed);
    }

    /// `(dropdown, writable-folder button)` yellow-outline state for a form:
    /// the selector when Read-Only denies a filled writable folder, the
    /// folder button when the destination is outside the allowed folder.
    fn sandbox_warning_state(
        &self,
        metadata: &ScriptMetadata,
        form: &FormEvaluation,
    ) -> (bool, bool) {
        let selected = self.sandbox_dropdown.selected();
        let dropdown = sandbox_needs_write_warning(self.bwrap_ok, selected, metadata, form);
        let folder = self.bwrap_ok
            && selected == SANDBOX_WRITABLE
            && self.effective_writable_dir().is_some_and(|dir| {
                dir.is_dir()
                    && writable_dest_outside_allowed(
                        metadata,
                        form,
                        &dir,
                        &self.initial_folder(),
                        &glib::home_dir(),
                    )
            });
        (dropdown, folder)
    }

    /// Recompute the yellow sandbox outlines from the current script and form.
    /// Called when the sandbox selection or allowed folder changes;
    /// `update_run_sensitivity` covers form edits through the main path.
    fn refresh_sandbox_needs_write(&self) {
        let (dropdown, folder) = if self.showing_orphan_preset.borrow().is_some() {
            (false, false)
        } else {
            self.selected_script()
                .and_then(|script| {
                    script.metadata.as_ref().ok().map(|metadata| {
                        let form = self.evaluate_form(metadata);
                        self.sandbox_warning_state(metadata, &form)
                    })
                })
                .unwrap_or((false, false))
        };
        self.set_sandbox_needs_write(dropdown, folder);
    }

    fn selected_sandbox_default(&self) -> SandboxDefault {
        match self.sandbox_dropdown.selected() {
            SANDBOX_RO => SandboxDefault::ReadOnly,
            SANDBOX_WRITABLE => SandboxDefault::WritableDir,
            _ => SandboxDefault::None,
        }
    }

    fn capture_current_script_params(&self, for_preset: bool) -> Option<(PathBuf, ScriptParams)> {
        let script = self.selected_script()?;
        let Ok(meta) = &script.metadata else {
            return None;
        };
        let key = script_state::canonical_script_key(&script.path);
        let mut params = ScriptParams::default();

        let effective_sandbox = if self.bwrap_ok {
            let selected = self.selected_sandbox_default();
            if selected != meta.sandbox {
                params.sandbox = Some(selected);
            }
            selected
        } else {
            let prev = self
                .saved_state
                .borrow()
                .scripts
                .get(&key)
                .and_then(|p| p.sandbox);
            params.sandbox = prev;
            prev.unwrap_or(meta.sandbox)
        };

        if effective_sandbox == SandboxDefault::WritableDir
            && let Some(ref dir) = *self.writable_dir_override.borrow()
        {
            params.writable_dir = Some(dir.clone());
        }

        for control in self.controls.borrow().iter() {
            if !control.is_default()
                || (for_preset
                    && matches!(
                        control.spec.field_type,
                        FieldType::Choice | FieldType::Slider
                    ))
            {
                params
                    .fields
                    .insert(control.spec.id.clone(), control.raw_saved_value());
            }
        }

        Some((key, params))
    }

    fn capture_current_script_state(&self) {
        if self.showing_orphan_preset.borrow().is_some() {
            return;
        }
        if let Some((key, mut params)) = self.capture_current_script_params(false) {
            // Only keep a per-script writable folder in the draft when it
            // differs from the global default (e.g., from a loaded preset).
            if params.writable_dir == self.saved_state.borrow().writable_dir {
                params.writable_dir = None;
            }
            self.saved_state.borrow_mut().set_script_params(key, params);
        }
    }

    fn flush_state(&self) {
        self.state_store.save(&self.saved_state.borrow());
    }

    fn commit_preset_state(&self, state: ScriptDialogState) -> bool {
        if let Err(err) = self.state_store.try_save(&state) {
            self.toasts.add_toast(toast::new(
                ToastKind::Error,
                &format!("Could not save preset changes: {err}"),
            ));
            return false;
        }
        *self.saved_state.borrow_mut() = state;
        true
    }

    fn has_non_default_state(&self) -> bool {
        let Some(script) = self.selected_script() else {
            return false;
        };
        let Ok(meta) = &script.metadata else {
            return false;
        };
        if self.bwrap_ok && self.selected_sandbox_default() != meta.sandbox {
            return true;
        }
        self.controls.borrow().iter().any(|c| !c.is_default())
    }

    /// True when the current form controls, sandbox mode, and writable folder
    /// match `saved` (treating omitted fields in `saved` as their defaults).
    fn matches_preset_params(&self, meta: &ScriptMetadata, saved: &ScriptParams) -> bool {
        let effective_sandbox = if self.bwrap_ok {
            let selected = self.selected_sandbox_default();
            if selected != saved.sandbox.unwrap_or(meta.sandbox) {
                return false;
            }
            selected
        } else {
            saved.sandbox.unwrap_or(meta.sandbox)
        };

        if effective_sandbox == SandboxDefault::WritableDir {
            let state = self.saved_state.borrow();
            let expected_dir = saved.writable_dir.as_ref().or(state.writable_dir.as_ref());
            if self.writable_dir_override.borrow().as_ref() != expected_dir {
                return false;
            }
        }

        for control in self.controls.borrow().iter() {
            match saved.fields.get(&control.spec.id) {
                Some(saved_val) => {
                    if control.raw_saved_value() != *saved_val {
                        return false;
                    }
                }
                None => {
                    if !control.is_default() {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Return `(name, dirty)` for the currently loaded preset, if any.
    fn active_preset_status(&self) -> Option<(String, bool)> {
        let script = self.selected_script()?;
        let Ok(meta) = &script.metadata else {
            return None;
        };
        let key = script_state::canonical_script_key(&script.path);
        let (name, saved) = {
            let state = self.saved_state.borrow();
            let name = state.active_preset(&key)?.to_string();
            let saved = state.presets_for(&key)?.get(&name)?.clone();
            (name, saved)
        };
        let dirty = !self.matches_preset_params(meta, &saved);
        Some((name, dirty))
    }

    fn refresh_presets_button_label(&self) {
        let Some(ref btn) = *self.presets_button.borrow() else {
            return;
        };
        let label = match self.active_preset_status() {
            Some((name, dirty)) => {
                let short = truncate_preset_label(&name, 24);
                if dirty { format!("• {short}") } else { short }
            }
            None => "Presets".to_string(),
        };
        if btn.label().as_deref() != Some(label.as_str()) {
            btn.set_label(&label);
        }
    }

    fn handle_save_preset_shortcut(self: &Rc<Self>) -> bool {
        if self.running_cancel.borrow().is_some() {
            return false;
        }
        let Some(btn) = self.presets_button.borrow().clone() else {
            return false;
        };
        if !btn.is_sensitive() {
            return false;
        }
        match self.active_preset_status() {
            Some((name, true)) => {
                self.save_preset_from_current(&name);
                true
            }
            Some((_, false)) => true,
            None => {
                btn.popup();
                true
            }
        }
    }

    fn populate_presets_popover(self: &Rc<Self>, popover: &gtk::Popover) {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 6);
        container.set_margin_top(6);
        container.set_margin_bottom(6);
        container.set_margin_start(6);
        container.set_margin_end(6);

        // Saved presets for the currently selected script.
        let captured = self.capture_current_script_params(true);
        let presets: Vec<(String, ScriptParams)> = captured
            .as_ref()
            .and_then(|(key, _)| {
                self.saved_state
                    .borrow()
                    .presets_for(key)
                    .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            })
            .unwrap_or_default();

        let active_status = self.active_preset_status();
        let active_name = active_status.as_ref().map(|(name, _)| name.clone());

        // Inline save / save-as row: [ Preset name… ] [ 💾 ]
        let save_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let name_entry = gtk::Entry::new();
        name_entry.set_placeholder_text(Some("Preset name…"));
        name_entry.set_width_chars(18);
        name_entry.set_max_length(script_state::MAX_PRESET_NAME_CHARS as i32);
        name_entry.set_hexpand(true);

        let save_btn = gtk::Button::from_icon_name("document-save-symbolic");
        save_btn.add_css_class("flat");
        save_btn.set_valign(gtk::Align::Center);

        let matching_presets: std::collections::HashSet<String> = self
            .selected_script()
            .and_then(|s| s.metadata.ok())
            .map(|meta| {
                presets
                    .iter()
                    .filter(|(_, saved)| self.matches_preset_params(&meta, saved))
                    .map(|(n, _)| n.clone())
                    .collect()
            })
            .unwrap_or_default();
        let can_save = move |raw: &str| -> bool {
            let trimmed = raw.trim();
            !trimmed.is_empty() && !matching_presets.contains(trimmed)
        };

        if let Some(ref prefill) = active_name {
            name_entry.set_text(prefill);
            save_btn.set_sensitive(can_save(prefill));
        } else {
            save_btn.set_sensitive(false);
        }

        {
            let save_ref = save_btn.clone();
            name_entry.connect_changed(move |entry| {
                save_ref.set_sensitive(can_save(entry.text().as_str()));
            });
        }
        {
            let weak = Rc::downgrade(self);
            let entry_ref = name_entry.clone();
            let pop_ref = popover.downgrade();
            save_btn.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade()
                    && this.save_preset_from_current(entry_ref.text().as_str())
                    && let Some(pop) = pop_ref.upgrade()
                {
                    pop.popdown();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let save_ref = save_btn.clone();
            let pop_ref = popover.downgrade();
            name_entry.connect_activate(move |entry| {
                if !save_ref.is_sensitive() {
                    return;
                }
                if let Some(this) = weak.upgrade()
                    && this.save_preset_from_current(entry.text().as_str())
                    && let Some(pop) = pop_ref.upgrade()
                {
                    pop.popdown();
                }
            });
        }

        save_row.append(&name_entry);
        save_row.append(&save_btn);
        container.append(&save_row);

        if !presets.is_empty() {
            container.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let preset_count = presets.len();
            let list_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let armed: Rc<RefCell<Option<(String, gtk::Button)>>> = Rc::new(RefCell::new(None));

            for (name, _) in presets {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);

                let label = gtk::Label::new(None);
                if active_name.as_deref() == Some(name.as_str()) {
                    label.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(&name)));
                } else {
                    label.set_text(&name);
                }
                label.set_xalign(0.0);
                label.set_hexpand(true);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);

                let load_btn = gtk::Button::new();
                load_btn.add_css_class("flat");
                load_btn.set_hexpand(true);
                load_btn.set_child(Some(&label));
                {
                    let weak = Rc::downgrade(self);
                    let pop_ref = popover.downgrade();
                    let preset_name = name.clone();
                    load_btn.connect_clicked(move |_| {
                        if let Some(pop) = pop_ref.upgrade() {
                            pop.popdown();
                        }
                        if let Some(this) = weak.upgrade() {
                            this.apply_preset(&preset_name);
                        }
                    });
                }

                let is_pinned = captured
                    .as_ref()
                    .is_some_and(|(key, _)| self.saved_state.borrow().is_pinned(key, &name));
                let pin_btn = gtk::Button::from_icon_name("view-pin-symbolic");
                pin_btn.add_css_class("flat");
                pin_btn.set_valign(gtk::Align::Center);
                if is_pinned {
                    pin_btn.add_css_class("accent");
                } else {
                    pin_btn.add_css_class("dim-label");
                }
                {
                    let weak = Rc::downgrade(self);
                    let pop_ref = popover.downgrade();
                    let preset_name = name.clone();
                    pin_btn.connect_clicked(move |_| {
                        if let Some(this) = weak.upgrade() {
                            this.toggle_preset_pin(&preset_name);
                            if let Some(pop) = pop_ref.upgrade() {
                                this.populate_presets_popover(&pop);
                            }
                        }
                    });
                }

                let delete_btn = gtk::Button::from_icon_name("user-trash-symbolic");
                delete_btn.add_css_class("flat");
                delete_btn.set_valign(gtk::Align::Center);
                {
                    let weak = Rc::downgrade(self);
                    let pop_ref = popover.downgrade();
                    let preset_name = name.clone();
                    let armed = armed.clone();
                    delete_btn.connect_clicked(move |btn| {
                        let is_armed = armed
                            .borrow()
                            .as_ref()
                            .is_some_and(|(armed_name, _)| armed_name == &preset_name);
                        if is_armed {
                            armed.borrow_mut().take();
                            if let Some(this) = weak.upgrade() {
                                this.delete_preset(&preset_name);
                                if let Some(pop) = pop_ref.upgrade() {
                                    this.populate_presets_popover(&pop);
                                }
                            }
                        } else {
                            if let Some((_, previous)) = armed.borrow_mut().take() {
                                previous.remove_css_class("error");
                            }
                            btn.add_css_class("error");
                            *armed.borrow_mut() = Some((preset_name.clone(), btn.clone()));
                        }
                    });
                }

                row.append(&load_btn);
                row.append(&pin_btn);
                row.append(&delete_btn);
                list_box.append(&row);
            }

            if preset_count > 6 {
                let scroll = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .propagate_natural_height(true)
                    .max_content_height(240)
                    .child(&list_box)
                    .build();
                container.append(&scroll);
            } else {
                container.append(&list_box);
            }
        }

        // Bottom row: Reset to Defaults.
        container.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let reset_label = gtk::Label::new(Some("Reset to Defaults"));
        reset_label.set_xalign(0.0);
        let reset_btn = gtk::Button::new();
        reset_btn.add_css_class("flat");
        reset_btn.set_hexpand(true);
        reset_btn.set_child(Some(&reset_label));
        reset_btn.set_sensitive(self.has_non_default_state() || active_name.is_some());
        {
            let weak = Rc::downgrade(self);
            let pop_ref = popover.downgrade();
            reset_btn.connect_clicked(move |_| {
                if let Some(pop) = pop_ref.upgrade() {
                    pop.popdown();
                }
                if let Some(this) = weak.upgrade() {
                    this.reset_current_script();
                }
            });
        }
        container.append(&reset_btn);
        crate::ui::clear_initial_popover_prelight(&container);
        popover.set_child(Some(&container));
        let entry_weak = name_entry.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(entry) = entry_weak.upgrade() {
                crate::ui::focus_popover_menu_item(&entry);
                if !entry.text().is_empty() {
                    entry.select_region(0, -1);
                }
            }
        });
    }

    fn save_preset_from_current(self: &Rc<Self>, raw_name: &str) -> bool {
        let Some((key, params)) = self.capture_current_script_params(true) else {
            return false;
        };
        let draft = self.capture_current_script_params(false).map(|(_, mut p)| {
            if p.writable_dir == self.saved_state.borrow().writable_dir {
                p.writable_dir = None;
            }
            p
        });
        let display_name = raw_name.trim().to_string();
        let mut state = self.saved_state.borrow().clone();
        let result = state.save_preset(key.clone(), raw_name, params);
        match result {
            Ok(replaced) => {
                if let Some(draft_params) = draft {
                    state.set_script_params(key.clone(), draft_params);
                }
                state
                    .active_presets
                    .insert(key.clone(), display_name.clone());
                if !self.commit_preset_state(state) {
                    return false;
                }
                self.refresh_presets_button_label();
                self.refresh_orphan_bar();
                if !replaced {
                    let t = toast::new(
                        ToastKind::Success,
                        &format!("Saved preset \"{display_name}\""),
                    );
                    t.set_timeout(2);
                    self.toasts.add_toast(t);
                }
                true
            }
            Err(err) => {
                let t = toast::new(ToastKind::Warning, err);
                t.set_timeout(3);
                self.toasts.add_toast(t);
                false
            }
        }
    }

    fn apply_preset(self: &Rc<Self>, name: &str) {
        let Some(idx) = self.selected_index.get() else {
            return;
        };
        let Some(script) = self.selected_script() else {
            return;
        };
        let key = script_state::canonical_script_key(&script.path);
        let Some(params) = self
            .saved_state
            .borrow()
            .presets_for(&key)
            .and_then(|m| m.get(name))
            .cloned()
        else {
            return;
        };
        {
            let mut state = self.saved_state.borrow_mut();
            state.set_script_params(key.clone(), params);
            state.active_presets.insert(key, name.to_string());
        }
        self.flush_state();
        self.selected_index.set(None);
        self.select_script(Some(idx));
    }

    fn toggle_preset_pin(self: &Rc<Self>, name: &str) {
        let Some(script) = self.selected_script() else {
            return;
        };
        let key = script_state::canonical_script_key(&script.path);
        let mut state = self.saved_state.borrow().clone();
        state.toggle_pin(key, name.to_string());
        if self.commit_preset_state(state) {
            (self.on_pins_changed)();
            self.refresh_orphan_bar();
        }
    }

    fn delete_preset(self: &Rc<Self>, name: &str) {
        let Some(script) = self.selected_script() else {
            return;
        };
        let key = script_state::canonical_script_key(&script.path);
        let mut state = self.saved_state.borrow().clone();
        if state.delete_preset(&key, name) && self.commit_preset_state(state) {
            self.refresh_presets_button_label();
            (self.on_pins_changed)();
            self.refresh_orphan_bar();
            let t = toast::new(ToastKind::Info, &format!("Deleted preset \"{name}\""));
            t.set_timeout(2);
            self.toasts.add_toast(t);
        }
    }

    fn reset_current_script(self: &Rc<Self>) {
        let Some(idx) = self.selected_index.get() else {
            return;
        };
        let Some(script) = self.selected_script() else {
            return;
        };
        let key = script_state::canonical_script_key(&script.path);
        {
            let mut state = self.saved_state.borrow_mut();
            state.scripts.remove(&key);
            state.active_presets.remove(&key);
        }
        self.flush_state();
        self.selected_index.set(None);
        self.select_script(Some(idx));
    }

    fn update_run_sensitivity(&self) {
        self.refresh_presets_button_label();
        if self.running_cancel.borrow().is_some() {
            self.set_sandbox_needs_write(false, false);
            self.run_button.set_sensitive(true);
            return;
        }
        let scripts = self.scripts.borrow();
        let Some(script) = self
            .selected_index
            .get()
            .and_then(|index| scripts.get(index))
        else {
            self.set_sandbox_needs_write(false, false);
            self.run_button.set_sensitive(false);
            return;
        };
        let Ok(metadata) = &script.metadata else {
            self.set_sandbox_needs_write(false, false);
            self.run_button.set_sensitive(false);
            return;
        };
        let form = self.evaluate_form(metadata);
        let controls = self.controls.borrow();
        let focus = self.form_box.root().and_then(|root| root.focus());
        let mut displaced = None;
        for (index, (control, state)) in controls.iter().zip(&form.fields).enumerate() {
            if (!state.visible || !state.enabled)
                && focus
                    .as_ref()
                    .is_some_and(|widget| widget.is_ancestor(&control.container))
            {
                displaced = Some(index);
            }
            control.container.set_visible(state.visible);
            control.container.set_sensitive(state.enabled);
            if state.visible && control.spec.field_type != FieldType::Bool {
                let previous = std::iter::successors(control.container.prev_sibling(), |widget| {
                    widget.prev_sibling()
                })
                .find(|widget| widget.is_visible());
                // The separator already gives the first visible field a break.
                let follows_separator =
                    previous.is_some_and(|widget| widget.is::<gtk::Separator>());
                control
                    .container
                    .set_margin_top(if follows_separator { 0 } else { 6 });
            }
        }
        let mut messages: HashMap<&FormTarget, Vec<String>> = HashMap::new();
        let labels = self.diagnostics.borrow();
        for diagnostic in &form.diagnostics {
            let untouched = diagnostic.missing_required
                && matches!(&diagnostic.target, FormTarget::Field(id)
                    if controls.iter().any(|control| control.spec.id == *id && !control.touched.get()));
            let target = if !untouched && labels.contains_key(&diagnostic.target) {
                &diagnostic.target
            } else {
                &FormTarget::Form
            };
            let text = if diagnostic.warning {
                format!("Warning: {}", diagnostic.message)
            } else {
                diagnostic.message.clone()
            };
            messages.entry(target).or_default().push(text);
        }
        for (target, label) in labels.iter() {
            let text = messages
                .get(target)
                .map(|messages| messages.join("\n"))
                .unwrap_or_default();
            if label.text() != text {
                label.set_text(&text);
            }
            label.set_visible(!text.is_empty());
        }
        for (section_id, group) in self.sections.borrow().iter() {
            let mut has_fields = false;
            let mut any_visible = false;
            for (control, state) in controls.iter().zip(&form.fields) {
                if control.spec.section.as_deref() == Some(section_id.as_str()) {
                    has_fields = true;
                    if state.visible {
                        any_visible = true;
                        break;
                    }
                }
            }
            let has_visible_diag = messages.contains_key(&FormTarget::Section(section_id.clone()));
            group.set_visible(!has_fields || any_visible || has_visible_diag);
        }
        if let Some(index) = displaced {
            let candidates = controls
                .iter()
                .skip(index + 1)
                .chain(controls[..index].iter().rev());
            if !candidates
                .filter(|control| {
                    control.container.is_visible() && control.container.is_sensitive()
                })
                .any(|control| {
                    control
                        .container
                        .child_focus(gtk::DirectionType::TabForward)
                })
            {
                self.sidebar_list
                    .child_focus(gtk::DirectionType::TabForward);
            }
        }
        let (dropdown_warning, folder_warning) = self.sandbox_warning_state(metadata, &form);
        self.set_sandbox_needs_write(dropdown_warning, folder_warning);
        self.run_button.set_sensitive(
            script.executable
                && script.missing_dependencies.is_empty()
                && form.first_error().is_none(),
        );
    }

    fn add_diagnostic_label(&self, target: FormTarget, container: &gtk::Box) {
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.set_visible(false);
        container.append(&label);
        self.diagnostics.borrow_mut().insert(target, label);
    }

    fn evaluate_form(&self, metadata: &ScriptMetadata) -> FormEvaluation {
        let controls = self.controls.borrow();
        scripts::evaluate(metadata, |id| {
            controls
                .iter()
                .find(|control| control.spec.id == id)
                .map(FieldControl::raw_saved_value)
        })
    }

    fn selected_script(&self) -> Option<DiscoveredScript> {
        let idx = self.selected_index.get()?;
        self.scripts.borrow().get(idx).cloned()
    }

    fn selected_sandbox(&self) -> SandboxMode {
        if !self.bwrap_ok {
            return SandboxMode::None;
        }
        match self.sandbox_dropdown.selected() {
            SANDBOX_RO => SandboxMode::ReadOnly,
            SANDBOX_WRITABLE => SandboxMode::WritableDir(
                self.effective_writable_dir()
                    .unwrap_or_else(|| self.initial_folder()),
            ),
            _ => SandboxMode::None,
        }
    }

    fn set_running(&self, cancel: Option<CancelHandle>) {
        let running = cancel.is_some();
        *self.running_cancel.borrow_mut() = cancel;
        self.sidebar_list.set_sensitive(!running);
        if running {
            self.orphan_popover.popdown();
        }
        self.orphan_button.set_sensitive(!running);
        self.form_box.set_sensitive(!running);
        self.browse_button.set_sensitive(!running);
        self.sandbox_dropdown
            .set_sensitive(!running && self.bwrap_ok);
        self.writable_dir_button.set_sensitive(!running);
        self.running_box.set_visible(running);
        if running {
            self.set_sandbox_needs_write(false, false);
            self.spinner.start();
            self.run_button.set_label("Cancel");
            self.run_button.remove_css_class("suggested-action");
            self.run_button.add_css_class("destructive-action");
            self.run_button.set_sensitive(true);
        } else {
            self.spinner.stop();
            self.run_button.set_label("Run");
            self.run_button.remove_css_class("destructive-action");
            self.run_button.add_css_class("suggested-action");
            self.update_run_sensitivity();
        }
        if let Some(ref btn) = *self.presets_button.borrow() {
            if running {
                btn.popdown();
            }
            btn.set_sensitive(!running);
        }
    }

    fn start_run(self: &Rc<Self>) {
        let Some(script) = self.selected_script() else {
            return;
        };
        let Ok(meta): Result<ScriptMetadata, _> = script.metadata.clone() else {
            return;
        };
        let inspected = scripts::inspect_script(&script.path);
        if inspected.metadata != script.metadata || inspected.executable != script.executable {
            if let Some(index) = self.selected_index.get() {
                self.capture_current_script_state();
                self.selected_index.set(None);
                self.scripts.borrow_mut()[index] = inspected;
                self.select_script(Some(index));
            }
            self.toasts.add_toast(toast::new(
                ToastKind::Warning,
                "The script header or executable status changed. Review the form before running.",
            ));
            return;
        }
        if !script.executable {
            return;
        }
        if !inspected.missing_dependencies.is_empty() {
            self.select_script(self.selected_index.get());
            return;
        }
        let mut form = self.evaluate_form(&meta);
        if form.first_error().is_some() {
            self.update_run_sensitivity();
            return;
        }
        let sandbox = self.selected_sandbox();
        if let Err(error) = scripts::validate_paths(
            &meta,
            &mut form.values,
            &self.initial_folder(),
            &glib::home_dir(),
            &sandbox,
        ) {
            if let FormTarget::Field(id) = error.target
                && let Some(FieldControl {
                    widget: FieldWidget::PathEntry(entry),
                    ..
                }) = self
                    .controls
                    .borrow()
                    .iter()
                    .find(|control| control.spec.id == id)
            {
                self.reject_field_entry(entry, &error.message);
            } else {
                self.toasts
                    .add_toast(toast::new(ToastKind::Warning, &error.message));
            }
            return;
        }

        self.capture_current_script_state();
        self.flush_state();

        let effective_output = meta.effective_output(&form.values);
        let context = InvocationContext {
            current_file: self.current_file.clone(),
            current_dir: self.current_dir.clone(),
            sandbox,
            output: effective_output,
        };
        if effective_output == OutputMode::Stream {
            let (args, env) = scripts::build_invocation(&meta, &form.values, &context);
            let preset_name = self.clean_active_preset();
            let display_name = preset_name.clone().unwrap_or_else(|| script.display_name());
            (self.on_stream)(StreamingScriptLaunch {
                script_path: script.path,
                preset_name,
                display_name,
                args,
                env,
                context,
            });
            self.dialog.close();
            return;
        }
        let weak = Rc::downgrade(self);
        let cancel = launch::run(script.path, &meta, &form.values, context, move |result| {
            if let Some(this) = weak.upgrade() {
                this.finish_run(result);
            }
        });
        self.set_running(Some(cancel));
    }

    fn validate_writable_sandbox(&self) -> bool {
        if self.bwrap_ok && self.sandbox_dropdown.selected() == SANDBOX_WRITABLE {
            let reason = match self.effective_writable_dir() {
                None => Some("Choose an allowed writable folder first"),
                Some(dir) if !dir.is_dir() => Some("Allowed writable folder does not exist"),
                Some(_) => None,
            };
            if let Some(message) = reason {
                self.writable_dir_button.add_css_class("error");
                let btn_weak = self.writable_dir_button.downgrade();
                glib::timeout_add_local_once(Duration::from_secs(1), move || {
                    if let Some(btn) = btn_weak.upgrade() {
                        btn.remove_css_class("error");
                    }
                });
                let t = toast::new(ToastKind::Warning, message);
                t.set_timeout(3);
                self.toasts.add_toast(t);
                return false;
            }
        }
        true
    }

    fn reject_field_entry(&self, entry: &gtk::Entry, message: &str) {
        entry.grab_focus();
        let flash_gen = Rc::new(Cell::new(0u64));
        flash_entry_error(entry, &flash_gen);
        let t = toast::new(ToastKind::Warning, message);
        t.set_timeout(3);
        self.toasts.add_toast(t);
    }

    /// The active preset's name when it is loaded clean (form exactly matches
    /// the saved preset), so its trust state applies to this run.
    fn clean_active_preset(&self) -> Option<String> {
        self.active_preset_status()
            .and_then(|(name, dirty)| (!dirty).then_some(name))
    }

    /// Persist trust on a named preset after the user ticked "Don't ask again
    /// for this preset" in the unsandboxed confirmation: the flag plus the
    /// content hash of the script (and its dependencies) as now on disk.
    fn grant_preset_trust(&self, preset_name: &str) {
        let Some(script) = self.selected_script() else {
            return;
        };
        let Ok(meta) = &script.metadata else {
            return;
        };
        let hash = scripts::trusted_content_hash(&script.path, meta);
        let key = script_state::canonical_script_key(&script.path);
        let mut state = self.saved_state.borrow().clone();
        let Some(params) = state
            .presets
            .get_mut(&key)
            .and_then(|presets| presets.get_mut(preset_name))
        else {
            return;
        };
        params.trusted = true;
        params.trusted_hash = hash;
        self.commit_preset_state(state);
    }

    fn request_run(self: &Rc<Self>) {
        if !self.validate_writable_sandbox() {
            return;
        }
        if !matches!(self.selected_sandbox(), SandboxMode::None) {
            self.start_run();
            return;
        }
        // A clean trusted preset skips the confirmation; trust binds to the
        // exact saved params and the script content hash from grant time, so
        // a dirty preset or a changed script confirms again.
        let clean_preset = self.clean_active_preset();
        if self.bwrap_ok
            && let Some(ref preset_name) = clean_preset
            && let Some(script) = self.selected_script()
        {
            let key = script_state::canonical_script_key(&script.path);
            let stored_hash = self
                .saved_state
                .borrow()
                .presets_for(&key)
                .and_then(|presets| presets.get(preset_name))
                .filter(|params| params.trusted)
                .and_then(|params| params.trusted_hash.clone());
            let trusted = stored_hash.is_some()
                && script.metadata.as_ref().is_ok_and(|meta| {
                    scripts::trusted_content_hash(&script.path, meta) == stored_hash
                });
            if trusted {
                self.start_run();
                return;
            }
        }
        let weak = Rc::downgrade(self);
        launch::confirm_unsandboxed(&self.dialog, clean_preset.is_some(), move |trust| {
            if let Some(this) = weak.upgrade() {
                if trust && let Some(ref preset_name) = clean_preset {
                    this.grant_preset_trust(preset_name);
                }
                this.start_run();
            }
        });
    }

    fn finish_run(self: &Rc<Self>, result: launch::ScriptCompletion) {
        self.set_running(None);
        match result {
            Ok((document, output)) => {
                self.dialog.close();
                (self.on_output)(document, output);
            }
            Err(ScriptRunError::Cancelled) => {
                let t = toast::new(ToastKind::Info, "Script cancelled");
                t.set_timeout(3);
                self.toasts.add_toast(t);
            }
            Err(err) => {
                dialogs::ask(
                    &self.dialog,
                    err.heading(),
                    &err.message(),
                    &[Response::new("close", "Close")],
                    "close",
                    "close",
                    |_| {},
                );
            }
        }
    }
}

/// Flash the red error outline on `entry` for one second.
fn collect_tooltip_descendants(root: &gtk::Widget, out: &mut Vec<glib::WeakRef<gtk::Widget>>) {
    let mut child = root.first_child();
    while let Some(widget) = child {
        let next = widget.next_sibling();
        if !widget.is::<gtk::Popover>() {
            if widget.tooltip_text().is_some() {
                out.push(widget.downgrade());
            }
            collect_tooltip_descendants(&widget, out);
        }
        child = next;
    }
}

fn suppress_row_tooltips_while_popover_open(row: &gtk::ListBoxRow, popover: &gtk::Popover) {
    let mut targets = Vec::new();
    collect_tooltip_descendants(row.upcast_ref(), &mut targets);
    if targets.is_empty() {
        return;
    }
    let show_targets = targets.clone();
    popover.connect_show(move |_| {
        for weak in &show_targets {
            if let Some(widget) = weak.upgrade() {
                widget.set_has_tooltip(false);
            }
        }
    });
    popover.connect_closed(move |_| {
        for weak in &targets {
            if let Some(widget) = weak.upgrade() {
                widget.set_has_tooltip(widget.tooltip_text().is_some());
            }
        }
    });
}

fn flash_entry_error(entry: &gtk::Entry, flash_gen: &Rc<Cell<u64>>) {
    entry.add_css_class("based-open-location-error");
    let generation = flash_gen.get().wrapping_add(1);
    flash_gen.set(generation);
    let entry_weak = entry.downgrade();
    let flash_ref = flash_gen.clone();
    glib::timeout_add_local_once(Duration::from_secs(1), move || {
        if flash_ref.get() == generation
            && let Some(entry) = entry_weak.upgrade()
        {
            entry.remove_css_class("based-open-location-error");
        }
    });
}

/// Convert balanced `**...**` spans in a plain-text label into escaped Pango
/// `<b>...</b>` markup. Unmatched `**` markers and empty `****` stay literal.
fn format_bool_label_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("**") {
        out.push_str(&glib::markup_escape_text(&rest[..start]));
        let after_open = &rest[start + 2..];
        if let Some(end) = after_open.find("**")
            && end > 0
        {
            out.push_str("<b>");
            out.push_str(&glib::markup_escape_text(&after_open[..end]));
            out.push_str("</b>");
            rest = &after_open[end + 2..];
        } else {
            out.push_str("**");
            rest = after_open;
        }
    }
    out.push_str(&glib::markup_escape_text(rest));
    out
}

fn scroll_wheel_only_when_focused(scroll: &gtk::ScrolledWindow, view: &gtk::TextView) {
    let controllers = scroll.observe_controllers();
    let wheel_ctls: Vec<(gtk::EventControllerScroll, gtk::PropagationPhase)> = (0..controllers
        .n_items())
        .filter_map(|i| controllers.item(i))
        .filter_map(|obj| obj.downcast::<gtk::EventControllerScroll>().ok())
        .map(|ctl| {
            let phase = ctl.propagation_phase();
            (ctl, phase)
        })
        .collect();
    if wheel_ctls.is_empty() {
        return;
    }
    let apply = move |focused: bool| {
        for (ctl, orig_phase) in &wheel_ctls {
            ctl.set_propagation_phase(if focused {
                *orig_phase
            } else {
                gtk::PropagationPhase::None
            });
        }
    };
    apply(view.has_focus());
    view.connect_has_focus_notify(move |v| apply(v.has_focus()));
}

fn truncate_preset_label(name: &str, max_chars: usize) -> String {
    let mut chars = name.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::{format_bool_label_markup, resolve_existing_path};
    use std::fs;

    #[test]
    fn resolve_existing_path_handles_relative_absolute_home_quotes_and_missing() {
        let root =
            std::env::temp_dir().join(format!("based-run-script-path-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let file = sub.join("note.txt");
        fs::write(&file, "hi").unwrap();

        let canon_root = fs::canonicalize(&root).unwrap();
        let canon_sub = fs::canonicalize(&sub).unwrap();
        let canon_file = fs::canonicalize(&file).unwrap();

        assert_eq!(
            resolve_existing_path("sub/note.txt", &canon_root, &canon_root),
            Some(canon_file.clone())
        );
        assert_eq!(
            resolve_existing_path("~/sub", &canon_sub, &canon_root),
            Some(canon_sub.clone())
        );
        assert_eq!(
            resolve_existing_path("~", &canon_sub, &canon_root),
            Some(canon_root.clone())
        );
        assert_eq!(
            resolve_existing_path(
                &format!("\"{}\"", canon_file.display()),
                &canon_root,
                &canon_root
            ),
            Some(canon_file)
        );
        assert_eq!(
            resolve_existing_path("missing.txt", &canon_root, &canon_root),
            None
        );
        assert_eq!(resolve_existing_path("   ", &canon_root, &canon_root), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sandbox_needs_write_warning_matches_read_only_writable_mismatch() {
        use super::scripts;
        use super::{SANDBOX_NONE, SANDBOX_RO, SANDBOX_WRITABLE, sandbox_needs_write_warning};
        use crate::core::script_state::SavedFieldValue;
        use std::collections::HashMap;
        use std::path::Path;

        let meta = scripts::parse_metadata(
            "#!/bin/sh\n\
             # --- based-script ---\n\
             # [field.dest]\n\
             # type = dir\n\
             # writable = true\n\
             # [field.flag]\n\
             # type = bool\n\
             # [field.hidden_dest]\n\
             # type = dir\n\
             # writable = true\n\
             # visible_when = checked(\"flag\")\n\
             # --- end-based-script ---\n",
            Path::new("out.sh"),
        )
        .unwrap();
        let evaluate = |values: &[(&str, &str)]| {
            let saved: HashMap<String, SavedFieldValue> = values
                .iter()
                .map(|(id, value)| {
                    (
                        (*id).to_string(),
                        SavedFieldValue::Text((*value).to_string()),
                    )
                })
                .collect();
            scripts::evaluate(&meta, |id| saved.get(id).cloned())
        };

        // A filled writable folder under Read-Only warns; the other modes and
        // a missing bubblewrap do not.
        let filled = evaluate(&[("dest", "/tmp/out")]);
        assert!(sandbox_needs_write_warning(
            true, SANDBOX_RO, &meta, &filled
        ));
        assert!(!sandbox_needs_write_warning(
            true,
            SANDBOX_WRITABLE,
            &meta,
            &filled
        ));
        assert!(!sandbox_needs_write_warning(
            true,
            SANDBOX_NONE,
            &meta,
            &filled
        ));
        assert!(!sandbox_needs_write_warning(
            false, SANDBOX_RO, &meta, &filled
        ));

        // Empty and whitespace-only writable folders do not warn.
        assert!(!sandbox_needs_write_warning(
            true,
            SANDBOX_RO,
            &meta,
            &evaluate(&[("dest", "")])
        ));
        assert!(!sandbox_needs_write_warning(
            true,
            SANDBOX_RO,
            &meta,
            &evaluate(&[("dest", "   ")])
        ));

        // A hidden writable field is inactive, so it does not warn until shown.
        assert!(!sandbox_needs_write_warning(
            true,
            SANDBOX_RO,
            &meta,
            &evaluate(&[("hidden_dest", "/tmp/out")])
        ));
        assert!(sandbox_needs_write_warning(
            true,
            SANDBOX_RO,
            &meta,
            &evaluate(&[("flag", "true"), ("hidden_dest", "/tmp/out")])
        ));

        // Scripts without writable fields never warn.
        let plain = scripts::parse_metadata(
            "#!/bin/sh\n\
             # --- based-script ---\n\
             # [field.query]\n\
             # type = text\n\
             # --- end-based-script ---\n",
            Path::new("plain.sh"),
        )
        .unwrap();
        let saved: HashMap<String, SavedFieldValue> = HashMap::from([(
            "query".to_string(),
            SavedFieldValue::Text("/tmp/out".to_string()),
        )]);
        let form = scripts::evaluate(&plain, |id| saved.get(id).cloned());
        assert!(!sandbox_needs_write_warning(
            true, SANDBOX_RO, &plain, &form
        ));
    }

    #[test]
    fn writable_dest_outside_allowed_matches_destination_mismatch() {
        use super::scripts;
        use super::writable_dest_outside_allowed;
        use crate::core::script_state::SavedFieldValue;
        use std::collections::HashMap;
        use std::path::Path;

        let root =
            std::env::temp_dir().join(format!("based-sandbox-dest-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let allowed = root.join("allowed");
        let inside = allowed.join("sub");
        let outside = root.join("outside");
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("file.txt");
        fs::write(&outside_file, "x").unwrap();

        let meta = scripts::parse_metadata(
            "#!/bin/sh\n\
             # --- based-script ---\n\
             # [field.dest]\n\
             # type = dir\n\
             # writable = true\n\
             # [field.flag]\n\
             # type = bool\n\
             # [field.hidden_dest]\n\
             # type = dir\n\
             # writable = true\n\
             # visible_when = checked(\"flag\")\n\
             # --- end-based-script ---\n",
            Path::new("out.sh"),
        )
        .unwrap();
        let check = |values: &[(&str, &str)]| {
            let saved: HashMap<String, SavedFieldValue> = values
                .iter()
                .map(|(id, value)| {
                    (
                        (*id).to_string(),
                        SavedFieldValue::Text((*value).to_string()),
                    )
                })
                .collect();
            let form = scripts::evaluate(&meta, |id| saved.get(id).cloned());
            writable_dest_outside_allowed(&meta, &form, &allowed, &root, &root)
        };

        // Outside the allowed folder warns; the folder itself and subfolders do not.
        assert!(check(&[("dest", outside.to_str().unwrap())]));
        assert!(!check(&[("dest", allowed.to_str().unwrap())]));
        assert!(!check(&[("dest", inside.to_str().unwrap())]));

        // Unresolved destinations (missing, a file, empty) are not this mismatch.
        assert!(!check(&[("dest", root.join("missing").to_str().unwrap())]));
        assert!(!check(&[("dest", outside_file.to_str().unwrap())]));
        assert!(!check(&[("dest", "")]));

        // A hidden writable field does not warn until shown.
        assert!(!check(&[("hidden_dest", outside.to_str().unwrap())]));
        assert!(check(&[
            ("flag", "true"),
            ("hidden_dest", outside.to_str().unwrap())
        ]));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn path_field_value_is_valid_matches_existence_rules() {
        use super::path_field_value_is_valid;

        let root =
            std::env::temp_dir().join(format!("based-path-field-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("dest");
        fs::create_dir_all(&dir).unwrap();
        let file = root.join("input.txt");
        fs::write(&file, "x").unwrap();

        // Empty (including whitespace-only) is valid for optional fields.
        assert!(path_field_value_is_valid(true, "", &root, &root));
        assert!(path_field_value_is_valid(false, "   ", &root, &root));

        // Absolute and relative paths resolve against the base folder; `~`
        // resolves against home.
        assert!(path_field_value_is_valid(
            true,
            dir.to_str().unwrap(),
            &root,
            &root
        ));
        assert!(path_field_value_is_valid(true, "dest", &root, &root));
        assert!(path_field_value_is_valid(
            false,
            file.to_str().unwrap(),
            &root,
            &root
        ));
        assert!(path_field_value_is_valid(false, "input.txt", &root, &root));

        // Missing paths and wrong-kind paths (file for dir, folder for file)
        // are invalid.
        assert!(!path_field_value_is_valid(
            true,
            root.join("missing").to_str().unwrap(),
            &root,
            &root
        ));
        assert!(!path_field_value_is_valid(true, "input.txt", &root, &root));
        assert!(!path_field_value_is_valid(false, "dest", &root, &root));
        assert!(!path_field_value_is_valid(
            false,
            root.join("missing.txt").to_str().unwrap(),
            &root,
            &root
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn format_bool_label_markup_converts_bold_and_escapes_text() {
        assert_eq!(
            format_bool_label_markup("**Security:** Audit <input> & output"),
            "<b>Security:</b> Audit &lt;input&gt; &amp; output"
        );
        assert_eq!(format_bool_label_markup("Plain label"), "Plain label");
        assert_eq!(format_bool_label_markup("2 ** 3"), "2 ** 3");
        assert_eq!(
            format_bool_label_markup("Empty **** stays literal"),
            "Empty **** stays literal"
        );
        assert_eq!(
            format_bool_label_markup("**One** and **Two**"),
            "<b>One</b> and <b>Two</b>"
        );
    }
}
