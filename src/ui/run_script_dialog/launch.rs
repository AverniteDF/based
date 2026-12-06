use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gtk::glib;

use crate::core::scripts::{
    self, CancelHandle, FieldValue, InvocationContext, ScriptMetadata, ScriptOutput, ScriptRunError,
};
use crate::ui::dialogs::{self, Response};

pub(super) type ScriptCompletion = Result<(String, ScriptOutput), ScriptRunError>;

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
        let result = result.map(|output| {
            let timestamp = glib::DateTime::now_local()
                .ok()
                .and_then(|dt| dt.format("%Y-%m-%d-%H%M%S").ok())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "output".to_string());
            (
                scripts::format_output_filename(&path, &output_ext, &timestamp),
                output,
            )
        });
        complete.take().expect("completion runs once")(result);
        glib::ControlFlow::Break
    });
    cancel
}

pub(super) fn confirm_unsandboxed(
    parent: &impl glib::prelude::IsA<gtk::Widget>,
    run: impl FnOnce() + 'static,
) {
    dialogs::ask(
        parent,
        "Run without a sandbox?",
        "This script will run with your normal permissions and can read or change your files. Only continue if you trust it.",
        &[
            Response::new("cancel", "Cancel"),
            Response::destructive("run", "Run Without Sandbox"),
        ],
        "cancel",
        "cancel",
        move |response| {
            if response == "run" {
                run();
            }
        },
    );
}
