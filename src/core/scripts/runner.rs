//! Script invocation building, sandboxed command construction and streaming
//! process execution with cooperative cancellation.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use super::{FieldValue, InvocationContext, SandboxMode, ScriptMetadata, is_executable_file};
use crate::core::process::{SandboxBuildError, build_sandboxed_command, find_in_path};
use crate::core::process_stream::{StreamEvent, run_streaming_prepared};

/// Cooperative cancellation handle for a running script.
#[derive(Clone, Default)]
pub struct CancelHandle {
    cancelled: Arc<AtomicBool>,
}

impl CancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

/// Check whether `bwrap` (bubblewrap) is installed and able to create a
/// user/mount namespace in this environment. Cached once per process.
pub fn bwrap_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let Some(bwrap) = find_in_path("bwrap") else {
            return false;
        };
        Command::new(bwrap)
            .args([
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--",
                "/bin/true",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// Split a `list` field's raw text into individual items (newline or comma separated).
pub fn parse_list_items(raw: &str) -> Vec<String> {
    raw.split(['\n', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// Build CLI arguments and `BASED_*` environment variables for a script run.
pub fn build_invocation(
    metadata: &ScriptMetadata,
    values: &[(String, FieldValue)],
    context: &InvocationContext,
) -> (Vec<String>, Vec<(String, String)>) {
    let value_map: BTreeMap<&str, &FieldValue> =
        values.iter().map(|(k, v)| (k.as_str(), v)).collect();

    let mut flag_args = Vec::new();
    let mut positional_args = Vec::new();
    let mut env_vars = Vec::new();

    for field in &metadata.fields {
        let Some(value) = value_map.get(field.id.as_str()) else {
            continue;
        };

        let env_key = input_env_key(&field.id);
        match value {
            FieldValue::Text(text) => {
                env_vars.push((env_key, text.clone()));
                if !text.is_empty() {
                    if let Some(ref arg) = field.arg {
                        push_flag_value(&mut flag_args, arg, text);
                    } else if field.positional {
                        positional_args.push(text.clone());
                    }
                }
            }
            FieldValue::Int(n) => {
                let s = n.to_string();
                env_vars.push((env_key, s.clone()));
                if let Some(ref arg) = field.arg {
                    push_flag_value(&mut flag_args, arg, &s);
                } else if field.positional {
                    positional_args.push(s);
                }
            }
            FieldValue::Bool(b) => {
                env_vars.push((env_key, if *b { "1" } else { "0" }.to_string()));
                if *b {
                    if let Some(ref arg) = field.arg {
                        flag_args.push(arg.clone());
                    } else if field.positional {
                        positional_args.push("true".to_string());
                    }
                }
            }
            FieldValue::List(items) => {
                let cleaned: Vec<String> = items
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect();
                env_vars.push((env_key, cleaned.join("\n")));
                for item in cleaned {
                    if let Some(ref arg) = field.arg {
                        push_flag_value(&mut flag_args, arg, &item);
                    } else if field.positional {
                        positional_args.push(item);
                    }
                }
            }
            FieldValue::Paths { include, exclude } => {
                let cleaned_include: Vec<String> =
                    include.iter().filter(|s| !s.is_empty()).cloned().collect();
                env_vars.push((env_key.clone(), cleaned_include.join("\n")));
                for item in cleaned_include {
                    if let Some(ref arg) = field.arg {
                        push_flag_value(&mut flag_args, arg, &item);
                    } else if field.positional {
                        positional_args.push(item);
                    }
                }
                if field.excludes {
                    let cleaned_exclude: Vec<String> = exclude
                        .iter()
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                        .collect();
                    env_vars.push((format!("{env_key}_EXCLUDE"), cleaned_exclude.join("\n")));
                    if let Some(ref exclude_arg) = field.exclude_arg {
                        for item in cleaned_exclude {
                            push_flag_value(&mut flag_args, exclude_arg, &item);
                        }
                    }
                }
            }
        }
    }

    if let Some(ref file) = context.current_file {
        env_vars.push((
            "BASED_CURRENT_FILE".to_string(),
            file.to_string_lossy().into_owned(),
        ));
    }
    if let Some(ref dir) = context.current_dir {
        env_vars.push((
            "BASED_CURRENT_DIR".to_string(),
            dir.to_string_lossy().into_owned(),
        ));
    }
    env_vars.push((
        "BASED_SANDBOX".to_string(),
        context.sandbox.as_env_str().to_string(),
    ));
    env_vars.push((
        "BASED_OUTPUT".to_string(),
        context.output.as_env_str().to_string(),
    ));
    if let SandboxMode::WritableDir(ref dir) = context.sandbox {
        env_vars.push((
            "BASED_WRITABLE_DIR".to_string(),
            dir.to_string_lossy().into_owned(),
        ));
    }

    flag_args.extend(positional_args);
    (flag_args, env_vars)
}

fn push_flag_value(args: &mut Vec<String>, flag: &str, value: &str) {
    if flag.ends_with('=') {
        args.push(format!("{flag}{value}"));
    } else {
        args.push(flag.to_string());
        args.push(value.to_string());
    }
}

pub(super) fn input_env_key(id: &str) -> String {
    format!("BASED_INPUT_{}", id.to_ascii_uppercase().replace('-', "_"))
}

/// Build the `std::process::Command` for running `script_path` under `sandbox`.
pub fn build_command(
    script_path: &Path,
    args: &[String],
    env_vars: &[(String, String)],
    context: &InvocationContext,
) -> Result<Command, String> {
    if !is_executable_file(script_path) {
        return Err(format!(
            "{} does not have execute permission.\n\nRun chmod +x on it first.",
            script_path.display()
        ));
    }

    let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let mut cmd = build_sandboxed_command(script_path.as_os_str(), &os_args, &context.sandbox)
        .map_err(|err| match err {
            SandboxBuildError::MissingSandboxTool => {
                "bubblewrap (bwrap) was not found in PATH. Install it or choose No Sandbox."
                    .to_string()
            }
            SandboxBuildError::InvalidWritableDir(dir) => {
                format!("{} is not an existing directory.", dir.display())
            }
        })?;

    if let Some(ref dir) = context.current_dir
        && dir.is_dir()
    {
        cmd.current_dir(dir);
    }
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"BASED_INPUT_")
            || matches!(
                key.to_str(),
                Some(
                    "BASED_CURRENT_FILE"
                        | "BASED_CURRENT_DIR"
                        | "BASED_SANDBOX"
                        | "BASED_OUTPUT"
                        | "BASED_WRITABLE_DIR"
                )
            )
        {
            cmd.env_remove(key);
        }
    }
    for (k, v) in env_vars {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    Ok(cmd)
}

/// Execute `script_path` on the current thread (call from a dedicated worker
/// thread), streaming merged sanitized `stdout`/`stderr` chunks to `on_event`
/// until the process exits or `cancel` is triggered.
pub fn run_streaming_script(
    script_path: &Path,
    args: &[String],
    env_vars: &[(String, String)],
    context: &InvocationContext,
    cancel: &CancelHandle,
    mut on_event: impl FnMut(StreamEvent),
) {
    if cancel.is_cancelled() {
        on_event(StreamEvent::Exited {
            code: None,
            signal: None,
            stopped: true,
        });
        return;
    }
    let cmd = match build_command(script_path, args, env_vars, context) {
        Ok(cmd) => cmd,
        Err(err) => {
            on_event(StreamEvent::Error(err));
            return;
        }
    };
    run_streaming_prepared(cmd, cancel, on_event);
}
