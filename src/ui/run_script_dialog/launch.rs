use std::path::PathBuf;

use adw::prelude::*;
use gtk::glib;

use crate::core::scripts::InvocationContext;
use crate::ui::dialogs::{self, Response};

/// Resolved invocation for a Run Script execution, handled by `AppWindow`'s
/// unified streaming runner (`output = mixed`, `stdout`, or `stderr`).
#[derive(Clone, Debug)]
pub struct StreamingScriptLaunch {
    pub script_path: PathBuf,
    pub preset_name: Option<String>,
    pub display_name: String,
    pub output_ext: Option<String>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub context: InvocationContext,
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
