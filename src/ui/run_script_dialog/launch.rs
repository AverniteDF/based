use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;

use crate::core::scripts::{
    self, CancelHandle, FieldValue, InvocationContext, ScriptDocument, ScriptMetadata,
    ScriptOutput, ScriptRunError,
};
use crate::ui::dialogs::{self, Response};

/// Identity and context for a finished `output = buffered` script run, used to
/// surface any captured `stderr` in a read-only output tab.
#[derive(Clone, Debug)]
pub struct BufferedScriptMeta {
    pub script_path: PathBuf,
    pub preset_name: Option<String>,
    pub display_name: String,
    pub context: InvocationContext,
}

/// Resolved invocation for a script declaring `output = stream` or `output = none`,
/// handled by `AppWindow`'s streaming/background runner.
#[derive(Clone, Debug)]
pub struct StreamingScriptLaunch {
    pub script_path: PathBuf,
    pub preset_name: Option<String>,
    pub display_name: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub context: InvocationContext,
}

/// The document is `Some` for `output = buffered` scripts.
pub(super) type ScriptCompletion = Result<(Option<ScriptDocument>, ScriptOutput), ScriptRunError>;

pub(in crate::ui) fn run(
    path: PathBuf,
    metadata: &ScriptMetadata,
    values: &[(String, FieldValue)],
    context: InvocationContext,
    complete: impl FnOnce(ScriptCompletion) + 'static,
) -> CancelHandle {
    let (args, env) = scripts::build_invocation(metadata, values, &context);
    let cancel = CancelHandle::new();
    let worker_cancel = cancel.clone();
    let worker_path = path.clone();
    let output_ext = metadata.output_ext.clone();
    let output_mode = context.output;
    let (sender, receiver) = mpsc::channel();

    // A user script can run indefinitely; keep it off the shared GIO thread pool.
    let worker = thread::Builder::new()
        .name("based-script".into())
        .spawn(move || {
            let result = scripts::run_script(&worker_path, &args, &env, &context, &worker_cancel);
            let _ = sender.send(result);
        });
    if let Err(error) = worker {
        glib::idle_add_local_once(move || {
            complete(Err(ScriptRunError::SpawnFailed(error.to_string())))
        });
        return cancel;
    }

    let mut complete = Some(complete);
    glib::timeout_add_local(Duration::from_millis(25), move || {
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => Err(ScriptRunError::SpawnFailed(
                "The script worker stopped unexpectedly.".into(),
            )),
        };
        let result = result.map(|mut output| {
            let document = output_mode.take_document(&mut output, || {
                let timestamp = glib::DateTime::now_local()
                    .ok()
                    .and_then(|dt| dt.format("%Y-%m-%d-%H%M%S").ok())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "output".to_string());
                scripts::format_output_filename(&path, &output_ext, &timestamp)
            });
            (document, output)
        });
        complete.take().expect("completion runs once")(result);
        glib::ControlFlow::Break
    });
    cancel
}

/// Ask before an unsandboxed run. When `offer_trust` is set, the dialog
/// carries an unchecked "Don't ask again for this preset" checkbox and the
/// callback receives whether it was ticked; otherwise it receives `false`.
pub(super) fn confirm_unsandboxed(
    parent: &impl glib::prelude::IsA<gtk::Widget>,
    offer_trust: bool,
    confirmed: impl FnOnce(bool) + 'static,
) {
    let dialog = dialogs::build(
        "Run without a sandbox?",
        "This script will run with your normal permissions and can read or change files. Only continue if you trust it.",
        &[
            Response::new("cancel", "Cancel"),
            Response::destructive("run", "Run Without Sandbox"),
        ],
        "cancel",
        "cancel",
    );
    let trust_check = offer_trust.then(|| {
        let check = gtk::CheckButton::with_label("Don't ask again for this preset");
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
