use super::{
    FieldSpec, FieldType, FieldValue, SandboxMode, ScriptMetadata, parse_list_items,
    validate_field_id,
};
use crate::core::script_state::SavedFieldValue;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::rules::Expr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormSection {
    pub id: String,
    pub label: String,
    pub help: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FormTarget {
    Form,
    Field(String),
    Section(String),
}

#[derive(Debug)]
pub struct FormDiagnostic {
    pub target: FormTarget,
    pub message: String,
    pub warning: bool,
    pub missing_required: bool,
}

#[derive(Debug)]
pub struct FormEvaluation {
    pub fields: Vec<FieldActivity>,
    pub values: Vec<(String, FieldValue)>,
    pub diagnostics: Vec<FormDiagnostic>,
}

impl FormEvaluation {
    pub fn first_error(&self) -> Option<&FormDiagnostic> {
        self.diagnostics
            .iter()
            .find(|diagnostic| !diagnostic.warning)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FieldActivity {
    pub visible: bool,
    pub enabled: bool,
}

impl FieldActivity {
    fn active(self) -> bool {
        self.visible && self.enabled
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Form {
    conditions: Vec<Conditions>,
    order: Vec<usize>,
    rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Conditions {
    visible: Option<Expr>,
    enabled: Option<Expr>,
    required: Option<Expr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    assertion: Expr,
    guard: Option<Expr>,
    target: FormTarget,
    field: Option<usize>,
    message: String,
    warning: bool,
}

#[derive(Default)]
pub(super) struct HeaderBlocks {
    blocks: Vec<Block>,
    condition_lines: BTreeMap<(String, String), usize>,
}

struct Block {
    name: String,
    kind: BlockKind,
    line: usize,
    keys: BTreeMap<String, (usize, String)>,
}

enum BlockKind {
    Section(String),
    Option { field: String, value: String },
    Rule,
    Dependency,
}

type RawConditions = [Option<(usize, String)>; 3];
const CONDITIONS: [&str; 3] = ["visible_when", "enabled_when", "required_when"];

impl HeaderBlocks {
    pub(super) fn start(
        &mut self,
        name: &str,
        line: usize,
        current_field: Option<&str>,
    ) -> Result<Option<String>, String> {
        if self.blocks.len() >= 512 {
            return Err(format!(
                "line {line}: script exceeds 512 section, option, rule, and dependency headers"
            ));
        }
        if self.blocks.iter().any(|block| block.name == name) {
            return Err(format!("line {line}: duplicate section `[{name}]`"));
        }
        let mut section = None;
        let kind = if let Some(id) = name.strip_prefix("section.") {
            validate_field_id(id, line)?;
            section = Some(id.to_owned());
            BlockKind::Section(id.to_owned())
        } else if let Some(id) = name.strip_prefix("rule.") {
            validate_field_id(id, line)?;
            BlockKind::Rule
        } else if let Some(id) = name.strip_prefix("dependency.") {
            validate_field_id(id, line)?;
            BlockKind::Dependency
        } else if let Some((field, value)) = name
            .strip_prefix("field.")
            .and_then(|name| name.split_once(".option."))
        {
            if current_field != Some(field) {
                return Err(format!("line {line}: option must follow its field"));
            }
            if value.is_empty()
                || value.len() > 64
                || !value
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
            {
                return Err(format!("line {line}: invalid option value `{value}`"));
            }
            BlockKind::Option {
                field: field.into(),
                value: value.into(),
            }
        } else {
            return Err(format!("line {line}: unknown section `[{name}]`"));
        };
        self.blocks.push(Block {
            name: name.into(),
            kind,
            line,
            keys: BTreeMap::new(),
        });
        Ok(section)
    }

    pub(super) fn insert(&mut self, key: &str, value: &str, line: usize) -> Result<(), String> {
        let block = self.blocks.last_mut().unwrap();
        let allowed: &[&str] = match block.kind {
            BlockKind::Section(_) => &["label", "help"],
            BlockKind::Option { .. } => &["label"],
            BlockKind::Rule => &["assert", "message", "when", "target", "severity"],
            BlockKind::Dependency => &["file"],
        };
        if !allowed.contains(&key) {
            return Err(format!(
                "line {line}: unknown key `{key}` in [{}]",
                block.name
            ));
        }
        if block
            .keys
            .insert(key.into(), (line, value.into()))
            .is_some()
        {
            return Err(format!(
                "line {line}: duplicate key `{key}` in [{}]",
                block.name
            ));
        }
        Ok(())
    }

    pub(super) fn condition_line(&mut self, field: &str, key: &str, line: usize) {
        if CONDITIONS.contains(&key) {
            self.condition_lines
                .insert((field.into(), key.into()), line);
        }
    }

    pub(super) fn conditions(&self, id: &str, keys: &BTreeMap<String, String>) -> RawConditions {
        CONDITIONS.map(|key| {
            keys.get(key).map(|value| {
                (
                    self.condition_lines[&(id.into(), key.into())],
                    value.clone(),
                )
            })
        })
    }

    pub(super) fn options(&self, id: &str) -> Result<Vec<(String, String)>, String> {
        let mut options = Vec::new();
        for block in &self.blocks {
            if let BlockKind::Option { field, value } = &block.kind
                && field == id
            {
                options.push((value.clone(), block.required("label")?.1.clone()));
            }
        }
        Ok(options)
    }

    pub(super) fn dependencies(&self) -> Result<Vec<String>, String> {
        let mut files = Vec::new();
        for block in self
            .blocks
            .iter()
            .filter(|block| matches!(block.kind, BlockKind::Dependency))
        {
            let (line, file) = block.required("file")?;
            if file.contains('/') || matches!(file.as_str(), "." | "..") {
                return Err(format!(
                    "line {line}: dependency `file` must be a sibling filename"
                ));
            }
            if files.contains(file) {
                return Err(format!("line {line}: duplicate dependency file `{file}`"));
            }
            files.push(file.clone());
        }
        Ok(files)
    }

    pub(super) fn compile(
        &self,
        fields: &[FieldSpec],
        raw: Vec<RawConditions>,
    ) -> Result<(Vec<FormSection>, Form), String> {
        let compile = |(line, value): &(usize, String)| {
            Expr::compile(value, fields).map_err(|err| format!("line {line}: {err}"))
        };
        let mut dependencies = Vec::with_capacity(fields.len());
        let mut conditions = Vec::with_capacity(fields.len());
        for [visible, enabled, required] in &raw {
            let visible = visible.as_ref().map(compile).transpose()?;
            let enabled = enabled.as_ref().map(compile).transpose()?;
            let required = required.as_ref().map(compile).transpose()?;
            let mut reads = BTreeSet::new();
            for expression in [&visible, &enabled].into_iter().flatten() {
                expression.dependencies(&mut reads);
            }
            conditions.push(Conditions {
                visible,
                enabled,
                required,
            });
            dependencies.push(reads);
        }
        let mut order = Vec::with_capacity(fields.len());
        let mut remaining: BTreeSet<_> = (0..fields.len()).collect();
        while !remaining.is_empty() {
            let Some(index) = remaining
                .iter()
                .copied()
                .find(|&index| dependencies[index].is_disjoint(&remaining))
            else {
                let blocked = remaining
                    .iter()
                    .map(|&index| fields[index].id.as_str())
                    .collect::<Vec<_>>();
                let line = remaining
                    .iter()
                    .find_map(|&index| raw[index][..2].iter().flatten().next().map(|entry| entry.0))
                    .unwrap_or(1);
                return Err(format!(
                    "line {line}: circular field conditions block {}",
                    blocked.join(", ")
                ));
            };
            remaining.remove(&index);
            order.push(index);
        }

        let sections: Vec<_> = self
            .blocks
            .iter()
            .filter_map(|block| match &block.kind {
                BlockKind::Section(id) => Some(FormSection {
                    id: id.clone(),
                    label: block
                        .keys
                        .get("label")
                        .map_or_else(|| id.clone(), |(_, label)| label.clone()),
                    help: block.keys.get("help").map(|(_, help)| help.clone()),
                }),
                _ => None,
            })
            .collect();
        let mut rules = Vec::new();
        for block in self
            .blocks
            .iter()
            .filter(|block| matches!(block.kind, BlockKind::Rule))
        {
            if rules.len() == 128 {
                return Err(format!(
                    "line {}: form exceeds 128 validation rules",
                    block.line
                ));
            }
            let mut field = None;
            let target = match block.keys.get("target") {
                None => FormTarget::Form,
                Some((line, target)) => {
                    if let Some(id) = target.strip_prefix("field.")
                        && let Some(index) = fields.iter().position(|spec| spec.id == id)
                    {
                        field = Some(index);
                        FormTarget::Field(id.into())
                    } else if let Some(id) = target.strip_prefix("section.")
                        && sections.iter().any(|section| section.id == id)
                    {
                        FormTarget::Section(id.into())
                    } else {
                        return Err(format!("line {line}: unknown rule target `{target}`"));
                    }
                }
            };
            let warning = match block.keys.get("severity").map(|(_, value)| value.as_str()) {
                None | Some("error") => false,
                Some("warning") => true,
                Some(other) => {
                    return Err(format!(
                        "line {}: invalid rule severity `{other}`",
                        block.line
                    ));
                }
            };
            rules.push(Rule {
                assertion: compile(block.required("assert")?)?,
                guard: block.keys.get("when").map(compile).transpose()?,
                target,
                field,
                message: block.required("message")?.1.clone(),
                warning,
            });
        }
        Ok((
            sections,
            Form {
                conditions,
                order,
                rules,
            },
        ))
    }
}

impl Block {
    fn required(&self, key: &str) -> Result<&(usize, String), String> {
        self.keys
            .get(key)
            .filter(|(_, value)| !value.is_empty())
            .ok_or_else(|| format!("line {} ([{}]): missing `{key}`", self.line, self.name))
    }
}

pub fn evaluate(
    metadata: &ScriptMetadata,
    mut saved: impl FnMut(&str) -> Option<SavedFieldValue>,
) -> FormEvaluation {
    let form = &metadata.form;
    let normalized: Vec<_> = metadata
        .fields
        .iter()
        .map(|spec| normalize(spec, saved(&spec.id)))
        .collect();
    let mut activity = vec![
        FieldActivity {
            visible: true,
            enabled: true
        };
        normalized.len()
    ];
    let mut effective = vec![None; normalized.len()];
    for &index in &form.order {
        let conditions = &form.conditions[index];
        let visible = conditions
            .visible
            .as_ref()
            .is_none_or(|expr| expr.matches(&effective));
        let enabled = conditions
            .enabled
            .as_ref()
            .is_none_or(|expr| expr.matches(&effective));
        activity[index] = FieldActivity { visible, enabled };
        if activity[index].active() {
            effective[index] = normalized[index].as_ref().ok();
        }
    }
    let mut diagnostics = Vec::new();
    for (index, field) in metadata.fields.iter().enumerate() {
        if !activity[index].active() {
            continue;
        }
        let required = field.required
            || form.conditions[index]
                .required
                .as_ref()
                .is_some_and(|expr| expr.matches(&effective));
        let (error, missing_required) = match &normalized[index] {
            Err(message) => (Some(format!("{}: {message}", field.label)), false),
            Ok(value) if required && value.is_empty() => {
                (Some(format!("{} is required.", field.label)), true)
            }
            _ => (None, false),
        };
        if let Some(message) = error {
            diagnostics.push(FormDiagnostic {
                target: FormTarget::Field(field.id.clone()),
                message,
                warning: false,
                missing_required,
            });
        }
    }
    for rule in &form.rules {
        if rule.field.is_some_and(|index| !activity[index].active())
            || rule
                .guard
                .as_ref()
                .is_some_and(|guard| !guard.matches(&effective))
            || rule.assertion.matches(&effective)
        {
            continue;
        }
        diagnostics.push(FormDiagnostic {
            target: rule.target.clone(),
            message: rule.message.clone(),
            warning: rule.warning,
            missing_required: false,
        });
    }
    let values = metadata
        .fields
        .iter()
        .zip(normalized)
        .zip(&activity)
        .filter_map(|((field, result), state)| {
            state
                .active()
                .then_some(result)
                .and_then(Result::ok)
                .map(|value| (field.id.clone(), value))
        })
        .collect();
    FormEvaluation {
        fields: activity,
        values,
        diagnostics,
    }
}

pub fn normalize(
    spec: &FieldSpec,
    saved: Option<SavedFieldValue>,
) -> Result<FieldValue, &'static str> {
    let text = match saved {
        Some(SavedFieldValue::Paths { include, exclude })
            if spec.field_type == FieldType::Paths =>
        {
            return Ok(FieldValue::Paths {
                include: include
                    .into_iter()
                    .filter(|item| !item.is_empty())
                    .collect(),
                exclude: if spec.excludes {
                    exclude
                        .into_iter()
                        .map(|item| item.trim().to_owned())
                        .filter(|item| !item.is_empty())
                        .collect()
                } else {
                    Vec::new()
                },
            });
        }
        Some(SavedFieldValue::Paths { .. }) => return Err("saved value has the wrong type."),
        Some(SavedFieldValue::Text(_)) if spec.field_type == FieldType::Paths => {
            return Err("saved value has the wrong type.");
        }
        Some(SavedFieldValue::Text(text)) => text,
        None if matches!(spec.field_type, FieldType::Choice | FieldType::Slider) => spec
            .default
            .clone()
            .unwrap_or_else(|| spec.options[0].clone()),
        None if spec.field_type == FieldType::Int => default_int(spec).to_string(),
        None => spec.default.clone().unwrap_or_default(),
    };
    let text = text.trim();
    match spec.field_type {
        FieldType::Bool => match text {
            "true" | "1" => Ok(FieldValue::Bool(true)),
            "false" | "0" | "" => Ok(FieldValue::Bool(false)),
            _ => Err("expected a checkbox value."),
        },
        FieldType::Int => text
            .parse::<i64>()
            .ok()
            .filter(|number| (int_min(spec)..=int_max(spec)).contains(number))
            .map(FieldValue::Int)
            .ok_or("expected an integer within the allowed range."),
        FieldType::Choice | FieldType::Slider
            if !spec.options.iter().any(|option| option == text) =>
        {
            Err("select an available option.")
        }
        FieldType::Paths => Ok(FieldValue::Paths {
            include: Vec::new(),
            exclude: Vec::new(),
        }),
        FieldType::List => Ok(FieldValue::List(parse_list_items(text))),
        _ => Ok(FieldValue::Text(text.to_owned())),
    }
}

pub fn int_min(spec: &FieldSpec) -> i64 {
    spec.min.unwrap_or(i32::MIN as i64)
}

pub fn int_max(spec: &FieldSpec) -> i64 {
    spec.max.unwrap_or(i32::MAX as i64)
}

pub fn default_int(spec: &FieldSpec) -> i64 {
    spec.default
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0)
        .clamp(int_min(spec), int_max(spec))
}

pub fn resolve_existing_path(input: &str, base: &Path, home: &Path) -> Option<PathBuf> {
    let input = input.trim();
    let input = input
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            input
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })
        .unwrap_or(input);
    if input.is_empty() || input.contains('\0') {
        return None;
    }
    let path = if input == "~" {
        home.to_path_buf()
    } else if let Some(rest) = input.strip_prefix("~/") {
        home.join(rest)
    } else {
        base.join(input)
    };
    path.canonicalize().ok()
}

pub fn normalize_exclude_entry(input: &str, home: &Path) -> Option<String> {
    let input = input.trim();
    let input = input
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            input
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })
        .unwrap_or(input);
    if input.is_empty() || input.contains('\0') {
        return None;
    }
    if input == "~" {
        return home.to_str().map(ToOwned::to_owned);
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return home.join(rest).to_str().map(ToOwned::to_owned);
    }
    Some(input.to_owned())
}

pub fn validate_paths(
    metadata: &ScriptMetadata,
    values: &mut [(String, FieldValue)],
    base: &Path,
    home: &Path,
    sandbox: &SandboxMode,
) -> Result<(), FormDiagnostic> {
    for (id, value) in values {
        let spec = metadata
            .fields
            .iter()
            .find(|field| field.id == *id)
            .unwrap();
        let error = |message: &str| FormDiagnostic {
            target: FormTarget::Field(id.clone()),
            message: format!("{}: {message}", spec.label),
            warning: false,
            missing_required: false,
        };
        match (spec.field_type, value) {
            (FieldType::Dir | FieldType::File, FieldValue::Text(raw)) if !raw.is_empty() => {
                let directory = spec.field_type == FieldType::Dir;
                let resolved = resolve_existing_path(raw, base, home)
                    .filter(|path| {
                        if directory {
                            path.is_dir()
                        } else {
                            path.is_file()
                        }
                    })
                    .ok_or_else(|| {
                        error(if directory {
                            "Folder does not exist"
                        } else {
                            "File does not exist"
                        })
                    })?;
                if spec.writable {
                    match sandbox {
                        SandboxMode::ReadOnly => {
                            return Err(error(
                                "Switch sandbox from Read-Only to write to this folder",
                            ));
                        }
                        SandboxMode::WritableDir(allowed)
                            if !allowed
                                .canonicalize()
                                .is_ok_and(|root| resolved.starts_with(root)) =>
                        {
                            return Err(error(
                                "Destination folder must be inside the allowed writable folder",
                            ));
                        }
                        _ => {}
                    }
                }
                *raw = resolved
                    .to_str()
                    .ok_or_else(|| error("Path is not valid UTF-8"))?
                    .to_owned();
            }
            (FieldType::Paths, FieldValue::Paths { include, exclude }) => {
                for raw in include {
                    let path = Path::new(raw);
                    let resolved = if path.is_absolute() {
                        path.canonicalize().ok()
                    } else {
                        resolve_existing_path(raw, base, home)
                    }
                    .filter(|path| path.is_file() || path.is_dir())
                    .ok_or_else(|| error(&format!("Path does not exist: {raw}")))?;
                    *raw = resolved
                        .to_str()
                        .ok_or_else(|| error("Path is not valid UTF-8"))?
                        .to_owned();
                }
                for raw in exclude {
                    let expanded = normalize_exclude_entry(raw, home)
                        .ok_or_else(|| error("Exclude pattern is invalid"))?;
                    *raw = expanded;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::scripts::{InvocationContext, build_invocation, parse_metadata};

    const REPORT: &str = include_str!("../../../examples/scripts/coding-project-report.py");

    #[test]
    fn report_rules_validate_and_keep_inactive_drafts_out_of_the_invocation() {
        let meta = parse_metadata(REPORT, Path::new("coding-project-report.py")).unwrap();
        let slider = meta
            .fields
            .iter()
            .find(|field| field.id == "change_latitude")
            .unwrap();
        assert_eq!(slider.options[2], "migration");
        assert_eq!(
            slider.option_labels[2],
            "Breaking Changes with a Migration Path"
        );
        let mut preset = BTreeMap::from([
            (
                "paths",
                SavedFieldValue::Paths {
                    include: vec!["/src".into()],
                    exclude: Vec::new(),
                },
            ),
            ("correctness", SavedFieldValue::Text("false".into())),
            (
                "product_goals",
                SavedFieldValue::Text("A saved draft".into()),
            ),
        ]);
        let invalid = evaluate(&meta, |id| preset.get(id).cloned());
        assert_eq!(
            invalid.first_error().unwrap().target,
            FormTarget::Section("focus".into())
        );
        preset.insert("refactoring", SavedFieldValue::Text("true".into()));
        let form = evaluate(&meta, |id| preset.get(id).cloned());
        assert!(form.first_error().is_none());
        let context = InvocationContext {
            current_file: None,
            current_dir: None,
            sandbox: SandboxMode::ReadOnly,
        };
        let (args, env) = build_invocation(&meta, &form.values, &context);
        assert!(env.contains(&("BASED_INPUT_INLINE_ATTACHMENTS".into(), "1".into())));
        assert!(args.iter().any(|a| a == "/src"));
        assert!(args.iter().any(|a| a.starts_with("--max-file-size=")));
        assert!(env.contains(&("BASED_INPUT_CHANGE_LATITUDE".into(), "incremental".into())));
        assert!(
            !env.iter()
                .any(|(key, _)| key == "BASED_INPUT_PRODUCT_GOALS")
        );
        // Unchecking inline_attachments hides paths and source options and omits
        // them from the invocation without requiring paths or losing saved drafts.
        preset.insert("inline_attachments", SavedFieldValue::Text("false".into()));
        let agentic_with_draft = evaluate(&meta, |id| preset.get(id).cloned());
        assert!(agentic_with_draft.first_error().is_none());
        let (agentic_args, agentic_env) =
            build_invocation(&meta, &agentic_with_draft.values, &context);
        assert!(agentic_env.contains(&("BASED_INPUT_INLINE_ATTACHMENTS".into(), "0".into())));
        assert!(!agentic_args.iter().any(|a| a == "/src"));
        assert!(!agentic_args.iter().any(|a| a.starts_with("--max-")));
        assert!(
            !agentic_env
                .iter()
                .any(|(key, _)| key == "BASED_INPUT_PATHS")
        );
        let mut agentic_no_paths = preset.clone();
        agentic_no_paths.remove("paths");
        assert!(
            evaluate(&meta, |id| agentic_no_paths.get(id).cloned())
                .first_error()
                .is_none()
        );
        // Re-enabling inline_attachments restores the saved paths draft.
        preset.insert("inline_attachments", SavedFieldValue::Text("true".into()));
        let restored = evaluate(&meta, |id| preset.get(id).cloned());
        assert!(restored.first_error().is_none());
        let (restored_args, _) = build_invocation(&meta, &restored.values, &context);
        assert!(restored_args.iter().any(|a| a == "/src"));
        preset.insert("new_features", SavedFieldValue::Text("true".into()));
        preset.insert("trim_legacy", SavedFieldValue::Text("true".into()));
        let form = evaluate(&meta, |id| preset.get(id).cloned());
        let (_, env) = build_invocation(&meta, &form.values, &context);
        assert!(env.contains(&("BASED_INPUT_PRODUCT_GOALS".into(), "A saved draft".into())));
        assert!(!env.iter().any(|(key, _)| key == "BASED_INPUT_TRIM_LEGACY"));
        preset.insert("change_latitude", SavedFieldValue::Text("migration".into()));
        let form = evaluate(&meta, |id| preset.get(id).cloned());
        let (_, env) = build_invocation(&meta, &form.values, &context);
        assert!(env.contains(&("BASED_INPUT_TRIM_LEGACY".into(), "1".into())));
        preset.insert(
            "change_latitude",
            SavedFieldValue::Text("removed_option".into()),
        );
        let stale = evaluate(&meta, |id| preset.get(id).cloned());
        assert_eq!(
            stale.first_error().unwrap().target,
            FormTarget::Field("change_latitude".into())
        );
    }

    #[test]
    fn activity_uses_effective_values_and_rules_check_typed_inputs() {
        let source = r#"
# --- based-script ---
# [field.details]
# type = text
# default = retained
# enabled_when = !empty("extra")
# [field.extra]
# type = text
# default = saved
# visible_when = checked("flag")
# [field.number]
# type = int
# default = 3
# [field.flag]
# type = bool
# [field.notes]
# type = multiline
# required_when = checked("flag") && value("number") >= 3
# [rule.warning]
# assert = value("details") == null || value("number") < 0
# when = checked("flag")
# message = Review details.
# severity = warning
# --- end-based-script ---
"#;
        let meta = parse_metadata(source, Path::new("conditional.py")).unwrap();
        let inactive = evaluate(&meta, |_| None);
        assert!(!inactive.fields[0].enabled);
        assert!(!inactive.fields[1].visible);
        assert!(inactive.diagnostics.is_empty());
        let active = evaluate(&meta, |id| {
            (id == "flag").then(|| SavedFieldValue::Text("true".into()))
        });
        assert!(active.fields[0].enabled);
        assert!(active.fields[1].visible);
        assert!(active.first_error().unwrap().missing_required);
        assert!(active.diagnostics.iter().any(|item| item.warning));
        let warn_only = evaluate(&meta, |id| match id {
            "flag" => Some(SavedFieldValue::Text("true".into())),
            "notes" => Some(SavedFieldValue::Text("Filled".into())),
            _ => None,
        });
        assert!(warn_only.first_error().is_none());
        assert_eq!(warn_only.diagnostics.len(), 1);
    }

    #[test]
    fn header_rejects_cycles_unknown_fields_and_incompatible_types() {
        let source = r#"# --- based-script ---
# [field.a]
# type = bool
# enabled_when = checked("b")
# [field.b]
# type = bool
# visible_when = checked("a")
# --- end-based-script ---
"#;
        let path = Path::new("invalid.py");
        assert!(
            parse_metadata(source, path)
                .unwrap_err()
                .contains("circular")
        );
        let unknown = source.replace("checked(\"a\")", "checked(\"absent\")");
        assert!(
            parse_metadata(&unknown, path)
                .unwrap_err()
                .contains("line 7: unknown field")
        );
        let wrong = source.replace("checked(\"a\")", "count(\"a\") > 0");
        assert!(
            parse_metadata(&wrong, path)
                .unwrap_err()
                .contains("cannot read field")
        );
        let depth = source.replace("checked(\"a\")", &format!("{}true", "!".repeat(30)));
        assert!(
            parse_metadata(&depth, path)
                .unwrap_err()
                .contains("nesting")
        );
    }

    #[test]
    fn paths_excludes_validate_and_emit_args_and_env() {
        let source = r#"# --- based-script ---
# [field.paths]
# label = Files and Folders
# type = paths
# required = true
# positional = true
# exclude_arg = --exclude=
# --- end-based-script ---
"#;
        let meta = parse_metadata(source, Path::new("pack.py")).unwrap();
        assert!(meta.fields[0].excludes);
        assert_eq!(meta.fields[0].exclude_arg.as_deref(), Some("--exclude="));

        // Excludes alone do not satisfy `required = true`.
        let only_excludes = evaluate(&meta, |_| {
            Some(SavedFieldValue::Paths {
                include: Vec::new(),
                exclude: vec!["*.test.js".into()],
            })
        });
        assert!(only_excludes.first_error().unwrap().missing_required);

        // Included paths that are all matched by exclude patterns do not satisfy `required = true`.
        let all_excluded = evaluate(&meta, |_| {
            Some(SavedFieldValue::Paths {
                include: vec!["/home/tester/z.md".into()],
                exclude: vec!["*.md".into()],
            })
        });
        assert!(all_excluded.first_error().unwrap().missing_required);

        let ancestor_excluded = evaluate(&meta, |_| {
            Some(SavedFieldValue::Paths {
                include: vec!["/home/tester/proj/sub/a.rs".into()],
                exclude: vec!["/home/tester/proj".into()],
            })
        });
        assert!(ancestor_excluded.first_error().unwrap().missing_required);

        let partially_excluded = evaluate(&meta, |_| {
            Some(SavedFieldValue::Paths {
                include: vec!["/home/tester/z.md".into(), "/home/tester/a.txt".into()],
                exclude: vec!["*.md".into()],
            })
        });
        assert!(partially_excluded.first_error().is_none());

        let valid = evaluate(&meta, |_| {
            Some(SavedFieldValue::Paths {
                include: vec!["/proj/src".into()],
                exclude: vec!["*.test.js".into(), "/proj/src/vendor".into()],
            })
        });
        assert!(valid.first_error().is_none());
        let context = InvocationContext {
            current_file: None,
            current_dir: None,
            sandbox: SandboxMode::ReadOnly,
        };
        let (args, env) = build_invocation(&meta, &valid.values, &context);
        assert_eq!(
            args,
            vec![
                "--exclude=*.test.js",
                "--exclude=/proj/src/vendor",
                "/proj/src"
            ]
        );
        assert!(env.contains(&("BASED_INPUT_PATHS".into(), "/proj/src".into())));
        assert!(env.contains(&(
            "BASED_INPUT_PATHS_EXCLUDE".into(),
            "*.test.js\n/proj/src/vendor".into()
        )));

        // Non-paths fields reject `excludes` / `exclude_arg`.
        let bad = r#"# --- based-script ---
# [field.name]
# type = text
# exclude_arg = --exclude
# --- end-based-script ---
"#;
        assert!(
            parse_metadata(bad, Path::new("bad.py"))
                .unwrap_err()
                .contains("only valid for `paths`")
        );

        // `normalize_exclude_entry` expands `~/` but keeps globs verbatim.
        let home = Path::new("/home/tester");
        assert_eq!(
            normalize_exclude_entry("  '*.test.js' ", home).as_deref(),
            Some("*.test.js")
        );
        assert_eq!(
            normalize_exclude_entry("~/docs/private", home).as_deref(),
            Some("/home/tester/docs/private")
        );
    }
}
