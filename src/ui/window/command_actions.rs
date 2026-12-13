//! Live streaming shell command execution and strictly read-only process output
//! tabs for `AppWindow`.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;

use crate::core::command_state::{CommandConfig, CommandOutput, CommandStateStore};
use crate::core::commands::{self, StreamEvent};
use crate::core::script_state::canonical_script_key;
use crate::core::scripts::{self, CancelHandle, SandboxDefault, SandboxMode};
use crate::ui::dialogs::{self, Response};
use crate::ui::run_script_dialog::StreamingScriptLaunch;
use crate::ui::toast::ToastKind;

use super::AppWindow;
use super::tab::{DocumentTab, ProcessKind, ProcessTabState, ProcessTextStyle, TabSortKey};

/// A command running in the background (`no_output = true`) with no output tab.
pub(super) struct BackgroundCommandRun {
    id: u64,
    saved_name: Option<String>,
    display_name: String,
    cancel: CancelHandle,
    poll_source: Option<glib::SourceId>,
}

impl Drop for BackgroundCommandRun {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(source) = self.poll_source.take() {
            source.remove();
        }
    }
}

impl AppWindow {
    /// Wire the Stop, Rerun, and Clear buttons in `tab`'s status bar.
    pub(super) fn connect_process_bar_signals(this: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let Some(controls) = tab.status.process_controls() else {
            return;
        };
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            controls.stop_button.connect_clicked(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    this.stop_process_in_tab(&tab);
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            controls.rerun_button.connect_clicked(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    this.rerun_process_in_tab(&tab);
                }
            });
        }
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            controls.clear_button.connect_clicked(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    tab.set_editor_text("");
                    this.update_status_for(&tab);
                }
            });
        }
    }

    pub(super) fn any_command_running(&self) -> bool {
        self.tabs
            .borrow()
            .iter()
            .any(|tab| tab.is_process_running())
            || !self.running_bg_commands.borrow().is_empty()
    }

    pub(super) fn running_command_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .tabs
            .borrow()
            .iter()
            .filter(|tab| tab.is_process_running())
            .filter_map(|tab| tab.process_saved_name())
            .collect();
        for run in self.running_bg_commands.borrow().iter() {
            let label = run
                .saved_name
                .clone()
                .unwrap_or_else(|| run.display_name.clone());
            if !names.contains(&label) {
                names.push(label);
            }
        }
        names
    }

    pub(super) fn is_command_running(&self, saved_name: &str) -> bool {
        self.tabs.borrow().iter().any(|tab| {
            tab.is_process_running() && tab.process_saved_name().as_deref() == Some(saved_name)
        }) || self
            .running_bg_commands
            .borrow()
            .iter()
            .any(|run| run.saved_name.as_deref() == Some(saved_name))
    }

    pub(super) fn stop_command_by_name(&self, saved_name: &str) -> bool {
        let target = self
            .tabs
            .borrow()
            .iter()
            .find(|tab| {
                tab.is_process_running() && tab.process_saved_name().as_deref() == Some(saved_name)
            })
            .cloned();
        if let Some(tab) = target {
            self.stop_process_in_tab(&tab);
            return true;
        }
        let mut stopped_bg = false;
        for run in self.running_bg_commands.borrow().iter() {
            if run.saved_name.as_deref() == Some(saved_name) || run.display_name == saved_name {
                run.cancel.cancel();
                stopped_bg = true;
            }
        }
        if stopped_bg {
            self.refresh_pinned_scripts();
        }
        stopped_bg
    }

    pub(super) fn running_streaming_script_presets(&self) -> Vec<(PathBuf, String)> {
        self.tabs
            .borrow()
            .iter()
            .filter(|tab| tab.is_process_running())
            .filter_map(|tab| tab.process_script_preset_key())
            .collect()
    }

    pub(super) fn is_streaming_script_preset_running(
        &self,
        script_path: &Path,
        preset_name: &str,
    ) -> bool {
        let key = canonical_script_key(script_path);
        self.tabs.borrow().iter().any(|tab| {
            tab.is_process_running()
                && tab
                    .process_script_preset_key()
                    .is_some_and(|(p, name)| canonical_script_key(&p) == key && name == preset_name)
        })
    }

    pub(super) fn stop_streaming_script_preset(
        &self,
        script_path: &Path,
        preset_name: &str,
    ) -> bool {
        let key = canonical_script_key(script_path);
        let target = self
            .tabs
            .borrow()
            .iter()
            .find(|tab| {
                tab.is_process_running()
                    && tab.process_script_preset_key().is_some_and(|(p, name)| {
                        canonical_script_key(&p) == key && name == preset_name
                    })
            })
            .cloned();
        if let Some(tab) = target {
            self.stop_process_in_tab(&tab);
            true
        } else {
            false
        }
    }

    pub(super) fn first_running_bg_command_name(&self) -> Option<String> {
        self.running_bg_commands
            .borrow()
            .first()
            .map(|run| run.display_name.clone())
    }

    pub(super) fn stop_all_background_commands(&self) {
        self.running_bg_commands.borrow_mut().clear();
        self.refresh_pinned_scripts();
    }

    pub(super) fn stop_process_in_tab(&self, tab: &DocumentTab) {
        {
            let mut proc = tab.process.borrow_mut();
            let Some(proc) = proc.as_mut() else {
                return;
            };
            if !proc.running {
                return;
            }
            if let Some(cancel) = &proc.cancel {
                cancel.cancel();
            }
            tab.status.set_process_stop_sensitive(false);
        }
        self.refresh_pinned_scripts();
    }

    fn rerun_process_in_tab(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let spec = {
            let proc = tab.process.borrow();
            let Some(proc) = proc.as_ref() else {
                return;
            };
            if proc.running {
                return;
            }
            (proc.display_name.clone(), proc.kind.clone())
        };
        self.start_process_in_tab(tab, spec.0, spec.1);
    }

    /// Launch a saved command by name (used by the status-bar popover and
    /// Run Command or Script dialog). Prompts before unsandboxed runs unless
    /// the saved command is already trusted at its current hash.
    pub(super) fn run_saved_command_by_name(self: &Rc<Self>, name: &str) {
        let store = CommandStateStore::default();
        let state = store.load();
        let Some(cfg) = state.commands.get(name).cloned() else {
            self.toast(ToastKind::Warning, "Saved command no longer exists");
            self.refresh_pinned_scripts();
            return;
        };
        let fallback_writable = state.writable_dir.clone();
        self.launch_command_config(cfg, fallback_writable, true);
    }

    /// Launch a `CommandConfig` (saved or ad-hoc), resolving its working
    /// directory and sandbox, and prompting for unsandboxed confirmation when
    /// required.
    pub(super) fn launch_command_config(
        self: &Rc<Self>,
        cfg: CommandConfig,
        fallback_writable: Option<PathBuf>,
        is_saved: bool,
    ) {
        if cfg.command.trim().is_empty() {
            self.toast(ToastKind::Warning, "Command is empty");
            return;
        }
        let sandbox = match cfg.sandbox {
            SandboxDefault::ReadOnly => SandboxMode::ReadOnly,
            SandboxDefault::WritableDir => {
                let Some(dir) = cfg.writable_dir.clone().or(fallback_writable) else {
                    self.toast(
                        ToastKind::Warning,
                        "Choose an allowed writable folder in Run Command or Script first",
                    );
                    return;
                };
                if !dir.is_dir() {
                    self.toast(
                        ToastKind::Warning,
                        "Allowed writable folder no longer exists",
                    );
                    return;
                }
                SandboxMode::WritableDir(dir)
            }
            SandboxDefault::None => SandboxMode::None,
        };

        let working_dir = cfg
            .working_dir
            .clone()
            .or_else(|| Some(self.default_folder()));
        let saved_name = is_saved.then(|| cfg.name.clone());
        let display_name = if cfg.name.trim().is_empty() {
            "Command".to_string()
        } else {
            cfg.name.clone()
        };

        let output = cfg.output;

        if sandbox == SandboxMode::None && !(is_saved && cfg.is_trusted_unsandboxed()) {
            let this = self.clone();
            let offer_trust = is_saved;
            confirm_unsandboxed_command(&self.window, offer_trust, move |trusted| {
                if trusted && let Some(ref name) = saved_name {
                    let store = CommandStateStore::default();
                    let mut state = store.load();
                    if let Some(entry) = state.commands.get_mut(name) {
                        entry.grant_trust();
                        let _ = store.save(&state);
                    }
                }
                match output {
                    CommandOutput::None => this.launch_background_command(
                        saved_name,
                        display_name,
                        cfg.command,
                        working_dir,
                        sandbox,
                    ),
                    CommandOutput::DocumentTab => this.launch_streaming_command(
                        saved_name,
                        display_name,
                        cfg.command,
                        working_dir,
                        sandbox,
                    ),
                }
            });
            return;
        }

        match output {
            CommandOutput::None => self.launch_background_command(
                saved_name,
                display_name,
                cfg.command,
                working_dir,
                sandbox,
            ),
            CommandOutput::DocumentTab => self.launch_streaming_command(
                saved_name,
                display_name,
                cfg.command,
                working_dir,
                sandbox,
            ),
        }
    }

    /// Run `command` in the background without opening an output tab. Shows
    /// an error toast only on non-zero exit, signal, or spawn/runtime error.
    pub(super) fn launch_background_command(
        self: &Rc<Self>,
        saved_name: Option<String>,
        display_name: String,
        command: String,
        working_dir: Option<PathBuf>,
        sandbox: SandboxMode,
    ) {
        if let Some(ref name) = saved_name
            && self.is_command_running(name)
        {
            return;
        }

        let cancel = CancelHandle::new();
        let worker_cancel = cancel.clone();
        let worker_cmd = command;
        let worker_dir = working_dir;
        let worker_sandbox = sandbox;
        let (sender, receiver) = mpsc::channel::<StreamEvent>();

        let spawn_result = thread::Builder::new()
            .name("based-bg-command".into())
            .spawn(move || {
                commands::run_streaming_command(
                    &worker_cmd,
                    worker_dir.as_deref(),
                    &worker_sandbox,
                    &worker_cancel,
                    |event| {
                        // Discard output chunks; only forward terminal status.
                        if !matches!(event, StreamEvent::Chunk { .. }) {
                            let _ = sender.send(event);
                        }
                    },
                );
            });

        if let Err(err) = spawn_result {
            self.toast(
                ToastKind::Error,
                &format!("“{display_name}” failed to start: {err}"),
            );
            return;
        }

        let run_id = self.next_bg_command_id.get();
        self.next_bg_command_id.set(run_id.wrapping_add(1));

        let weak_win = Rc::downgrade(self);
        let toast_name = display_name.clone();
        let poll_source = glib::timeout_add_local(Duration::from_millis(35), move || {
            let Some(this) = weak_win.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let finished = match receiver.try_recv() {
                Ok(StreamEvent::Chunk { .. }) => None,
                Ok(StreamEvent::Exited {
                    code,
                    signal,
                    stopped,
                }) => {
                    let error = if stopped || (code == Some(0) && signal.is_none()) {
                        None
                    } else if let Some(sig) = signal {
                        Some(format!("“{toast_name}” terminated by signal {sig}"))
                    } else if let Some(code) = code {
                        Some(format!("“{toast_name}” exited with status {code}"))
                    } else {
                        Some(format!("“{toast_name}” exited abnormally"))
                    };
                    Some(error)
                }
                Ok(StreamEvent::Error(msg)) => Some(Some(format!("“{toast_name}” failed: {msg}"))),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Some(format!("“{toast_name}” exited abnormally")))
                }
            };

            if let Some(error_toast) = finished {
                {
                    let mut runs = this.running_bg_commands.borrow_mut();
                    if let Some(pos) = runs.iter().position(|run| run.id == run_id) {
                        // Clear poll_source before removing so Drop does not remove
                        // the currently executing timeout source.
                        runs[pos].poll_source = None;
                        runs.remove(pos);
                    }
                }
                this.refresh_pinned_scripts();
                if let Some(msg) = error_toast {
                    this.toast(ToastKind::Error, &msg);
                }
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });

        self.running_bg_commands
            .borrow_mut()
            .push(BackgroundCommandRun {
                id: run_id,
                saved_name,
                display_name,
                cancel,
                poll_source: Some(poll_source),
            });
        self.refresh_pinned_scripts();
    }

    /// Open (or reuse) a strictly read-only process output tab and stream
    /// `command` into it.
    pub(super) fn launch_streaming_command(
        self: &Rc<Self>,
        saved_name: Option<String>,
        display_name: String,
        command: String,
        working_dir: Option<PathBuf>,
        sandbox: SandboxMode,
    ) {
        let kind = ProcessKind::Command {
            saved_name: saved_name.clone(),
            command,
            working_dir,
            sandbox,
        };
        // Reuse an existing tab for the same saved command name.
        if let Some(ref name) = saved_name
            && let Some(existing) = self
                .tabs
                .borrow()
                .iter()
                .find(|tab| tab.process_saved_name().as_deref() == Some(name.as_str()))
                .cloned()
        {
            self.tab_view.set_selected_page(existing.page());
            if existing.is_process_running() {
                existing.editor_view.grab_focus();
                return;
            }
            self.start_process_in_tab(&existing, display_name, kind);
            return;
        }

        let tab = match self.try_active_tab() {
            Some(tab) if tab.is_empty_untitled() => tab,
            _ => {
                let sort_name = display_name.clone();
                self.create_tab_with_key(|id| TabSortKey::for_name(&sort_name, id))
            }
        };
        self.tab_view.set_selected_page(tab.page());
        self.start_process_in_tab(&tab, display_name, kind);
    }

    /// Open (or reuse, for a named preset) a strictly read-only process output
    /// tab and stream a Run Script invocation (`output = stream`) into it.
    pub(super) fn launch_streaming_script(self: &Rc<Self>, launch: StreamingScriptLaunch) {
        let StreamingScriptLaunch {
            script_path,
            preset_name,
            display_name,
            args,
            env,
            context,
        } = launch;
        let reuse_key = preset_name
            .as_ref()
            .map(|preset| (canonical_script_key(&script_path), preset.clone()));
        let kind = ProcessKind::Script {
            script_path,
            preset_name,
            args,
            env,
            context,
        };

        if let Some((ref canon, ref preset)) = reuse_key
            && let Some(existing) = self
                .tabs
                .borrow()
                .iter()
                .find(|tab| {
                    tab.process_script_preset_key().is_some_and(|(p, name)| {
                        canonical_script_key(&p) == *canon && name == *preset
                    })
                })
                .cloned()
        {
            self.tab_view.set_selected_page(existing.page());
            if existing.is_process_running() {
                existing.editor_view.grab_focus();
                return;
            }
            self.start_process_in_tab(&existing, display_name, kind);
            return;
        }

        let tab = match self.try_active_tab() {
            Some(tab) if tab.is_empty_untitled() => tab,
            _ => {
                let sort_name = display_name.clone();
                self.create_tab_with_key(|id| TabSortKey::for_name(&sort_name, id))
            }
        };
        self.tab_view.set_selected_page(tab.page());
        self.start_process_in_tab(&tab, display_name, kind);
    }

    fn start_process_in_tab(
        self: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        display_name: String,
        kind: ProcessKind,
    ) {
        // Starting (or rerunning) streams into the editor: leave any
        // Markdown Preview of the previous finished output first.
        if tab.markdown_active() {
            self.leave_markdown_preview_for(tab);
        }
        // Stop any previous process on this tab and reset the buffer.
        let is_new_process_tab = tab.process.borrow().is_none();
        if let Some(mut old) = tab.process.borrow_mut().take() {
            old.stop_and_cleanup();
        }
        *tab.doc.borrow_mut() = crate::core::document::Document::new();
        *tab.untitled_name.borrow_mut() = None;
        tab.set_editor_text("");
        tab.reset_cursor_to_top();
        tab.flags.dirty.set(false);
        tab.flags.locked_read_only.set(true);
        self.set_read_only_for(tab, true);
        if is_new_process_tab {
            self.set_word_wrap_for(tab, false);
        }
        tab.sync_mode_menu();

        let cancel = CancelHandle::new();
        let worker_cancel = cancel.clone();
        let worker_kind = kind.clone();
        let (sender, receiver) = mpsc::channel::<StreamEvent>();

        let thread_name = match &kind {
            ProcessKind::Command { .. } => "based-command",
            ProcessKind::Script { .. } => "based-script-stream",
        };
        let spawn_result = thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || match worker_kind {
                ProcessKind::Command {
                    command,
                    working_dir,
                    sandbox,
                    ..
                } => {
                    commands::run_streaming_command(
                        &command,
                        working_dir.as_deref(),
                        &sandbox,
                        &worker_cancel,
                        |event| {
                            let _ = sender.send(event);
                        },
                    );
                }
                ProcessKind::Script {
                    script_path,
                    args,
                    env,
                    context,
                    ..
                } => {
                    scripts::run_streaming_script(
                        &script_path,
                        &args,
                        &env,
                        &context,
                        &worker_cancel,
                        |event| {
                            let _ = sender.send(event);
                        },
                    );
                }
            });

        if let Err(err) = spawn_result {
            tab.append_process_text(
                &format!("Error: could not spawn worker thread: {err}\n"),
                ProcessTextStyle::Stderr,
            );
            append_status_line(tab, "Failed to start");
            *tab.process.borrow_mut() = Some(ProcessTabState {
                display_name,
                kind,
                running: false,
                cancel: None,
                poll_source: None,
            });
            tab.status.set_process_controls(true, false);
            self.sync_process_tab_chrome(tab);
            return;
        }

        let weak_win = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let poll_source = glib::timeout_add_local(Duration::from_millis(35), move || {
            let (Some(this), Some(tab)) = (weak_win.upgrade(), weak_tab.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let mut segments: Vec<(ProcessTextStyle, String)> = Vec::new();
            let mut finished_status: Option<String> = None;

            let push_seg = |segments: &mut Vec<(ProcessTextStyle, String)>,
                            style: ProcessTextStyle,
                            text: String| {
                if text.is_empty() {
                    return;
                }
                if let Some((last_style, last_text)) = segments.last_mut()
                    && *last_style == style
                {
                    last_text.push_str(&text);
                } else {
                    segments.push((style, text));
                }
            };

            loop {
                match receiver.try_recv() {
                    Ok(StreamEvent::Chunk { text, is_stderr }) => {
                        let style = if is_stderr {
                            ProcessTextStyle::Stderr
                        } else {
                            ProcessTextStyle::Stdout
                        };
                        push_seg(&mut segments, style, text);
                    }
                    Ok(StreamEvent::Exited {
                        code,
                        signal,
                        stopped,
                    }) => {
                        finished_status = Some(StreamEvent::exit_summary(code, signal, stopped));
                        break;
                    }
                    Ok(StreamEvent::Error(msg)) => {
                        push_seg(
                            &mut segments,
                            ProcessTextStyle::Stderr,
                            format!("Error: {msg}\n"),
                        );
                        finished_status = Some("Failed".to_string());
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        finished_status = Some("Exited".to_string());
                        break;
                    }
                }
            }

            for (style, text) in segments {
                tab.append_process_text(&text, style);
            }

            if let Some(status_text) = finished_status {
                append_status_line(&tab, &status_text);
                if let Some(proc) = tab.process.borrow_mut().as_mut() {
                    proc.running = false;
                    proc.cancel = None;
                    proc.poll_source = None;
                }
                tab.status.set_process_controls(true, false);
                this.sync_process_tab_chrome(&tab);
                this.refresh_pinned_scripts();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });

        *tab.process.borrow_mut() = Some(ProcessTabState {
            display_name,
            kind,
            running: true,
            cancel: Some(cancel),
            poll_source: Some(poll_source),
        });
        tab.status.set_process_controls(true, true);
        self.sync_process_tab_chrome(tab);
        self.refresh_pinned_scripts();
        tab.editor_view.grab_focus();
    }

    fn sync_process_tab_chrome(&self, tab: &DocumentTab) {
        self.update_title_for(tab);
        self.update_status_for(tab);
        if self.is_active_tab(tab) {
            self.update_file_actions();
            self.sync_editing_actions_for(tab);
            self.sync_markdown_action();
            self.update_diff_button();
            self.update_search_actions();
        }
    }
}

/// Append a dimmed `--- <status> ---` line at the end of a process output tab.
fn append_status_line(tab: &DocumentTab, status: &str) {
    let text = tab.buffer_text();
    let prefix = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    tab.append_process_text(
        &format!("{prefix}--- {status} ---\n"),
        ProcessTextStyle::Status,
    );
}

/// Ask before an unsandboxed command run.
pub(crate) fn confirm_unsandboxed_command(
    parent: &impl glib::prelude::IsA<gtk::Widget>,
    offer_trust: bool,
    confirmed: impl FnOnce(bool) + 'static,
) {
    let dialog = dialogs::build(
        "Run without a sandbox?",
        "This command will run with your normal permissions and can read or change files. Only continue if you trust it.",
        &[
            Response::new("cancel", "Cancel"),
            Response::destructive("run", "Run Without Sandbox"),
        ],
        "cancel",
        "cancel",
    );
    let trust_check = offer_trust.then(|| {
        let check = gtk::CheckButton::with_label("Don't ask again for this command");
        check.add_css_class("based-labeled-check");
        dialog.set_extra_child(Some(&check));
        check
    });
    dialogs::choose(&dialog, parent, move |response| {
        if response == "run" {
            let trusted = trust_check.is_some_and(|check| check.is_active());
            confirmed(trusted);
        }
    });
}
