//! Unified streaming script execution (`output = mixed`, `stdout`, and
//! `stderr`) and strictly read-only process output tabs for `AppWindow`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::core::MAX_OPEN_BYTES;
use crate::core::process_stream::{self, StderrLineClassifier, StreamEvent};
use crate::core::script_state::canonical_script_key;
use crate::core::scripts::{self, CancelHandle, OutputMode};
use crate::ui::run_script_dialog::StreamingScriptLaunch;
use crate::ui::status_bar::ProcessLogSeverity;
use crate::ui::toast::ToastKind;

use super::AppWindow;
use super::tab::{DocumentTab, ProcessTabState, ProcessTextStyle, TabSortKey};

/// Shared live/finished stderr state for `output = stderr` background runs.
pub(super) struct BackgroundRunShared {
    id: u64,
    launch: StreamingScriptLaunch,
    started_at: String,
    stderr_segments: Vec<(ProcessTextStyle, String)>,
    stderr_bytes: usize,
    /// Once promoted to a process output tab (via the toast's "Show Output"
    /// button or the popover's "View stderr" row), subsequent stderr chunks
    /// stream directly into this tab.
    promoted_tab: Option<Rc<DocumentTab>>,
    /// Terminal status line (`--- <status> ---`) once the process finishes.
    finished_status: Option<String>,
    /// Whether the "wrote to stderr" warning toast has already been shown.
    stderr_toast_shown: bool,
    /// Local `HH:MM` timestamp recorded when stderr first arrived.
    stderr_time: Option<String>,
    cancel: Option<CancelHandle>,
    poll_source: Option<glib::SourceId>,
}

impl BackgroundRunShared {
    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn display_name(&self) -> String {
        self.launch.display_name.clone()
    }

    pub(super) fn stderr_time(&self) -> Option<String> {
        self.stderr_time.clone()
    }

    fn push_stderr_segment(&mut self, style: ProcessTextStyle, text: String) {
        if text.is_empty() {
            return;
        }
        self.stderr_bytes += text.len();
        if let Some((last_style, last_text)) = self.stderr_segments.last_mut()
            && *last_style == style
        {
            last_text.push_str(&text);
        } else {
            self.stderr_segments.push((style, text));
        }
        let limit = MAX_OPEN_BYTES as usize;
        while self.stderr_bytes > limit && !self.stderr_segments.is_empty() {
            let excess = self.stderr_bytes - limit;
            let first = &mut self.stderr_segments[0].1;
            if first.len() <= excess {
                self.stderr_bytes -= first.len();
                self.stderr_segments.remove(0);
            } else if let Some(cut) =
                process_stream::trim_head_to_limit(first, first.len() - excess)
            {
                first.drain(..cut);
                self.stderr_bytes -= cut;
                break;
            } else {
                break;
            }
        }
    }

    fn has_any_stderr(&self) -> bool {
        self.stderr_segments
            .iter()
            .any(|(_, text)| scripts::has_stderr_content(text))
    }

    #[cfg(test)]
    pub(super) fn dummy_for_test(id: u64, display_name: &str) -> Self {
        Self {
            id,
            launch: StreamingScriptLaunch {
                script_path: PathBuf::from("/test/bg.sh"),
                preset_name: None,
                display_name: display_name.to_string(),
                output_ext: None,
                args: Vec::new(),
                env: Vec::new(),
                context: scripts::InvocationContext {
                    current_file: None,
                    current_dir: None,
                    sandbox: crate::core::scripts::SandboxMode::None,
                    output: OutputMode::Stderr,
                },
            },
            started_at: "2026-01-01-120000".to_string(),
            stderr_segments: vec![(ProcessTextStyle::Stderr, "err\n".to_string())],
            stderr_bytes: 4,
            promoted_tab: None,
            finished_status: Some("Exited (1)".to_string()),
            stderr_toast_shown: true,
            stderr_time: Some("12:00".to_string()),
            cancel: None,
            poll_source: None,
        }
    }
}

/// A script running in the background (`output = none`) with no open output tab.
pub(super) struct BackgroundScriptRun {
    shared: Rc<RefCell<BackgroundRunShared>>,
}

impl BackgroundScriptRun {
    #[cfg(test)]
    pub(super) fn dummy_running_preset(id: u64, script_path: PathBuf, preset_name: String) -> Self {
        Self {
            shared: Rc::new(RefCell::new(BackgroundRunShared {
                id,
                launch: StreamingScriptLaunch {
                    script_path,
                    preset_name: Some(preset_name.clone()),
                    display_name: preset_name,
                    output_ext: None,
                    args: Vec::new(),
                    env: Vec::new(),
                    context: scripts::InvocationContext {
                        current_file: None,
                        current_dir: None,
                        sandbox: crate::core::scripts::SandboxMode::None,
                        output: OutputMode::Stderr,
                    },
                },
                started_at: "2026-01-01-120000".to_string(),
                stderr_segments: Vec::new(),
                stderr_bytes: 0,
                promoted_tab: None,
                finished_status: None,
                stderr_toast_shown: false,
                stderr_time: None,
                cancel: None,
                poll_source: None,
            })),
        }
    }

    #[cfg(test)]
    pub(super) fn display_name_for_test(&self) -> String {
        self.display_name()
    }

    #[cfg(test)]
    pub(super) fn script_path_for_test(&self) -> PathBuf {
        self.shared.borrow().launch.script_path.clone()
    }

    fn id(&self) -> u64 {
        self.shared.borrow().id
    }

    fn display_name(&self) -> String {
        self.shared.borrow().launch.display_name.clone()
    }

    fn preset_key(&self) -> Option<(PathBuf, String)> {
        let shared = self.shared.borrow();
        shared
            .launch
            .preset_name
            .as_ref()
            .map(|preset| (shared.launch.script_path.clone(), preset.clone()))
    }
}

impl Drop for BackgroundScriptRun {
    fn drop(&mut self) {
        let mut shared = self.shared.borrow_mut();
        if let Some(cancel) = shared.cancel.take() {
            cancel.cancel();
        }
        if let Some(source) = shared.poll_source.take() {
            source.remove();
        }
    }
}

impl AppWindow {
    /// Wire the Log, Rerun, and Stop buttons in `tab`'s status bar.
    pub(super) fn connect_process_bar_signals(this: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let Some(controls) = tab.status.process_controls() else {
            return;
        };
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            controls.log_button.connect_toggled(move |btn| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) {
                    tab.status.dismiss_process_log_error();
                    this.set_process_log_view_for(&tab, btn.is_active());
                }
            });
        }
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
            let clear_action = gio::SimpleAction::new("clear", None);
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            clear_action.connect_activate(move |_, _| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                    && tab.can_clear_process_output()
                {
                    tab.set_editor_text("");
                    this.update_status_for(&tab);
                }
            });
            tab.editor_context_actions.add_action(&clear_action);
        }
    }

    pub(super) fn set_process_log_view_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, active: bool) {
        if tab.process_log_active() == active {
            return;
        }
        if active && tab.markdown_active() {
            self.leave_markdown_preview_for(tab);
        }
        tab.set_process_log_active(active);
        if active {
            self.ensure_process_log_signals(tab);
        }
        let (has_log, log_severity) = tab
            .process
            .borrow()
            .as_ref()
            .map_or((false, ProcessLogSeverity::Normal), |p| {
                (p.has_log, p.log_severity)
            });
        tab.status
            .set_process_log_state(has_log, active, log_severity);
        self.sync_process_tab_chrome(tab);
        if self.is_active_tab(tab) {
            if active {
                if let Some(log) = tab.process_log_view() {
                    log.view.grab_focus();
                }
            } else {
                tab.editor_view.grab_focus();
            }
        }
    }

    fn ensure_process_log_signals(self: &Rc<Self>, tab: &Rc<DocumentTab>) {
        let Some(log) = tab.process_log_view() else {
            return;
        };
        if log.signals_connected.replace(true) {
            return;
        }
        super::search::sync_search_match_style(&log.search_context);
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            let weak_tab_visible = Rc::downgrade(tab);
            let context_menus = crate::ui::install_readonly_view_context_menu_with_clear(
                &log.view,
                &log.scroller,
                "Clear",
                true,
                move || {
                    weak_tab_visible
                        .upgrade()
                        .is_some_and(|t| t.is_process_running())
                },
                move || {
                    if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                        && tab.is_process_running()
                        && let Some(log) = tab.process_log_view()
                    {
                        log.buffer.set_text("");
                        this.update_status_for(&tab);
                    }
                },
            );
            for popover in &context_menus {
                Self::connect_popover_focus(
                    self,
                    popover.upcast_ref(),
                    self.focus_action_chosen.clone(),
                );
            }
            let _ = log.context_menus.set(context_menus);
        }
        {
            let weak = Rc::downgrade(self);
            log.view.connect_copy_clipboard(move |view| {
                if view.buffer().has_selection()
                    && let Some(this) = weak.upgrade()
                {
                    this.flash_copy_button();
                }
            });
            let focus = gtk::EventControllerFocus::new();
            let weak_tab = Rc::downgrade(tab);
            let source = log.view.downgrade();
            focus.connect_enter(move |_| {
                if let (Some(tab), Some(source)) = (weak_tab.upgrade(), source.upgrade()) {
                    tab.last_copy_view.set(Some(&source));
                }
            });
            log.view.add_controller(focus);
        }
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            log.buffer.connect_cursor_position_notify(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                    && tab.process_log_active()
                {
                    this.schedule_status_update_for(&tab);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            log.buffer.connect_has_selection_notify(move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                    && tab.process_log_active()
                {
                    this.schedule_status_update_for(&tab);
                }
            });
        }
        {
            let weak_tab = Rc::downgrade(tab);
            log.buffer.connect_mark_set(move |_, _, mark| {
                if matches!(mark.name().as_deref(), Some("insert" | "selection_bound"))
                    && let Some(tab) = weak_tab.upgrade()
                    && tab.process_log_active()
                    && tab.search_bar.is_search_mode()
                {
                    super::search::update_match_count_for(&tab);
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            log.search_context
                .connect_occurrences_count_notify(move |_| {
                    if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                        && tab.process_log_active()
                    {
                        super::search::update_match_count_for(&tab);
                        if this.is_active_tab(&tab) {
                            this.update_search_actions();
                        }
                    }
                });
        }
    }

    pub(super) fn any_streaming_script_running(&self) -> bool {
        self.tabs
            .borrow()
            .iter()
            .any(|tab| tab.is_process_running())
            || !self.running_bg_scripts.borrow().is_empty()
    }

    pub(super) fn running_streaming_script_presets(&self) -> Vec<(PathBuf, String)> {
        let mut keys: Vec<(PathBuf, String)> = self
            .tabs
            .borrow()
            .iter()
            .filter(|tab| tab.is_process_running())
            .filter_map(|tab| tab.process_script_preset_key())
            .collect();
        for run in self.running_bg_scripts.borrow().iter() {
            if let Some(key) = run.preset_key() {
                let canon = canonical_script_key(&key.0);
                if !keys
                    .iter()
                    .any(|(p, name)| canonical_script_key(p) == canon && name == &key.1)
                {
                    keys.push(key);
                }
            }
        }
        keys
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
        }) || self.running_bg_scripts.borrow().iter().any(|run| {
            run.preset_key()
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
            return true;
        }
        let mut stopped_bg = false;
        for run in self.running_bg_scripts.borrow().iter() {
            if run
                .preset_key()
                .is_some_and(|(p, name)| canonical_script_key(&p) == key && name == preset_name)
                && let Some(cancel) = run.shared.borrow().cancel.as_ref()
            {
                cancel.cancel();
                stopped_bg = true;
            }
        }
        if stopped_bg {
            self.refresh_pinned_scripts();
        }
        stopped_bg
    }

    pub(super) fn first_running_bg_script_name(&self) -> Option<String> {
        self.running_bg_scripts
            .borrow()
            .first()
            .map(BackgroundScriptRun::display_name)
    }

    pub(super) fn stop_all_background_scripts(&self) {
        self.running_bg_scripts.borrow_mut().clear();
        self.refresh_pinned_scripts();
    }

    pub(super) fn has_pending_stderr(&self) -> bool {
        !self.pending_stderr_runs.borrow().is_empty()
    }

    pub(super) fn register_pending_stderr(
        self: &Rc<Self>,
        shared: &Rc<RefCell<BackgroundRunShared>>,
    ) {
        let id = {
            let mut s = shared.borrow_mut();
            if s.stderr_time.is_none() {
                s.stderr_time = glib::DateTime::now_local()
                    .ok()
                    .and_then(|dt| dt.format("%H:%M").ok())
                    .map(|t| t.to_string());
            }
            s.id
        };
        {
            let mut pending = self.pending_stderr_runs.borrow_mut();
            if pending.iter().any(|entry| entry.borrow().id == id) {
                return;
            }
            const MAX_PENDING_STDERR: usize = 10;
            if pending.len() >= MAX_PENDING_STDERR {
                if let Some(pos) = pending
                    .iter()
                    .position(|entry| entry.borrow().finished_status.is_some())
                {
                    pending.remove(pos);
                } else {
                    pending.remove(0);
                }
            }
            pending.push(Rc::clone(shared));
        }
        self.refresh_pinned_scripts();
    }

    pub(super) fn dismiss_pending_stderr(&self, id: u64) {
        let removed = {
            let mut pending = self.pending_stderr_runs.borrow_mut();
            if let Some(pos) = pending.iter().position(|entry| entry.borrow().id == id) {
                pending.remove(pos);
                true
            } else {
                false
            }
        };
        if removed {
            self.refresh_pinned_scripts();
        }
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
        let launch = {
            let proc = tab.process.borrow();
            let Some(proc) = proc.as_ref() else {
                return;
            };
            if proc.running {
                return;
            }
            proc.launch.clone()
        };
        self.start_process_in_tab(tab, launch);
    }

    /// Launch a Run Script invocation (`output = mixed`, `stdout`, or `stderr`).
    ///
    /// - `OutputMode::Mixed`: opens (or reuses, for a named preset) a strictly
    ///   read-only process output tab and streams `stdout` + bold `stderr` live.
    /// - `OutputMode::Stdout`: opens (or reuses, for a named preset) a strictly
    ///   read-only process output tab streaming `stdout` live (omitting the
    ///   trailing status line), while routing `stderr` into the tab's streaming
    ///   **Log** view (`[log]`-prefixed lines appear neutrally without a toast;
    ///   unflagged lines tint **Log** yellow and show a warning toast).
    /// - `OutputMode::Stderr`: runs silently in the background, discarding
    ///   `stdout` and surfacing unflagged `stderr` via **Show Output** / **View stderr**.
    pub(super) fn launch_streaming_script(self: &Rc<Self>, launch: StreamingScriptLaunch) {
        if launch.context.output == OutputMode::Stderr {
            self.launch_background_script(launch);
            return;
        }
        let reuse_key = launch
            .preset_name
            .as_ref()
            .map(|preset| (canonical_script_key(&launch.script_path), preset.clone()));

        if let Some((ref canon, ref preset)) = reuse_key
            && let Some(existing) = self
                .tabs
                .borrow()
                .iter()
                .find(|tab| {
                    !tab.is_process_stderr_view()
                        && tab.process_script_preset_key().is_some_and(|(p, name)| {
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
            self.start_process_in_tab(&existing, launch);
            return;
        }

        let tab = self.acquire_process_tab(&launch.display_name);
        self.start_process_in_tab(&tab, launch);
    }

    fn acquire_process_tab(self: &Rc<Self>, display_name: &str) -> Rc<DocumentTab> {
        match self.try_active_tab() {
            Some(tab) if tab.is_empty_untitled() => tab,
            _ => {
                let sort_name = display_name.to_string();
                self.create_tab_with_key(|id| TabSortKey::for_name(&sort_name, id))
            }
        }
    }

    fn prepare_tab_for_process(&self, tab: &Rc<DocumentTab>) {
        if tab.markdown_active() {
            self.leave_markdown_preview_for(tab);
        }
        let is_new_process_tab = tab.process.borrow().is_none();
        if let Some(mut old) = tab.process.borrow_mut().take() {
            old.stop_and_cleanup();
        }
        *tab.doc.borrow_mut() = crate::core::document::Document::new();
        self.workspace.borrow_mut().sync_path(tab.id, None);
        *tab.untitled_name.borrow_mut() = None;
        tab.clear_process_log();
        tab.status
            .set_process_log_state(false, false, ProcessLogSeverity::Normal);
        tab.set_editor_text("");
        tab.reset_cursor_to_top();
        tab.flags.dirty.set(false);
        tab.flags.locked_read_only.set(true);
        tab.flags.read_only.set(true);
        tab.editor_view.set_editable(false);
        if is_new_process_tab {
            self.set_word_wrap_for(tab, false);
        }
        tab.sync_mode_menu();
    }

    fn launch_background_script(self: &Rc<Self>, launch: StreamingScriptLaunch) {
        if let Some(ref preset) = launch.preset_name
            && self.is_streaming_script_preset_running(&launch.script_path, preset)
        {
            return;
        }

        let cancel = CancelHandle::new();
        let worker_cancel = cancel.clone();
        let worker_launch = launch.clone();
        let (sender, receiver) = mpsc::channel::<StreamEvent>();

        let spawn_result = thread::Builder::new()
            .name("based-script-bg".into())
            .spawn(move || {
                scripts::run_streaming_script(
                    &worker_launch.script_path,
                    &worker_launch.args,
                    &worker_launch.env,
                    &worker_launch.context,
                    &worker_cancel,
                    |event| {
                        // Discard stdout chunks; forward stderr chunks and
                        // terminal status events for lazy stderr logging.
                        if !matches!(
                            event,
                            StreamEvent::Chunk {
                                is_stderr: false,
                                ..
                            }
                        ) {
                            let _ = sender.send(event);
                        }
                    },
                );
            });

        let display_name = launch.display_name.clone();
        if let Err(err) = spawn_result {
            self.toast(
                ToastKind::Error,
                &format!("“{display_name}” failed to start: {err}"),
            );
            return;
        }

        let run_id = self.next_bg_script_id.get();
        self.next_bg_script_id.set(run_id.wrapping_add(1));

        let started_at = current_start_timestamp();
        let shared = Rc::new(RefCell::new(BackgroundRunShared {
            id: run_id,
            launch,
            started_at,
            stderr_segments: Vec::new(),
            stderr_bytes: 0,
            promoted_tab: None,
            finished_status: None,
            stderr_toast_shown: false,
            stderr_time: None,
            cancel: Some(cancel),
            poll_source: None,
        }));

        let weak_win = Rc::downgrade(self);
        let poll_shared = Rc::clone(&shared);
        let mut stderr_classifier = StderrLineClassifier::new();
        let poll_source = glib::timeout_add_local(Duration::from_millis(35), move || {
            let Some(this) = weak_win.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let mut segments: Vec<(ProcessTextStyle, String)> = Vec::new();
            let mut has_new_warning = false;
            let mut finished: Option<(String, Option<String>)> = None;

            let mut push_classified = |line: process_stream::StderrLine| {
                let style = if line.is_log {
                    ProcessTextStyle::Stdout
                } else {
                    if scripts::has_stderr_content(&line.text) {
                        has_new_warning = true;
                    }
                    ProcessTextStyle::Stderr
                };
                if let Some((last_style, last_text)) = segments.last_mut()
                    && *last_style == style
                {
                    last_text.push_str(&line.text);
                } else {
                    segments.push((style, line.text));
                }
            };

            loop {
                match receiver.try_recv() {
                    Ok(StreamEvent::Chunk { text, .. }) => {
                        for line in stderr_classifier.push(&text) {
                            push_classified(line);
                        }
                    }
                    Ok(StreamEvent::Exited {
                        code,
                        signal,
                        stopped,
                    }) => {
                        if let Some(tail) = stderr_classifier.flush() {
                            push_classified(tail);
                        }
                        let status_line = StreamEvent::exit_summary(code, signal, stopped);
                        let error_toast = if stopped || (code == Some(0) && signal.is_none()) {
                            None
                        } else if let Some(sig) = signal {
                            Some(format!("“{display_name}” terminated by signal {sig}"))
                        } else if let Some(code) = code {
                            Some(format!("“{display_name}” exited with status {code}"))
                        } else {
                            Some(format!("“{display_name}” exited abnormally"))
                        };
                        finished = Some((status_line, error_toast));
                        break;
                    }
                    Ok(StreamEvent::Error(msg)) => {
                        if let Some(tail) = stderr_classifier.flush() {
                            push_classified(tail);
                        }
                        has_new_warning = true;
                        segments.push((ProcessTextStyle::Stderr, format!("Error: {msg}\n")));
                        finished = Some((
                            "Failed".to_string(),
                            Some(format!("“{display_name}” failed: {msg}")),
                        ));
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if let Some(tail) = stderr_classifier.flush() {
                            push_classified(tail);
                        }
                        finished = Some((
                            "Exited".to_string(),
                            Some(format!("“{display_name}” exited abnormally")),
                        ));
                        break;
                    }
                }
            }

            let promoted_tab = poll_shared.borrow().promoted_tab.clone();
            if let Some(tab) = promoted_tab {
                for (style, text) in segments {
                    tab.append_process_text(&text, style);
                }
                if let Some((status_line, _)) = finished {
                    append_status_line(&tab, &status_line);
                    if let Some(proc) = tab.process.borrow_mut().as_mut() {
                        proc.running = false;
                        proc.cancel = None;
                        proc.poll_source = None;
                    }
                    {
                        let mut s = poll_shared.borrow_mut();
                        s.finished_status = Some(status_line);
                        s.cancel = None;
                        s.poll_source = None;
                    }
                    tab.status.set_process_controls(true, false, true);
                    this.sync_process_tab_chrome(&tab);
                    this.refresh_pinned_scripts();
                    return glib::ControlFlow::Break;
                }
                return glib::ControlFlow::Continue;
            }

            // Still running in the background (no output tab opened yet).
            let mut show_warning_toast = false;
            if !segments.is_empty() {
                let mut s = poll_shared.borrow_mut();
                for (style, text) in segments {
                    s.push_stderr_segment(style, text);
                }
                if has_new_warning && !s.stderr_toast_shown {
                    s.stderr_toast_shown = true;
                    show_warning_toast = true;
                }
            }

            if let Some((status_line, error_toast)) = finished {
                let has_stderr = {
                    let mut s = poll_shared.borrow_mut();
                    s.finished_status = Some(status_line);
                    s.cancel = None;
                    // Clear poll_source before removing so Drop does not remove
                    // the currently executing timeout source.
                    s.poll_source = None;
                    s.has_any_stderr()
                };
                {
                    let mut runs = this.running_bg_scripts.borrow_mut();
                    if let Some(pos) = runs.iter().position(|run| run.id() == run_id) {
                        runs.remove(pos);
                    }
                }
                this.refresh_pinned_scripts();
                if let Some(msg) = error_toast {
                    if has_stderr {
                        this.register_pending_stderr(&poll_shared);
                        this.show_stderr_toast(ToastKind::Error, &msg, Rc::clone(&poll_shared));
                    } else {
                        this.toast(ToastKind::Error, &msg);
                    }
                } else if show_warning_toast {
                    this.register_pending_stderr(&poll_shared);
                    this.show_stderr_toast(
                        ToastKind::Warning,
                        &format!("“{display_name}” wrote to stderr"),
                        Rc::clone(&poll_shared),
                    );
                }
                return glib::ControlFlow::Break;
            }

            if show_warning_toast {
                this.register_pending_stderr(&poll_shared);
                this.show_stderr_toast(
                    ToastKind::Warning,
                    &format!("“{display_name}” wrote to stderr"),
                    Rc::clone(&poll_shared),
                );
            }
            glib::ControlFlow::Continue
        });

        shared.borrow_mut().poll_source = Some(poll_source);
        self.running_bg_scripts
            .borrow_mut()
            .push(BackgroundScriptRun { shared });
        self.refresh_pinned_scripts();
    }

    fn show_stderr_toast(
        self: &Rc<Self>,
        kind: ToastKind,
        message: &str,
        shared: Rc<RefCell<BackgroundRunShared>>,
    ) {
        let toast = crate::ui::toast::new(kind, message);
        toast.set_priority(adw::ToastPriority::High);
        toast.set_button_label(Some("Show Output"));
        let holder = Rc::new(RefCell::new(Some(shared)));
        {
            let weak_win = Rc::downgrade(self);
            let holder = Rc::clone(&holder);
            toast.connect_button_clicked(move |_| {
                if let (Some(this), Some(shared)) = (weak_win.upgrade(), holder.borrow_mut().take())
                {
                    this.promote_background_script(&shared);
                }
            });
        }
        {
            let holder = Rc::clone(&holder);
            toast.connect_dismissed(move |_| {
                holder.borrow_mut().take();
            });
        }
        #[cfg(test)]
        {
            *self.last_toast.borrow_mut() = Some(toast.clone());
        }
        self.toast_overlay.add_toast(toast);
    }

    fn show_tab_log_toast(self: &Rc<Self>, kind: ToastKind, message: &str, tab: &Rc<DocumentTab>) {
        let toast = crate::ui::toast::new(kind, message);
        toast.set_priority(adw::ToastPriority::High);
        toast.set_button_label(Some("Show Log"));
        let weak_win = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        toast.connect_button_clicked(move |_| {
            let (Some(this), Some(tab)) = (weak_win.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            let still_open = this.tabs.borrow().iter().any(|t| Rc::ptr_eq(t, &tab));
            if still_open {
                this.tab_view.set_selected_page(tab.page());
                this.set_process_log_view_for(&tab, true);
            }
        });
        #[cfg(test)]
        {
            *self.last_toast.borrow_mut() = Some(toast.clone());
        }
        self.toast_overlay.add_toast(toast);
    }

    /// Open a read-only process output tab for a background (`output = stderr`)
    /// script that wrote to stderr, seeding it with all buffered stderr and
    /// streaming any further stderr live if the script is still running.
    pub(super) fn promote_background_script(
        self: &Rc<Self>,
        shared: &Rc<RefCell<BackgroundRunShared>>,
    ) {
        if let Some(existing) = shared.borrow().promoted_tab.clone() {
            self.tab_view.set_selected_page(existing.page());
            existing.editor_view.grab_focus();
            return;
        }

        let (run_id, launch, started_at, buffered_stderr, finished_status, cancel, poll_source) = {
            let mut s = shared.borrow_mut();
            s.stderr_bytes = 0;
            (
                s.id,
                s.launch.clone(),
                s.started_at.clone(),
                std::mem::take(&mut s.stderr_segments),
                s.finished_status.clone(),
                s.cancel.take(),
                s.poll_source.take(),
            )
        };

        // Remove from `pending_stderr_runs` and `running_bg_scripts` now that
        // the output tab is opening and owns `cancel` and `poll_source`.
        {
            let mut pending = self.pending_stderr_runs.borrow_mut();
            if let Some(pos) = pending.iter().position(|entry| entry.borrow().id == run_id) {
                pending.remove(pos);
            }
        }
        {
            let mut runs = self.running_bg_scripts.borrow_mut();
            if let Some(pos) = runs.iter().position(|run| run.id() == run_id) {
                runs.remove(pos);
            }
        }

        // Reuse an existing finished stderr tab for the same named preset if one exists.
        let reuse_key = launch
            .preset_name
            .as_ref()
            .map(|preset| (canonical_script_key(&launch.script_path), preset.clone()));
        let tab = reuse_key
            .and_then(|(canon, preset)| {
                self.tabs
                    .borrow()
                    .iter()
                    .find(|tab| {
                        tab.is_process_stderr_view()
                            && !tab.is_process_running()
                            && tab.process_script_preset_key().is_some_and(|(p, name)| {
                                canonical_script_key(&p) == canon && name == preset
                            })
                    })
                    .cloned()
            })
            .unwrap_or_else(|| self.acquire_process_tab(&launch.display_name));

        self.prepare_tab_for_process(&tab);
        for (style, text) in buffered_stderr {
            tab.append_process_text(&text, style);
        }

        let running = finished_status.is_none();
        if let Some(ref status_line) = finished_status {
            append_status_line(&tab, status_line);
        }

        *tab.process.borrow_mut() = Some(ProcessTabState {
            launch,
            started_at,
            is_stderr_view: true,
            running,
            has_log: false,
            log_severity: ProcessLogSeverity::Normal,
            cancel,
            poll_source,
        });
        shared.borrow_mut().promoted_tab = Some(tab.clone());
        tab.status.set_process_controls(true, running, true);
        self.update_title_for(&tab);
        self.tab_view.set_selected_page(tab.page());
        self.sync_process_tab_chrome(&tab);
        self.refresh_pinned_scripts();
        tab.editor_view.grab_focus();
    }

    fn start_process_in_tab(self: &Rc<Self>, tab: &Rc<DocumentTab>, launch: StreamingScriptLaunch) {
        self.prepare_tab_for_process(tab);

        let started_at = current_start_timestamp();
        let separate_stderr = launch.context.output == OutputMode::Stdout;
        let display_name = launch.display_name.clone();

        let cancel = CancelHandle::new();
        let worker_cancel = cancel.clone();
        let worker_launch = launch.clone();
        let (sender, receiver) = mpsc::channel::<StreamEvent>();

        let spawn_result = thread::Builder::new()
            .name("based-script-stream".into())
            .spawn(move || {
                scripts::run_streaming_script(
                    &worker_launch.script_path,
                    &worker_launch.args,
                    &worker_launch.env,
                    &worker_launch.context,
                    &worker_cancel,
                    |event| {
                        let _ = sender.send(event);
                    },
                );
            });

        if let Err(err) = spawn_result {
            let mut has_log = false;
            let mut log_severity = ProcessLogSeverity::Normal;
            if separate_stderr {
                tab.append_process_log_text(
                    &format!("Error: could not spawn worker thread: {err}\n"),
                    ProcessTextStyle::Stderr,
                );
                append_log_status_line(tab, "Failed to start");
                has_log = true;
                log_severity = ProcessLogSeverity::Error;
            } else {
                tab.append_process_text(
                    &format!("Error: could not spawn worker thread: {err}\n"),
                    ProcessTextStyle::Stderr,
                );
                append_status_line(tab, "Failed to start");
            }
            *tab.process.borrow_mut() = Some(ProcessTabState {
                launch,
                started_at,
                is_stderr_view: false,
                running: false,
                has_log,
                log_severity,
                cancel: None,
                poll_source: None,
            });
            tab.status.set_process_controls(true, false, true);
            tab.status
                .set_process_log_state(has_log, false, log_severity);
            self.update_title_for(tab);
            self.tab_view.set_selected_page(tab.page());
            if separate_stderr {
                self.set_process_log_view_for(tab, true);
                tab.status.warn_process_log_error("Failed to start");
            } else {
                self.sync_process_tab_chrome(tab);
            }
            return;
        }

        let weak_win = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let mut stderr_classifier = StderrLineClassifier::new();
        let mut stderr_toast_shown = false;
        let poll_source = glib::timeout_add_local(Duration::from_millis(35), move || {
            let (Some(this), Some(tab)) = (weak_win.upgrade(), weak_tab.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            let mut segments: Vec<(ProcessTextStyle, String)> = Vec::new();
            let mut log_segments: Vec<(ProcessTextStyle, String)> = Vec::new();
            let mut has_new_warning = false;
            let mut finished: Option<(String, Option<String>)> = None;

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

            let mut push_log_line = |line: process_stream::StderrLine| {
                let style = if line.is_log {
                    ProcessTextStyle::Stdout
                } else {
                    if scripts::has_stderr_content(&line.text) {
                        has_new_warning = true;
                    }
                    ProcessTextStyle::Stderr
                };
                push_seg(&mut log_segments, style, line.text);
            };

            loop {
                match receiver.try_recv() {
                    Ok(StreamEvent::Chunk { text, is_stderr }) => {
                        if separate_stderr && is_stderr {
                            for line in stderr_classifier.push(&text) {
                                push_log_line(line);
                            }
                        } else {
                            let style = if is_stderr {
                                ProcessTextStyle::Stderr
                            } else {
                                ProcessTextStyle::Stdout
                            };
                            push_seg(&mut segments, style, text);
                        }
                    }
                    Ok(StreamEvent::Exited {
                        code,
                        signal,
                        stopped,
                    }) => {
                        if separate_stderr && let Some(tail) = stderr_classifier.flush() {
                            push_log_line(tail);
                        }
                        let status_line = StreamEvent::exit_summary(code, signal, stopped);
                        let error_toast = if stopped || (code == Some(0) && signal.is_none()) {
                            None
                        } else if let Some(sig) = signal {
                            Some(format!("“{display_name}” terminated by signal {sig}"))
                        } else if let Some(code) = code {
                            Some(format!("“{display_name}” exited with status {code}"))
                        } else {
                            Some(format!("“{display_name}” exited abnormally"))
                        };
                        finished = Some((status_line, error_toast));
                        break;
                    }
                    Ok(StreamEvent::Error(msg)) => {
                        if separate_stderr {
                            if let Some(tail) = stderr_classifier.flush() {
                                push_log_line(tail);
                            }
                            has_new_warning = true;
                            push_seg(
                                &mut log_segments,
                                ProcessTextStyle::Stderr,
                                format!("Error: {msg}\n"),
                            );
                        } else {
                            push_seg(
                                &mut segments,
                                ProcessTextStyle::Stderr,
                                format!("Error: {msg}\n"),
                            );
                        }
                        finished = Some((
                            "Failed".to_string(),
                            Some(format!("“{display_name}” failed: {msg}")),
                        ));
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if separate_stderr && let Some(tail) = stderr_classifier.flush() {
                            push_log_line(tail);
                        }
                        finished = Some((
                            "Exited".to_string(),
                            Some(format!("“{display_name}” exited abnormally")),
                        ));
                        break;
                    }
                }
            }

            for (style, text) in segments {
                tab.append_process_text(&text, style);
            }

            if separate_stderr {
                let appended_log = !log_segments.is_empty();
                for (style, text) in log_segments {
                    tab.append_process_log_text(&text, style);
                }
                if appended_log {
                    this.ensure_process_log_signals(&tab);
                    if tab.process_log_active() {
                        this.schedule_status_update_for(&tab);
                    }
                }

                let is_error_exit = finished
                    .as_ref()
                    .is_some_and(|(_, err_toast)| err_toast.is_some());
                let (has_log, log_severity) = {
                    let mut proc_ref = tab.process.borrow_mut();
                    if let Some(proc) = proc_ref.as_mut() {
                        if appended_log {
                            proc.has_log = true;
                        }
                        if is_error_exit {
                            proc.log_severity = ProcessLogSeverity::Error;
                        } else if has_new_warning && proc.log_severity == ProcessLogSeverity::Normal
                        {
                            proc.log_severity = ProcessLogSeverity::Warning;
                        }
                        (proc.has_log, proc.log_severity)
                    } else {
                        (false, ProcessLogSeverity::Normal)
                    }
                };

                if has_log {
                    tab.status
                        .set_process_log_state(true, tab.process_log_active(), log_severity);
                }

                let is_active = this.is_active_tab(&tab);
                if let Some((ref status_text, ref error_toast)) = finished {
                    if has_log {
                        append_log_status_line(&tab, status_text);
                    }
                    if let Some(msg) = error_toast {
                        if has_log {
                            if is_active {
                                if tab.editor_buffer.char_count() == 0 {
                                    this.set_process_log_view_for(&tab, true);
                                }
                                tab.status.warn_process_log_error(status_text);
                            } else {
                                this.show_tab_log_toast(ToastKind::Error, msg, &tab);
                            }
                        } else {
                            this.toast(ToastKind::Error, msg);
                        }
                    } else if has_new_warning && !stderr_toast_shown {
                        stderr_toast_shown = true;
                        if !is_active {
                            this.show_tab_log_toast(
                                ToastKind::Warning,
                                &format!("“{display_name}” wrote to stderr"),
                                &tab,
                            );
                        }
                    }
                } else if has_new_warning && !stderr_toast_shown {
                    stderr_toast_shown = true;
                    if !is_active {
                        this.show_tab_log_toast(
                            ToastKind::Warning,
                            &format!("“{display_name}” wrote to stderr"),
                            &tab,
                        );
                    }
                }
            }

            if let Some((status_text, _)) = finished {
                if !separate_stderr {
                    append_status_line(&tab, &status_text);
                }
                if let Some(proc) = tab.process.borrow_mut().as_mut() {
                    proc.running = false;
                    proc.cancel = None;
                    proc.poll_source = None;
                }
                tab.status.set_process_controls(true, false, true);
                this.sync_process_tab_chrome(&tab);
                this.refresh_pinned_scripts();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });

        *tab.process.borrow_mut() = Some(ProcessTabState {
            launch,
            started_at,
            is_stderr_view: false,
            running: true,
            has_log: false,
            log_severity: ProcessLogSeverity::Normal,
            cancel: Some(cancel),
            poll_source: Some(poll_source),
        });
        tab.status.set_process_controls(true, true, true);
        tab.status
            .set_process_log_state(false, false, ProcessLogSeverity::Normal);
        self.update_title_for(tab);
        self.tab_view.set_selected_page(tab.page());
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

fn current_start_timestamp() -> String {
    glib::DateTime::now_local()
        .ok()
        .and_then(|dt| dt.format("%Y-%m-%d-%H%M%S").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "output".to_string())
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

/// Append a dimmed `--- <status> ---` line at the end of a tab's `Log` view.
fn append_log_status_line(tab: &DocumentTab, status: &str) {
    let text = tab.process_log_text();
    let prefix = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    tab.append_process_log_text(
        &format!("{prefix}--- {status} ---\n"),
        ProcessTextStyle::Status,
    );
}
