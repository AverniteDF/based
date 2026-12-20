//! GTK-free Run Script launch planning, trust checks, dependency messages and
//! sandbox/path warning policy.

use std::path::{Path, PathBuf};

use super::{
    DiscoveredScript, FieldValue, FormEvaluation, InvocationContext, SandboxDefault, SandboxMode,
    ScriptMetadata, build_invocation, evaluate, resolve_existing_path, trusted_content_hash,
    validate_paths,
};
use crate::core::script_state::{self, ScriptDialogState};

/// Human-readable warning when a script is missing one or more declared
/// companion dependency files next to it.
pub fn missing_dependency_message(files: &[String]) -> Option<String> {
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

/// True when the active form has a non-empty `writable` output folder but the
/// sandbox mode is Read-Only, so running would be rejected. Inactive (hidden or
/// disabled) fields are absent from `form.values`, matching the launch-time
/// validation in `validate_paths`.
pub fn sandbox_needs_write_warning(
    bwrap_ok: bool,
    sandbox: SandboxDefault,
    metadata: &ScriptMetadata,
    form: &FormEvaluation,
) -> bool {
    bwrap_ok
        && sandbox == SandboxDefault::ReadOnly
        && metadata
            .fields
            .iter()
            .filter(|field| field.writable)
            .any(|field| {
                form.values.iter().any(|(id, value)| {
                    id == &field.id && matches!(value, FieldValue::Text(text) if !text.is_empty())
                })
            })
}

/// True when an active `writable` output folder resolves to an existing
/// directory outside `allowed`, so running in WritableDir mode would be
/// rejected. Destinations that do not resolve to an existing folder are not
/// this mismatch; they fail with their own diagnostic at launch.
pub fn writable_dest_outside_allowed(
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
                    && matches!(value, FieldValue::Text(text)
                    if !text.is_empty()
                        && resolve_existing_path(text, base, home).is_some_and(|resolved| {
                            resolved.is_dir() && !resolved.starts_with(&allowed)
                        }))
            })
        })
}

/// Return recent writable folders when the feature is enabled, omitting
/// `current` if it is already selected.
pub fn recent_writable_dirs(
    show: bool,
    current: Option<&Path>,
    load: impl FnOnce() -> Vec<PathBuf>,
) -> Vec<PathBuf> {
    if !show {
        return Vec::new();
    }
    load()
        .into_iter()
        .filter(|dir| current != Some(dir.as_path()))
        .collect()
}

/// True when a `dir`/`file` entry's text is empty (optional fields may stay
/// blank) or resolves to an existing folder/file, matching the existence
/// check `validate_paths` applies at launch.
pub fn path_field_value_is_valid(is_dir: bool, text: &str, base: &Path, home: &Path) -> bool {
    text.trim().is_empty()
        || resolve_existing_path(text, base, home).is_some_and(|resolved| {
            if is_dir {
                resolved.is_dir()
            } else {
                resolved.is_file()
            }
        })
}

/// Inputs needed to plan an immediate launch of a pinned preset.
pub struct PresetLaunchRequest<'a> {
    pub script_path: PathBuf,
    pub preset_name: String,
    pub state: &'a ScriptDialogState,
    pub current_file: Option<PathBuf>,
    pub sidebar_root: Option<PathBuf>,
    pub home_dir: PathBuf,
    pub bwrap_ok: bool,
}

/// Concrete launch plan for a pinned preset after validation and trust checks.
#[derive(Clone, Debug)]
pub struct PlannedPresetLaunch {
    pub script_path: PathBuf,
    pub script_key: PathBuf,
    pub preset_name: String,
    pub metadata: ScriptMetadata,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub context: InvocationContext,
    pub unsandboxed: bool,
    pub trusted: bool,
    pub expected_trusted_hash: Option<String>,
    pub warning: Option<String>,
}

/// Result of planning a pinned preset launch.
#[derive(Clone, Debug)]
pub enum PresetLaunchOutcome {
    Refused(String),
    Ready {
        plan: Box<PlannedPresetLaunch>,
        confirm_unsandboxed: bool,
    },
}

/// Validate a pinned preset against the inspected script, saved state, active
/// form values, paths, sandbox availability and trust grant.
pub fn plan_pinned_preset(
    req: PresetLaunchRequest<'_>,
    inspected: &DiscoveredScript,
) -> PresetLaunchOutcome {
    let key = script_state::canonical_script_key(&req.script_path);
    let Some(params) = req
        .state
        .presets_for(&key)
        .and_then(|m| m.get(&req.preset_name))
    else {
        return PresetLaunchOutcome::Refused("Pinned preset no longer exists".to_string());
    };

    if !inspected.executable {
        return PresetLaunchOutcome::Refused("Pinned script is not executable".to_string());
    }
    if let Some(message) = missing_dependency_message(&inspected.missing_dependencies) {
        return PresetLaunchOutcome::Refused(message);
    }
    let meta = match inspected.metadata.clone() {
        Ok(meta) => meta,
        Err(error) => {
            return PresetLaunchOutcome::Refused(format!(
                "Pinned script has a header error: {error}"
            ));
        }
    };

    let current_dir = req
        .current_file
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let initial_folder = current_dir
        .clone()
        .or(req.sidebar_root)
        .unwrap_or_else(|| req.home_dir.clone());

    let effective_sandbox = params.sandbox.unwrap_or(meta.sandbox);
    let sandbox = if !req.bwrap_ok {
        SandboxMode::None
    } else {
        match effective_sandbox {
            SandboxDefault::ReadOnly => SandboxMode::ReadOnly,
            SandboxDefault::WritableDir => {
                let Some(allowed) = params
                    .writable_dir
                    .clone()
                    .or_else(|| req.state.writable_dir.clone())
                else {
                    return PresetLaunchOutcome::Refused(
                        "Choose an allowed writable folder in Run Script first".to_string(),
                    );
                };
                if !allowed.is_dir() {
                    return PresetLaunchOutcome::Refused(
                        "Allowed writable folder does not exist".to_string(),
                    );
                }
                SandboxMode::WritableDir(allowed)
            }
            SandboxDefault::None => SandboxMode::None,
        }
    };

    let mut form = evaluate(&meta, |id| params.fields.get(id).cloned());
    if let Some(error) = form.first_error() {
        return PresetLaunchOutcome::Refused(format!(
            "Preset “{}”: {} Right-click the preset to edit it.",
            req.preset_name, error.message
        ));
    }
    if let Err(error) = validate_paths(
        &meta,
        &mut form.values,
        &initial_folder,
        &req.home_dir,
        &sandbox,
    ) {
        return PresetLaunchOutcome::Refused(format!(
            "Preset “{}”: {} Right-click the preset to edit it.",
            req.preset_name, error.message
        ));
    }
    let warning = form
        .diagnostics
        .first()
        .map(|w| format!("Preset “{}”: {}", req.preset_name, w.message));
    let values = form.values;

    let unsandboxed = matches!(sandbox, SandboxMode::None);
    // A preset the user previously trusted skips the confirmation, but only
    // while bubblewrap is available (a forced `none` confirms again) and the
    // script (plus dependencies) still hashes to the granted content.
    let trusted = unsandboxed
        && params.trusted
        && req.bwrap_ok
        && params.trusted_hash.is_some()
        && trusted_content_hash(&req.script_path, &meta) == params.trusted_hash;
    let confirm_unsandboxed = unsandboxed && !trusted;

    let effective_output = meta.effective_output(&values);
    let context = InvocationContext {
        current_file: req.current_file,
        current_dir,
        sandbox,
        output: effective_output,
    };
    let (args, env) = build_invocation(&meta, &values, &context);

    PresetLaunchOutcome::Ready {
        plan: Box::new(PlannedPresetLaunch {
            script_path: req.script_path,
            script_key: key,
            preset_name: req.preset_name,
            metadata: meta,
            args,
            env,
            context,
            unsandboxed,
            trusted,
            expected_trusted_hash: params.trusted_hash.clone(),
            warning,
        }),
        confirm_unsandboxed,
    }
}

/// Re-verify an unsandboxed script immediately before launching it, guarding
/// against edits between planning/confirmation and execution.
pub fn verify_unsandboxed_relaunch(
    plan: &PlannedPresetLaunch,
    inspected: &DiscoveredScript,
) -> Result<(), String> {
    if plan.unsandboxed {
        if !inspected.executable || inspected.metadata.as_ref() != Ok(&plan.metadata) {
            return Err("The pinned script changed. Launch the preset again.".to_string());
        }
        if plan.trusted
            && trusted_content_hash(&plan.script_path, &plan.metadata) != plan.expected_trusted_hash
        {
            return Err("The pinned script changed. Launch the preset again.".to_string());
        }
    }
    if let Some(message) =
        missing_dependency_message(&plan.metadata.missing_dependencies(&plan.script_path))
    {
        return Err(message);
    }
    Ok(())
}

/// Record a user's explicit trust grant for `plan` on `state`.
pub fn grant_preset_trust(state: &mut ScriptDialogState, plan: &PlannedPresetLaunch) {
    if let Some(params) = state
        .presets
        .get_mut(&plan.script_key)
        .and_then(|presets| presets.get_mut(&plan.preset_name))
    {
        params.trusted = true;
        params.trusted_hash = trusted_content_hash(&plan.script_path, &plan.metadata);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::script_state::{SavedFieldValue, ScriptParams};
    use crate::core::scripts::{inspect_script, parse_metadata};
    use std::collections::HashMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "based-launch-plan-test-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_exec(path: &Path, content: &str) {
        fs::write(path, content).unwrap();
        let mut perms = fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms).unwrap();
    }

    fn state_with_preset(
        script_path: &Path,
        preset_name: &str,
        params: ScriptParams,
    ) -> ScriptDialogState {
        let mut state = ScriptDialogState::default();
        let key = script_state::canonical_script_key(script_path);
        state
            .presets
            .entry(key)
            .or_default()
            .insert(preset_name.to_string(), params);
        state
    }

    #[test]
    fn missing_dependency_message_formats_counts() {
        assert_eq!(missing_dependency_message(&[]), None);
        assert_eq!(
            missing_dependency_message(&["helper.py".to_string()]),
            Some(
                "Missing dependency: “helper.py”. Place it in the same folder as this script."
                    .to_string()
            )
        );
        assert_eq!(
            missing_dependency_message(&["a.py".to_string(), "b.py".to_string()]),
            Some("Missing dependencies: “a.py”, “b.py”. Place them in the same folder as this script.".to_string())
        );
    }

    #[test]
    fn sandbox_needs_write_warning_matches_read_only_writable_mismatch() {
        let meta = parse_metadata(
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
        let eval = |values: &[(&str, &str)]| {
            let saved: HashMap<String, SavedFieldValue> = values
                .iter()
                .map(|(id, value)| {
                    (
                        (*id).to_string(),
                        SavedFieldValue::Text((*value).to_string()),
                    )
                })
                .collect();
            evaluate(&meta, |id| saved.get(id).cloned())
        };

        let filled = eval(&[("dest", "/tmp/out")]);
        assert!(sandbox_needs_write_warning(
            true,
            SandboxDefault::ReadOnly,
            &meta,
            &filled
        ));
        assert!(!sandbox_needs_write_warning(
            true,
            SandboxDefault::WritableDir,
            &meta,
            &filled
        ));
        assert!(!sandbox_needs_write_warning(
            true,
            SandboxDefault::None,
            &meta,
            &filled
        ));
        assert!(!sandbox_needs_write_warning(
            false,
            SandboxDefault::ReadOnly,
            &meta,
            &filled
        ));

        assert!(!sandbox_needs_write_warning(
            true,
            SandboxDefault::ReadOnly,
            &meta,
            &eval(&[("dest", "")])
        ));
        assert!(!sandbox_needs_write_warning(
            true,
            SandboxDefault::ReadOnly,
            &meta,
            &eval(&[("dest", "   ")])
        ));

        assert!(!sandbox_needs_write_warning(
            true,
            SandboxDefault::ReadOnly,
            &meta,
            &eval(&[("hidden_dest", "/tmp/out")])
        ));
        assert!(sandbox_needs_write_warning(
            true,
            SandboxDefault::ReadOnly,
            &meta,
            &eval(&[("flag", "true"), ("hidden_dest", "/tmp/out")])
        ));

        let plain = parse_metadata(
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
        let form = evaluate(&plain, |id| saved.get(id).cloned());
        assert!(!sandbox_needs_write_warning(
            true,
            SandboxDefault::ReadOnly,
            &plain,
            &form
        ));
    }

    #[test]
    fn writable_dest_outside_allowed_matches_destination_mismatch() {
        let root = temp_dir("writable-dest");
        let allowed = root.join("allowed");
        let inside = allowed.join("sub");
        let outside = root.join("outside");
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("file.txt");
        fs::write(&outside_file, "x").unwrap();

        let meta = parse_metadata(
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
            let form = evaluate(&meta, |id| saved.get(id).cloned());
            writable_dest_outside_allowed(&meta, &form, &allowed, &root, &root)
        };

        assert!(check(&[("dest", outside.to_str().unwrap())]));
        assert!(!check(&[("dest", allowed.to_str().unwrap())]));
        assert!(!check(&[("dest", inside.to_str().unwrap())]));
        assert!(!check(&[("dest", root.join("missing").to_str().unwrap())]));
        assert!(!check(&[("dest", outside_file.to_str().unwrap())]));
        assert!(!check(&[("dest", "")]));
        assert!(!check(&[("hidden_dest", outside.to_str().unwrap())]));
        assert!(check(&[
            ("flag", "true"),
            ("hidden_dest", outside.to_str().unwrap())
        ]));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn disabled_recent_writable_dirs_skip_stale_state() {
        let stale = vec![PathBuf::from("/stale/one"), PathBuf::from("/stale/two")];
        assert!(recent_writable_dirs(false, None, || stale.clone()).is_empty());
        assert_eq!(
            recent_writable_dirs(true, Some(Path::new("/stale/two")), || stale.clone()),
            vec![PathBuf::from("/stale/one")]
        );
    }

    #[test]
    fn path_field_value_is_valid_matches_existence_rules() {
        let root = temp_dir("path-field");
        let dir = root.join("dest");
        fs::create_dir_all(&dir).unwrap();
        let file = root.join("input.txt");
        fs::write(&file, "x").unwrap();

        assert!(path_field_value_is_valid(true, "", &root, &root));
        assert!(path_field_value_is_valid(false, "   ", &root, &root));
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
    fn plan_pinned_preset_checks_missing_non_exec_and_dependencies() {
        let root = temp_dir("preset-refusals");
        let script = root.join("tool.sh");
        fs::write(
            &script,
            "#!/bin/sh\n# --- based-script ---\n# name = Tool\n# [dependency.helper]\n# file = helper.sh\n# --- end-based-script ---\n",
        )
        .unwrap();
        let inspected = inspect_script(&script);

        // Missing preset.
        let outcome = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "missing".to_string(),
                state: &ScriptDialogState::default(),
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: true,
            },
            &inspected,
        );
        assert!(
            matches!(outcome, PresetLaunchOutcome::Refused(msg) if msg.contains("no longer exists"))
        );

        // Non-executable script.
        let state = state_with_preset(&script, "run", ScriptParams::default());
        let outcome = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "run".to_string(),
                state: &state,
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: true,
            },
            &inspected,
        );
        assert!(
            matches!(outcome, PresetLaunchOutcome::Refused(msg) if msg.contains("not executable"))
        );

        // Executable, but missing dependency.
        write_exec(
            &script,
            "#!/bin/sh\n# --- based-script ---\n# name = Tool\n# [dependency.helper]\n# file = helper.sh\n# --- end-based-script ---\n",
        );
        let inspected = inspect_script(&script);
        let outcome = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "run".to_string(),
                state: &state,
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: true,
            },
            &inspected,
        );
        assert!(
            matches!(outcome, PresetLaunchOutcome::Refused(msg) if msg.contains("Missing dependency"))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plan_pinned_preset_trust_requires_bwrap_and_matching_hash() {
        let root = temp_dir("preset-trust");
        let script = root.join("tool.sh");
        write_exec(
            &script,
            "#!/bin/sh\n# --- based-script ---\n# name = Tool\n# sandbox = none\n# --- end-based-script ---\n",
        );
        let inspected = inspect_script(&script);
        let meta = inspected.metadata.clone().unwrap();
        let good_hash = trusted_content_hash(&script, &meta).unwrap();

        let make_state = |trusted: bool, trusted_hash: Option<String>| {
            state_with_preset(
                &script,
                "run",
                ScriptParams {
                    trusted,
                    trusted_hash,
                    ..ScriptParams::default()
                },
            )
        };

        // Untrusted unsandboxed preset requires confirmation.
        let state = make_state(false, None);
        let PresetLaunchOutcome::Ready {
            plan,
            confirm_unsandboxed,
        } = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "run".to_string(),
                state: &state,
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: true,
            },
            &inspected,
        )
        else {
            panic!("expected Ready");
        };
        assert!(plan.unsandboxed);
        assert!(!plan.trusted);
        assert!(confirm_unsandboxed);

        // Trusted with matching hash and bwrap available skips confirmation.
        let trusted_state = make_state(true, Some(good_hash.clone()));
        let PresetLaunchOutcome::Ready {
            plan: trusted_plan,
            confirm_unsandboxed,
        } = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "run".to_string(),
                state: &trusted_state,
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: true,
            },
            &inspected,
        )
        else {
            panic!("expected Ready");
        };
        assert!(trusted_plan.trusted);
        assert!(!confirm_unsandboxed);

        // Forced unsandboxed when bwrap is unavailable confirms again even if trusted.
        let PresetLaunchOutcome::Ready {
            plan: forced_plan,
            confirm_unsandboxed,
        } = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "run".to_string(),
                state: &trusted_state,
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: false,
            },
            &inspected,
        )
        else {
            panic!("expected Ready");
        };
        assert!(!forced_plan.trusted);
        assert!(confirm_unsandboxed);

        // Stale hash invalidates trust.
        let stale_state = make_state(true, Some("deadbeef".to_string()));
        let PresetLaunchOutcome::Ready {
            plan: stale_plan,
            confirm_unsandboxed,
        } = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "run".to_string(),
                state: &stale_state,
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: true,
            },
            &inspected,
        )
        else {
            panic!("expected Ready");
        };
        assert!(!stale_plan.trusted);
        assert!(confirm_unsandboxed);

        // Editing the script invalidates verify_unsandboxed_relaunch.
        write_exec(
            &script,
            "#!/bin/sh\n# --- based-script ---\n# name = Tool\n# sandbox = none\n# --- end-based-script ---\necho changed\n",
        );
        let changed = inspect_script(&script);
        assert!(verify_unsandboxed_relaunch(&trusted_plan, &changed).is_err());

        // grant_preset_trust records current content hash.
        let mut updated_state = state;
        grant_preset_trust(&mut updated_state, &plan);
        let key = script_state::canonical_script_key(&script);
        let saved = updated_state.presets[&key].get("run").unwrap();
        assert!(saved.trusted);
        assert_eq!(saved.trusted_hash, trusted_content_hash(&script, &meta));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plan_pinned_preset_writable_dir_checks_existence() {
        let root = temp_dir("preset-writable");
        let script = root.join("tool.sh");
        write_exec(
            &script,
            "#!/bin/sh\n# --- based-script ---\n# name = Tool\n# sandbox = writable-dir\n# --- end-based-script ---\n",
        );
        let inspected = inspect_script(&script);

        // Missing writable dir is refused when bwrap is available.
        let state = state_with_preset(&script, "run", ScriptParams::default());
        let outcome = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "run".to_string(),
                state: &state,
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: true,
            },
            &inspected,
        );
        assert!(
            matches!(outcome, PresetLaunchOutcome::Refused(msg) if msg.contains("Choose an allowed writable folder"))
        );

        // Non-existent writable dir is refused.
        let missing_dir = root.join("does-not-exist");
        let state = state_with_preset(
            &script,
            "run",
            ScriptParams {
                writable_dir: Some(missing_dir),
                ..ScriptParams::default()
            },
        );
        let outcome = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script.clone(),
                preset_name: "run".to_string(),
                state: &state,
                current_file: None,
                sidebar_root: None,
                home_dir: root.clone(),
                bwrap_ok: true,
            },
            &inspected,
        );
        assert!(
            matches!(outcome, PresetLaunchOutcome::Refused(msg) if msg.contains("does not exist"))
        );

        // Existing writable dir succeeds without confirmation.
        let out_dir = root.join("out");
        fs::create_dir_all(&out_dir).unwrap();
        let state = state_with_preset(
            &script,
            "run",
            ScriptParams {
                writable_dir: Some(out_dir.clone()),
                ..ScriptParams::default()
            },
        );
        let outcome = plan_pinned_preset(
            PresetLaunchRequest {
                script_path: script,
                preset_name: "run".to_string(),
                state: &state,
                current_file: None,
                sidebar_root: None,
                home_dir: root,
                bwrap_ok: true,
            },
            &inspected,
        );
        assert!(matches!(
            outcome,
            PresetLaunchOutcome::Ready {
                plan,
                confirm_unsandboxed: false
            } if plan.context.sandbox == SandboxMode::WritableDir(out_dir)
        ));
    }
}
