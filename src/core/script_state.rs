//! Persistent state for the Run Script dialog (`$XDG_DATA_HOME/based/script-state`).
//!
//! Stores the last-selected script path and per-script parameter drafts,
//! overridden sandbox mode, and chosen writable folder as plain text. Nothing
//! is read at startup; state is loaded when the Run Script dialog opens and
//! written atomically only when changed.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use super::fsutil::{ReadError, atomic_write, data_home, read_utf8_limited};
use super::scripts::{self, FieldSpec, FieldType, SandboxDefault, ScriptMetadata};

/// Refuse unexpectedly large state files.
const MAX_STATE_BYTES: u64 = 1024 * 1024;

/// Maximum number of scripts retained in the state file.
pub const MAX_SAVED_SCRIPTS: usize = 64;

/// Maximum number of named presets retained per script.
pub const MAX_PRESETS_PER_SCRIPT: usize = 32;

/// Maximum length of a preset name in Unicode scalar values.
pub const MAX_PRESET_NAME_CHARS: usize = 64;

/// A persisted field value.
///
/// Scalar, multiline, list, integer, boolean, choice and slider fields are
/// stored as [`SavedFieldValue::Text`] (preserving raw buffer text and
/// distinguishing an explicitly cleared field from an unset default). Multi-path
/// fields (`type = paths`) are stored as [`SavedFieldValue::Paths`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedFieldValue {
    Text(String),
    Paths {
        include: Vec<String>,
        exclude: Vec<String>,
    },
}

/// Persisted overrides for a single script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptParams {
    pub sandbox: Option<SandboxDefault>,
    pub writable_dir: Option<PathBuf>,
    pub fields: BTreeMap<String, SavedFieldValue>,
    /// User pre-approved this exact preset for unsandboxed runs; only ever
    /// set on named-preset params, never on drafts.
    pub trusted: bool,
    /// `trusted_content_hash` of the script and its dependencies when trust
    /// was granted; trust is effective only while it still matches.
    pub trusted_hash: Option<String>,
}

impl ScriptParams {
    pub fn is_empty(&self) -> bool {
        self.sandbox.is_none()
            && self.writable_dir.is_none()
            && self.fields.is_empty()
            && !self.trusted
            && self.trusted_hash.is_none()
    }
}

/// Top-level Run Script dialog state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptDialogState {
    pub selected_script: Option<PathBuf>,
    pub writable_dir: Option<PathBuf>,
    pub scripts: BTreeMap<PathBuf, ScriptParams>,
    pub presets: BTreeMap<PathBuf, BTreeMap<String, ScriptParams>>,
    pub active_presets: BTreeMap<PathBuf, String>,
    pub pinned: Vec<(PathBuf, String)>,
}

impl ScriptDialogState {
    /// Remove any script draft entries that hold no overrides, any empty
    /// per-script preset maps, any active-preset entries pointing to missing
    /// presets, and any pins referencing deleted presets.
    pub fn prune_empty(&mut self) {
        self.scripts.retain(|_, params| !params.is_empty());
        self.presets.retain(|_, map| !map.is_empty());
        self.active_presets.retain(|path, name| {
            self.presets
                .get(path)
                .is_some_and(|map| map.contains_key(name))
        });
        self.pinned.retain(|(path, name)| {
            self.presets
                .get(path)
                .is_some_and(|map| map.contains_key(name))
        });
    }

    /// True when nothing remains to persist.
    pub fn is_empty(&self) -> bool {
        self.selected_script
            .as_deref()
            .is_none_or(|p| !rememberable_path(p))
            && self
                .writable_dir
                .as_deref()
                .is_none_or(|p| !rememberable_path(p))
            && self.scripts.values().all(ScriptParams::is_empty)
            && self.presets.values().all(BTreeMap::is_empty)
    }

    /// Update or remove a script's saved parameters while keeping the map bounded.
    pub fn set_script_params(&mut self, key: PathBuf, params: ScriptParams) {
        if params.is_empty() || !rememberable_path(&key) {
            self.scripts.remove(&key);
            return;
        }
        if !self.scripts.contains_key(&key) && self.scripts.len() >= MAX_SAVED_SCRIPTS {
            // Drop the first non-selected key to stay within the cap.
            if let Some(evict) = self
                .scripts
                .keys()
                .find(|k| self.selected_script.as_ref() != Some(*k))
                .cloned()
            {
                self.scripts.remove(&evict);
            }
        }
        self.scripts.insert(key, params);
    }

    /// Named presets saved for `key`, sorted alphabetically by name.
    pub fn presets_for(&self, key: &Path) -> Option<&BTreeMap<String, ScriptParams>> {
        self.presets.get(key).filter(|m| !m.is_empty())
    }

    /// The currently loaded preset name for `key`, if it still exists.
    pub fn active_preset(&self, key: &Path) -> Option<&str> {
        let name = self.active_presets.get(key)?;
        self.presets
            .get(key)
            .is_some_and(|map| map.contains_key(name))
            .then_some(name.as_str())
    }

    /// Save (or overwrite) a named preset for `key`.
    /// Returns `Ok(true)` if an existing preset with the same name was overwritten,
    /// or `Ok(false)` if a new preset was created.
    pub fn save_preset(
        &mut self,
        key: PathBuf,
        raw_name: &str,
        params: ScriptParams,
    ) -> Result<bool, &'static str> {
        let Some(name) = validate_preset_name(raw_name) else {
            return Err("Enter a preset name (up to 64 characters).");
        };
        if !rememberable_path(&key) {
            return Err("Could not save preset for this script path.");
        }
        let map = self.presets.entry(key).or_default();
        let existed = map.contains_key(&name);
        if !existed && map.len() >= MAX_PRESETS_PER_SCRIPT {
            return Err("A script can have at most 32 saved presets.");
        }
        map.insert(name, params);
        Ok(existed)
    }

    /// Delete a named preset for `key`. Returns `true` if one was removed.
    pub fn delete_preset(&mut self, key: &Path, name: &str) -> bool {
        let Some(map) = self.presets.get_mut(key) else {
            return false;
        };
        let removed = map.remove(name).is_some();
        if map.is_empty() {
            self.presets.remove(key);
        }
        if removed {
            if self.active_presets.get(key).map(String::as_str) == Some(name) {
                self.active_presets.remove(key);
            }
            self.pinned.retain(|(k, n)| !(k == key && n == name));
        }
        removed
    }

    /// Rename a saved preset for `key`, preserving its active state and pin order.
    pub fn rename_preset(
        &mut self,
        key: &Path,
        old_name: &str,
        raw_new_name: &str,
    ) -> Result<String, &'static str> {
        let Some(new_name) = validate_preset_name(raw_new_name) else {
            return Err("Enter a preset name (up to 64 characters).");
        };
        let Some(map) = self.presets.get_mut(key) else {
            return Err("Preset no longer exists.");
        };
        if !map.contains_key(old_name) {
            return Err("Preset no longer exists.");
        }
        if new_name == old_name {
            return Ok(new_name);
        }
        if map.contains_key(&new_name) {
            return Err("A preset with that name already exists for this script.");
        }
        let params = map.remove(old_name).unwrap();
        map.insert(new_name.clone(), params);
        if self.active_presets.get(key).map(String::as_str) == Some(old_name) {
            self.active_presets
                .insert(key.to_path_buf(), new_name.clone());
        }
        for (k, n) in &mut self.pinned {
            if k == key && n == old_name {
                *n = new_name.clone();
            }
        }
        Ok(new_name)
    }

    /// Move a single saved preset (and its pin, if any) from `from_key` to `to_key`.
    pub fn relink_preset(
        &mut self,
        from_key: &Path,
        name: &str,
        to_key: PathBuf,
    ) -> Result<(), &'static str> {
        if !rememberable_path(&to_key) {
            return Err("Could not link preset to this script path.");
        }
        if !self
            .presets
            .get(from_key)
            .is_some_and(|map| map.contains_key(name))
        {
            return Err("Preset no longer exists.");
        }
        if from_key == to_key {
            return Ok(());
        }
        if let Some(dest) = self.presets.get(&to_key) {
            if dest.contains_key(name) {
                return Err("That script already has a preset with the same name.");
            }
            if dest.len() >= MAX_PRESETS_PER_SCRIPT {
                return Err("A script can have at most 32 saved presets.");
            }
        }
        let params = self
            .presets
            .get_mut(from_key)
            .unwrap()
            .remove(name)
            .unwrap();
        if self.presets.get(from_key).is_some_and(BTreeMap::is_empty) {
            self.presets.remove(from_key);
        }
        self.presets
            .entry(to_key.clone())
            .or_default()
            .insert(name.to_string(), params);
        if self.active_presets.get(from_key).map(String::as_str) == Some(name) {
            self.active_presets.remove(from_key);
        }
        let mut seen = BTreeSet::new();
        let mut new_pinned = Vec::with_capacity(self.pinned.len());
        for (path, pinned_name) in std::mem::take(&mut self.pinned) {
            let target = if path == from_key && pinned_name == name {
                to_key.clone()
            } else {
                path
            };
            if seen.insert((target.clone(), pinned_name.clone())) {
                new_pinned.push((target, pinned_name));
            }
        }
        self.pinned = new_pinned;
        self.prune_empty();
        Ok(())
    }

    /// True if `(key, name)` is pinned to the status bar.
    pub fn is_pinned(&self, key: &Path, name: &str) -> bool {
        self.pinned.iter().any(|(k, n)| k == key && n == name)
    }

    /// Toggle whether `(key, name)` is pinned. Returns the new pinned state.
    pub fn toggle_pin(&mut self, key: PathBuf, name: String) -> bool {
        if let Some(pos) = self
            .pinned
            .iter()
            .position(|(k, n)| k == &key && n == &name)
        {
            self.pinned.remove(pos);
            false
        } else if self
            .presets
            .get(&key)
            .is_some_and(|map| map.contains_key(&name))
        {
            self.pinned.push((key, name));
            true
        } else {
            false
        }
    }

    /// Return pinned `(script_path, preset_name)` pairs whose preset exists.
    pub fn pinned_presets(&self) -> Vec<(PathBuf, String)> {
        self.pinned
            .iter()
            .filter(|(k, n)| self.presets.get(k).is_some_and(|m| m.contains_key(n)))
            .cloned()
            .collect()
    }

    /// Move a script's saved draft, named presets, active preset, selection,
    /// and status-bar pins from `from` to `to` (for example, when installing a
    /// browsed script into the Based scripts folder).
    ///
    /// If `to` already has leftover presets (e.g. from "Delete script only"),
    /// presets are merged with incoming presets taking precedence on name
    /// collisions and when enforcing [`MAX_PRESETS_PER_SCRIPT`]. Returns `true`
    /// if any state was moved.
    pub fn transfer_script_state(&mut self, from: &Path, to: PathBuf) -> bool {
        if from == to || !rememberable_path(&to) {
            return false;
        }
        let mut changed = false;

        if self.selected_script.as_deref() == Some(from) {
            self.selected_script = Some(to.clone());
            changed = true;
        }

        if let Some(draft) = self.scripts.remove(from) {
            changed = true;
            if !draft.is_empty() {
                self.set_script_params(to.clone(), draft);
            }
        }

        if let Some(incoming) = self.presets.remove(from)
            && !incoming.is_empty()
        {
            changed = true;
            let existing = self.presets.remove(&to).unwrap_or_default();
            let mut merged: BTreeMap<String, ScriptParams> =
                incoming.into_iter().take(MAX_PRESETS_PER_SCRIPT).collect();
            for (name, params) in existing {
                if merged.len() >= MAX_PRESETS_PER_SCRIPT {
                    break;
                }
                merged.entry(name).or_insert(params);
            }
            if !merged.is_empty() {
                self.presets.insert(to.clone(), merged);
            }
        }

        if let Some(active) = self.active_presets.remove(from) {
            changed = true;
            self.active_presets.insert(to.clone(), active);
        }

        let mut seen = BTreeSet::new();
        let mut new_pinned = Vec::with_capacity(self.pinned.len());
        for (path, name) in std::mem::take(&mut self.pinned) {
            let target = if path == from {
                changed = true;
                to.clone()
            } else {
                path
            };
            if seen.insert((target.clone(), name.clone())) {
                new_pinned.push((target, name));
            }
        }
        self.pinned = new_pinned;

        self.prune_empty();
        changed
    }

    /// Move all saved script state whose path lies under `from_dir` to the
    /// corresponding path under `to_dir` (for example, when renaming or moving
    /// a folder containing scripts). Returns `true` if any state was moved.
    pub fn transfer_script_state_under(&mut self, from_dir: &Path, to_dir: &Path) -> bool {
        if from_dir == to_dir || !rememberable_path(to_dir) {
            return false;
        }
        let matching: BTreeSet<PathBuf> = self
            .selected_script
            .iter()
            .chain(self.scripts.keys())
            .chain(self.presets.keys())
            .chain(self.active_presets.keys())
            .chain(self.pinned.iter().map(|(path, _)| path))
            .filter(|path| path.starts_with(from_dir) && path.as_path() != from_dir)
            .cloned()
            .collect();
        let mut changed = false;
        for old_path in matching {
            if let Ok(rel) = old_path.strip_prefix(from_dir) {
                let new_path = to_dir.join(rel);
                if self.transfer_script_state(&old_path, new_path) {
                    changed = true;
                }
            }
        }
        changed
    }
}

/// Normalize and validate a user-supplied preset name.
pub fn validate_preset_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_PRESET_NAME_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Resolve a script path to its canonical key, falling back to the original path
/// if canonicalization fails (for example, if a file was removed).
pub fn canonical_script_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Handle for reading and writing the Run Script state file.
#[derive(Clone, Debug)]
pub struct ScriptStateStore {
    path: Option<PathBuf>,
}

impl Default for ScriptStateStore {
    fn default() -> Self {
        Self::at(Self::default_path())
    }
}

impl ScriptStateStore {
    pub fn default_path() -> PathBuf {
        data_home().join("based").join("script-state")
    }

    pub fn at(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub fn load(&self) -> ScriptDialogState {
        let Some(path) = &self.path else {
            return ScriptDialogState::default();
        };
        read_state(path)
            .ok()
            .flatten()
            .map_or_else(ScriptDialogState::default, |text| parse(&text))
    }

    /// Persist `state`. Write failures are ignored because script parameter
    /// history is disposable state. When nothing remains to save, the state
    /// file is removed.
    pub fn save(&self, state: &ScriptDialogState) {
        let _ = self.try_save(state);
    }

    pub fn try_save(&self, state: &ScriptDialogState) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        // A failed load must not turn an existing state file into empty state
        // and allow a subsequent draft or preset write to replace it.
        let existing = read_state(path).map_err(|err| {
            std::io::Error::other(format!("Cannot read existing script state at {}: {err}. Back up or recover this file before saving.", path.display()))
        })?;
        if state.is_empty() {
            return match fs::remove_file(path) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                result => result,
            };
        }
        let text = render(state);
        if text.len() as u64 > MAX_STATE_BYTES {
            return Err(std::io::Error::other(
                "Script state would exceed 1 MiB. Shorten your draft or remove unused presets.",
            ));
        }
        if existing.as_deref() == Some(&text) {
            return Ok(());
        }
        atomic_write(path, &text, true)
    }

    /// Relocate persisted Run Script state after a live file or directory move.
    ///
    /// Returns `Ok(false)` without touching disk when no state file exists or
    /// no entries match `from`.
    pub fn transfer_path(&self, from: &Path, to: &Path, is_dir: bool) -> std::io::Result<bool> {
        let Some(path) = &self.path else {
            return Ok(false);
        };
        let Some(text) = read_state(path).map_err(|err| {
            std::io::Error::other(format!(
                "Cannot read existing script state at {}: {err}",
                path.display()
            ))
        })?
        else {
            return Ok(false);
        };
        let mut state = parse(&text);
        let changed = if is_dir {
            state.transfer_script_state_under(from, to)
        } else {
            state.transfer_script_state(from, to.to_path_buf())
        };
        if !changed {
            return Ok(false);
        }
        self.try_save(&state)?;
        Ok(true)
    }
}

fn read_state(path: &Path) -> Result<Option<String>, ReadError> {
    match read_utf8_limited(path, MAX_STATE_BYTES) {
        Ok(text) => Ok(Some(text)),
        Err(ReadError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn rememberable_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

fn sandbox_to_str(sandbox: SandboxDefault) -> &'static str {
    match sandbox {
        SandboxDefault::ReadOnly => "read-only",
        SandboxDefault::WritableDir => "writable-dir",
        SandboxDefault::None => "none",
    }
}

fn parse_sandbox(raw: &str) -> Option<SandboxDefault> {
    match raw {
        "read-only" => Some(SandboxDefault::ReadOnly),
        "writable-dir" => Some(SandboxDefault::WritableDir),
        "none" => Some(SandboxDefault::None),
        _ => None,
    }
}

fn escape_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => {}
            other => out.push(other),
        }
    }
    out
}

fn unescape_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Split `key = value`, stripping at most one space after `=` so empty values
/// and leading/trailing whitespace in saved field text round-trip losslessly.
fn split_key_value(line: &str) -> Option<(&str, &str)> {
    let (key, rest) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let val = rest.strip_prefix(' ').unwrap_or(rest);
    Some((key, val))
}

enum ParseSection {
    Top,
    Ignored,
    Draft(PathBuf),
    Preset {
        script: PathBuf,
        name: Option<String>,
        pinned: bool,
        params: ScriptParams,
    },
}

fn apply_param_entry(entry: &mut ScriptParams, key: &str, val: &str) {
    if key == "sandbox" {
        if let Some(mode) = parse_sandbox(val.trim()) {
            entry.sandbox = Some(mode);
        }
    } else if key == "trusted" {
        entry.trusted = matches!(val.trim(), "true" | "1");
    } else if key == "trusted_hash" {
        let val = val.trim();
        if val.len() == 16 && val.bytes().all(|b| b.is_ascii_hexdigit()) {
            entry.trusted_hash = Some(val.to_ascii_lowercase());
        }
    } else if key == "writable_dir" {
        let path = PathBuf::from(val);
        if rememberable_path(&path) {
            entry.writable_dir = Some(path);
        }
    } else if let Some(field_id) = key.strip_prefix("field.")
        && !field_id.is_empty()
    {
        entry.fields.insert(
            field_id.to_string(),
            SavedFieldValue::Text(unescape_value(val)),
        );
    } else if let Some(field_id) = key.strip_prefix("item.")
        && !field_id.is_empty()
    {
        let item = unescape_value(val);
        if !item.is_empty() {
            match entry.fields.get_mut(field_id) {
                Some(SavedFieldValue::Paths { include, .. }) => include.push(item),
                _ => {
                    entry.fields.insert(
                        field_id.to_string(),
                        SavedFieldValue::Paths {
                            include: vec![item],
                            exclude: Vec::new(),
                        },
                    );
                }
            }
        }
    } else if let Some(field_id) = key.strip_prefix("exclude.")
        && !field_id.is_empty()
    {
        let item = unescape_value(val);
        if !item.is_empty() {
            match entry.fields.get_mut(field_id) {
                Some(SavedFieldValue::Paths { exclude, .. }) => exclude.push(item),
                _ => {
                    entry.fields.insert(
                        field_id.to_string(),
                        SavedFieldValue::Paths {
                            include: Vec::new(),
                            exclude: vec![item],
                        },
                    );
                }
            }
        }
    }
}

fn flush_preset_section(state: &mut ScriptDialogState, section: ParseSection) {
    if let ParseSection::Preset {
        script,
        name: Some(name),
        pinned,
        params,
    } = section
        && state.save_preset(script.clone(), &name, params).is_ok()
        && pinned
        && !state.is_pinned(&script, &name)
    {
        state.pinned.push((script, name));
    }
}

pub fn parse(text: &str) -> ScriptDialogState {
    let mut state = ScriptDialogState::default();
    let mut section = ParseSection::Top;

    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if let Some(script_str) = line
            .strip_prefix("[script ")
            .and_then(|rest| rest.strip_suffix(']'))
        {
            flush_preset_section(&mut state, section);
            let path = PathBuf::from(script_str);
            if rememberable_path(&path)
                && (state.scripts.contains_key(&path) || state.scripts.len() < MAX_SAVED_SCRIPTS)
            {
                section = ParseSection::Draft(path);
            } else {
                section = ParseSection::Ignored;
            }
            continue;
        }

        if let Some(script_str) = line
            .strip_prefix("[preset ")
            .and_then(|rest| rest.strip_suffix(']'))
        {
            flush_preset_section(&mut state, section);
            let path = PathBuf::from(script_str);
            if rememberable_path(&path) {
                section = ParseSection::Preset {
                    script: path,
                    name: None,
                    pinned: false,
                    params: ScriptParams::default(),
                };
            } else {
                section = ParseSection::Ignored;
            }
            continue;
        }

        let Some((key, val)) = split_key_value(line) else {
            continue;
        };

        match &mut section {
            ParseSection::Top => {
                if key == "selected" {
                    let path = PathBuf::from(val);
                    if rememberable_path(&path) {
                        state.selected_script = Some(path);
                    }
                } else if key == "writable_dir" {
                    let path = PathBuf::from(val);
                    if rememberable_path(&path) {
                        state.writable_dir = Some(path);
                    }
                }
            }
            ParseSection::Ignored => {}
            ParseSection::Draft(script_path) => {
                if key == "active_preset" {
                    if let Some(valid) = validate_preset_name(&unescape_value(val)) {
                        state.active_presets.insert(script_path.clone(), valid);
                    }
                } else {
                    let entry = state.scripts.entry(script_path.clone()).or_default();
                    apply_param_entry(entry, key, val);
                }
            }
            ParseSection::Preset {
                name,
                pinned,
                params,
                ..
            } => {
                if key == "name" {
                    if let Some(valid) = validate_preset_name(&unescape_value(val)) {
                        *name = Some(valid);
                    }
                } else if key == "pinned" {
                    *pinned = matches!(val.trim(), "true" | "1");
                } else {
                    apply_param_entry(params, key, val);
                }
            }
        }
    }

    flush_preset_section(&mut state, section);
    state.prune_empty();
    state
}

fn render_params(out: &mut String, params: &ScriptParams) {
    if let Some(sandbox) = params.sandbox {
        out.push_str("sandbox = ");
        out.push_str(sandbox_to_str(sandbox));
        out.push('\n');
    }
    if params.trusted {
        out.push_str("trusted = true\n");
    }
    if let Some(hash) = &params.trusted_hash {
        out.push_str("trusted_hash = ");
        out.push_str(hash);
        out.push('\n');
    }
    if let Some(ref dir) = params.writable_dir
        && rememberable_path(dir)
        && let Some(dir_str) = dir.to_str()
    {
        out.push_str("writable_dir = ");
        out.push_str(dir_str);
        out.push('\n');
    }
    for (id, value) in &params.fields {
        match value {
            SavedFieldValue::Text(text) => {
                out.push_str("field.");
                out.push_str(id);
                out.push_str(" = ");
                out.push_str(&escape_value(text));
                out.push('\n');
            }
            SavedFieldValue::Paths { include, exclude } => {
                for item in include {
                    if !item.is_empty() {
                        out.push_str("item.");
                        out.push_str(id);
                        out.push_str(" = ");
                        out.push_str(&escape_value(item));
                        out.push('\n');
                    }
                }
                for item in exclude {
                    if !item.is_empty() {
                        out.push_str("exclude.");
                        out.push_str(id);
                        out.push_str(" = ");
                        out.push_str(&escape_value(item));
                        out.push('\n');
                    }
                }
            }
        }
    }
}

pub fn render(state: &ScriptDialogState) -> String {
    let mut out = String::from("# based script state (written by based)\n");
    if let Some(ref selected) = state.selected_script
        && rememberable_path(selected)
        && let Some(s) = selected.to_str()
    {
        out.push_str("selected = ");
        out.push_str(s);
        out.push('\n');
    }
    if let Some(ref dir) = state.writable_dir
        && rememberable_path(dir)
        && let Some(dir_str) = dir.to_str()
    {
        out.push_str("writable_dir = ");
        out.push_str(dir_str);
        out.push('\n');
    }

    let mut written = 0usize;
    let script_paths: std::collections::BTreeSet<&PathBuf> = state
        .scripts
        .keys()
        .chain(state.active_presets.keys())
        .collect();
    for path in script_paths {
        if written >= MAX_SAVED_SCRIPTS {
            break;
        }
        let params = state.scripts.get(path).filter(|p| !p.is_empty());
        let active = state.active_preset(path).and_then(validate_preset_name);
        if (params.is_none() && active.is_none()) || !rememberable_path(path) {
            continue;
        }
        let Some(path_str) = path.to_str() else {
            continue;
        };
        out.push('\n');
        out.push_str("[script ");
        out.push_str(path_str);
        out.push_str("]\n");
        if let Some(active_name) = active {
            out.push_str("active_preset = ");
            out.push_str(&escape_value(&active_name));
            out.push('\n');
        }
        if let Some(params) = params {
            render_params(&mut out, params);
        }
        written += 1;
    }

    for (path, preset_map) in &state.presets {
        if preset_map.is_empty() || !rememberable_path(path) {
            continue;
        }
        let Some(path_str) = path.to_str() else {
            continue;
        };
        for (name, params) in preset_map.iter().take(MAX_PRESETS_PER_SCRIPT) {
            let Some(valid_name) = validate_preset_name(name) else {
                continue;
            };
            out.push('\n');
            out.push_str("[preset ");
            out.push_str(path_str);
            out.push_str("]\n");
            out.push_str("name = ");
            out.push_str(&escape_value(&valid_name));
            out.push('\n');
            if state.is_pinned(path, name) {
                out.push_str("pinned = true\n");
            }
            render_params(&mut out, params);
        }
    }

    out
}

/// A bundled example preset embedded in the binary so it can be seeded when
/// installing a bundled script or restored via Run Script's context menu.
#[derive(Clone, Copy, Debug)]
pub struct BundledPreset {
    #[cfg_attr(not(test), allow(dead_code))]
    pub filename: &'static str,
    pub contents: &'static str,
}

pub const BUNDLED_PRESETS: &[BundledPreset] = &[
    BundledPreset {
        filename: "create-a-based-script.preset",
        contents: include_str!("../../examples/presets/create-a-based-script.preset"),
    },
    BundledPreset {
        filename: "greenfield-project-development.preset",
        contents: include_str!("../../examples/presets/greenfield-project-development.preset"),
    },
];

/// A bundled preset parsed and resolved for the active scripts and docs directories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedBundledPreset {
    pub script_filename: String,
    pub name: String,
    pub params: ScriptParams,
    pub uses_docs_dir: bool,
}

/// Missing and modified bundled presets for an installed bundled script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BundledPresetDiff {
    pub missing: Vec<ResolvedBundledPreset>,
    pub modified: Vec<ResolvedBundledPreset>,
}

impl BundledPresetDiff {
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.modified.is_empty()
    }
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && !parent.as_os_str().is_empty()
    {
        return canonicalize_best_effort(parent).join(name);
    }
    path.to_path_buf()
}

/// Parse an embedded `.preset` file into a [`ResolvedBundledPreset`].
pub fn parse_bundled_preset(
    preset: &BundledPreset,
    scripts_dir: &Path,
    docs_dir: &Path,
) -> Option<ResolvedBundledPreset> {
    let scripts_dir_real = canonicalize_best_effort(scripts_dir);
    let docs_dir_real = canonicalize_best_effort(docs_dir);
    let scripts_dir_str = scripts_dir_real.to_str()?;
    let docs_dir_str = docs_dir_real.to_str()?;

    let mut script_filename = None;
    let mut name = None;
    let mut body_field = None;
    let mut params = ScriptParams::default();
    let mut uses_docs_dir = false;
    let mut in_body = false;
    let mut body_lines: Vec<&str> = Vec::new();

    for raw_line in preset.contents.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if !in_body {
            if line == "---" {
                in_body = true;
                continue;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((key, val)) = split_key_value(line) else {
                continue;
            };
            match key {
                "script" => script_filename = Some(val.trim().to_string()),
                "name" => name = validate_preset_name(val),
                "body_field" => {
                    let field = val.trim();
                    if !field.is_empty() {
                        body_field = Some(field.to_string());
                    }
                }
                _ => {
                    let mut resolved = val.to_string();
                    if resolved.contains("@DOCS_DIR@") {
                        uses_docs_dir = true;
                        resolved = resolved.replace("@DOCS_DIR@", docs_dir_str);
                    }
                    if resolved.contains("@SCRIPTS_DIR@") {
                        resolved = resolved.replace("@SCRIPTS_DIR@", scripts_dir_str);
                    }
                    apply_param_entry(&mut params, key, &resolved);
                }
            }
        } else {
            body_lines.push(line);
        }
    }

    if let Some(field) = body_field
        && !body_lines.is_empty()
    {
        params
            .fields
            .insert(field, SavedFieldValue::Text(body_lines.join("\n")));
    }

    Some(ResolvedBundledPreset {
        script_filename: script_filename.filter(|s| !s.is_empty())?,
        name: name?,
        params,
        uses_docs_dir,
    })
}

/// Bundled presets belonging to `script_filename` (in catalog order).
pub fn bundled_presets_for_script(
    script_filename: &OsStr,
    scripts_dir: &Path,
    docs_dir: &Path,
) -> Vec<ResolvedBundledPreset> {
    BUNDLED_PRESETS
        .iter()
        .filter_map(|preset| parse_bundled_preset(preset, scripts_dir, docs_dir))
        .filter(|resolved| OsStr::new(&resolved.script_filename) == script_filename)
        .collect()
}

fn is_default_saved_value(spec: &FieldSpec, value: &SavedFieldValue) -> bool {
    match (&spec.field_type, value) {
        (FieldType::Int, SavedFieldValue::Text(text)) => {
            text.parse::<i64>().ok() == Some(scripts::default_int(spec))
        }
        (FieldType::Bool, SavedFieldValue::Text(text)) => {
            let default_bool = matches!(spec.default.as_deref(), Some("true" | "1"));
            (text == "true") == default_bool
        }
        (FieldType::Choice | FieldType::Slider, SavedFieldValue::Text(text)) => {
            let max_idx = spec.options.len().saturating_sub(1);
            let default_idx = spec
                .default
                .as_deref()
                .and_then(|def| spec.options.iter().position(|o| o == def))
                .unwrap_or(0)
                .min(max_idx);
            spec.options.get(default_idx).map(String::as_str) == Some(text.as_str())
        }
        (FieldType::Paths, SavedFieldValue::Paths { include, exclude }) => {
            include.is_empty() && exclude.is_empty()
        }
        (
            FieldType::Text
            | FieldType::Multiline
            | FieldType::List
            | FieldType::File
            | FieldType::Dir,
            SavedFieldValue::Text(text),
        ) => text.as_str() == spec.default.as_deref().unwrap_or(""),
        _ => false,
    }
}

fn bundled_params_match(
    saved: &ScriptParams,
    bundled: &ScriptParams,
    meta: Option<&ScriptMetadata>,
) -> bool {
    let default_sandbox = meta.map_or(SandboxDefault::ReadOnly, |m| m.sandbox);
    if saved.sandbox.unwrap_or(default_sandbox) != bundled.sandbox.unwrap_or(default_sandbox) {
        return false;
    }
    if saved.writable_dir != bundled.writable_dir {
        return false;
    }
    let all_keys: BTreeSet<&str> = saved
        .fields
        .keys()
        .chain(bundled.fields.keys())
        .map(String::as_str)
        .collect();
    for key in all_keys {
        match (saved.fields.get(key), bundled.fields.get(key)) {
            (Some(a), Some(b)) => {
                if a != b {
                    return false;
                }
            }
            (Some(only), None) | (None, Some(only)) => {
                let is_default = meta
                    .and_then(|m| m.fields.iter().find(|f| f.id == key))
                    .is_some_and(|spec| is_default_saved_value(spec, only));
                if !is_default {
                    return false;
                }
            }
            (None, None) => {}
        }
    }
    true
}

/// Compare saved presets for `script_path` against the bundled presets for that
/// script. Returns an empty diff if `script_path` is not an installed bundled script.
pub fn diff_bundled_presets(
    state: &ScriptDialogState,
    script_path: &Path,
    scripts_dir: &Path,
    docs_dir: &Path,
) -> BundledPresetDiff {
    let mut diff = BundledPresetDiff::default();
    if !scripts::is_installed(script_path, scripts_dir) {
        return diff;
    }
    let Some(filename) = script_path.file_name() else {
        return diff;
    };
    let bundled_presets = bundled_presets_for_script(filename, scripts_dir, docs_dir);
    if bundled_presets.is_empty() {
        return diff;
    }
    let meta = scripts::bundled_script(filename).and_then(|script| {
        std::str::from_utf8(script.bytes)
            .ok()
            .and_then(|text| scripts::parse_metadata(text, Path::new(script.filename)).ok())
    });
    let key = canonical_script_key(script_path);
    let existing = state.presets_for(&key);

    for preset in bundled_presets {
        match existing.and_then(|map| map.get(&preset.name)) {
            None => diff.missing.push(preset),
            Some(saved) => {
                if !bundled_params_match(saved, &preset.params, meta.as_ref()) {
                    diff.modified.push(preset);
                }
            }
        }
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn pin_and_unpin_roundtrip_and_delete_clears_pin() {
        let mut state = ScriptDialogState::default();
        let script = PathBuf::from("/tmp/example-archive.py");
        let mut params = ScriptParams::default();
        params
            .fields
            .insert("name".into(), SavedFieldValue::Text("backup".into()));
        assert_eq!(
            state.save_preset(script.clone(), "Daily", params),
            Ok(false)
        );
        assert!(!state.is_pinned(&script, "Daily"));
        assert!(state.toggle_pin(script.clone(), "Daily".into()));
        assert!(state.is_pinned(&script, "Daily"));
        assert_eq!(
            state.pinned_presets(),
            vec![(script.clone(), "Daily".into())]
        );

        let parsed = parse(&render(&state));
        assert!(parsed.is_pinned(&script, "Daily"));
        assert_eq!(
            parsed.pinned_presets(),
            vec![(script.clone(), "Daily".into())]
        );

        assert!(state.delete_preset(&script, "Daily"));
        assert!(!state.is_pinned(&script, "Daily"));
        assert!(state.pinned_presets().is_empty());
    }

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "based-script-state-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn roundtrips_all_value_shapes_losslessly() {
        let mut state = ScriptDialogState {
            selected_script: Some(PathBuf::from("/home/user/scripts/prompt [v2].py")),
            writable_dir: Some(PathBuf::from("/home/user/backups")),
            scripts: BTreeMap::new(),
            presets: BTreeMap::new(),
            active_presets: BTreeMap::new(),
            pinned: Vec::new(),
        };

        let mut params = ScriptParams {
            sandbox: Some(SandboxDefault::WritableDir),
            writable_dir: Some(PathBuf::from("/home/user/work/my project")),
            fields: BTreeMap::new(),
            trusted: true,
            trusted_hash: Some("0123456789abcdef".to_string()),
        };
        params
            .fields
            .insert("empty".into(), SavedFieldValue::Text(String::new()));
        params.fields.insert(
            "padded".into(),
            SavedFieldValue::Text("  keep spaces ".into()),
        );
        params.fields.insert(
            "multiline".into(),
            SavedFieldValue::Text("line1\nline2\\slash\tindented\r\nend".into()),
        );
        params
            .fields
            .insert("verbose".into(), SavedFieldValue::Text("true".into()));
        params
            .fields
            .insert("count".into(), SavedFieldValue::Text("42".into()));
        params.fields.insert(
            "paths".into(),
            SavedFieldValue::Paths {
                include: vec![
                    "/home/user/a.md".into(),
                    "/home/user/dir with spaces/b.rs".into(),
                ],
                exclude: vec!["*.test.js".into(), "/home/user/docs".into()],
            },
        );

        state.set_script_params(PathBuf::from("/home/user/scripts/prompt [v2].py"), params);

        let rendered = render(&state);
        let parsed = parse(&rendered);
        assert_eq!(parsed, state);
    }

    #[test]
    fn malformed_lines_do_not_drop_valid_entries() {
        let text = "\
# comment
garbage without equals
selected = relative/not-allowed.py
selected = /valid/selected.py

[script relative/bad.py]
field.x = ignored

[script /valid/selected.py]
sandbox = bogus
sandbox = none
writable_dir = relative/dir
writable_dir = /valid/out
field.name = hello
unknown_key = whatever
item.paths = /one
item.paths = /two
exclude.paths = *.tmp
";
        let parsed = parse(text);
        assert_eq!(
            parsed.selected_script,
            Some(PathBuf::from("/valid/selected.py"))
        );
        let params = parsed.scripts.get(Path::new("/valid/selected.py")).unwrap();
        assert_eq!(params.sandbox, Some(SandboxDefault::None));
        assert_eq!(params.writable_dir, Some(PathBuf::from("/valid/out")));
        assert_eq!(
            params.fields.get("name"),
            Some(&SavedFieldValue::Text("hello".into()))
        );
        assert_eq!(
            params.fields.get("paths"),
            Some(&SavedFieldValue::Paths {
                include: vec!["/one".into(), "/two".into()],
                exclude: vec!["*.tmp".into()],
            })
        );
    }

    #[test]
    fn store_saves_loads_prunes_and_removes_when_empty() {
        let dir = temp_dir();
        let path = dir.join("nested/script-state");
        let store = ScriptStateStore::at(path.clone());

        assert_eq!(store.load(), ScriptDialogState::default());

        let mut state = ScriptDialogState {
            selected_script: Some(PathBuf::from("/tmp/a.py")),
            writable_dir: None,
            scripts: BTreeMap::new(),
            presets: BTreeMap::new(),
            active_presets: BTreeMap::new(),
            pinned: Vec::new(),
        };
        let mut params = ScriptParams::default();
        params
            .fields
            .insert("q".into(), SavedFieldValue::Text("needle".into()));
        state.set_script_params(PathBuf::from("/tmp/a.py"), params);
        store.save(&state);

        assert!(path.exists());
        assert_eq!(store.load(), state);

        // Clearing everything deletes the state file.
        store.save(&ScriptDialogState::default());
        assert!(!path.exists());

        // A failed load cannot overwrite or clear the user's original file.
        let oversized = format!("# {}\n", "x".repeat(1100 * 1024));
        fs::write(&path, &oversized).unwrap();
        assert_eq!(store.load(), ScriptDialogState::default());
        assert!(store.try_save(&state).is_err());
        assert!(store.try_save(&ScriptDialogState::default()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), oversized);

        fs::remove_file(&path).unwrap();
        store.try_save(&state).unwrap();
        let original = fs::read_to_string(&path).unwrap();
        let mut large = ScriptParams::default();
        large
            .fields
            .insert("q".into(), SavedFieldValue::Text(oversized));
        state
            .save_preset(PathBuf::from("/tmp/a.py"), "Large", large)
            .unwrap();
        assert!(store.try_save(&state).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn enforces_max_saved_scripts_cap() {
        let mut state = ScriptDialogState::default();
        for i in 0..(MAX_SAVED_SCRIPTS + 10) {
            let mut params = ScriptParams::default();
            params
                .fields
                .insert("k".into(), SavedFieldValue::Text(i.to_string()));
            state.set_script_params(PathBuf::from(format!("/scripts/s-{i:03}.py")), params);
        }
        assert_eq!(state.scripts.len(), MAX_SAVED_SCRIPTS);
    }

    #[test]
    fn presets_roundtrip_isolate_per_script_overwrite_and_delete() {
        let mut state = ScriptDialogState::default();
        let script_a = PathBuf::from("/scripts/a.py");
        let script_b = PathBuf::from("/scripts/b.py");

        let mut p1 = ScriptParams::default();
        p1.fields
            .insert("q".into(), SavedFieldValue::Text("alpha".into()));
        assert_eq!(
            state.save_preset(script_a.clone(), "Work | [1]", p1.clone()),
            Ok(false)
        );
        // Empty (all-defaults) preset is preserved.
        assert_eq!(
            state.save_preset(script_a.clone(), "Defaults", ScriptParams::default()),
            Ok(false)
        );
        // Same preset name on another script is independent.
        let mut p2 = ScriptParams::default();
        p2.fields
            .insert("q".into(), SavedFieldValue::Text("beta".into()));
        assert_eq!(
            state.save_preset(script_b.clone(), "Work | [1]", p2.clone()),
            Ok(false)
        );

        let parsed = parse(&render(&state));
        assert_eq!(parsed, state);
        assert!(!parsed.is_empty());

        // Overwrite existing preset on script_a without touching script_b.
        let mut p1_updated = ScriptParams::default();
        p1_updated
            .fields
            .insert("q".into(), SavedFieldValue::Text("alpha-2".into()));
        assert_eq!(
            state.save_preset(script_a.clone(), "  Work | [1] ", p1_updated.clone()),
            Ok(true)
        );
        assert_eq!(
            state.presets_for(&script_a).unwrap().get("Work | [1]"),
            Some(&p1_updated)
        );
        assert_eq!(
            state.presets_for(&script_b).unwrap().get("Work | [1]"),
            Some(&p2)
        );

        // Delete presets and verify empty outer map is pruned.
        assert!(state.delete_preset(&script_b, "Work | [1]"));
        assert!(!state.delete_preset(&script_b, "Work | [1]"));
        assert!(state.presets_for(&script_b).is_none());
        assert!(!state.presets.contains_key(&script_b));

        // Invalid names and cap enforcement.
        assert!(
            state
                .save_preset(script_a.clone(), "   ", ScriptParams::default())
                .is_err()
        );
        assert!(
            state
                .save_preset(script_a.clone(), "bad\nname", ScriptParams::default())
                .is_err()
        );
        for i in 0..MAX_PRESETS_PER_SCRIPT {
            let _ = state.save_preset(
                script_b.clone(),
                &format!("preset-{i:02}"),
                ScriptParams::default(),
            );
        }
        assert!(
            state
                .save_preset(script_b.clone(), "overflow", ScriptParams::default())
                .is_err()
        );
    }

    #[test]
    fn active_preset_roundtrips_and_prunes_on_delete() {
        let script = PathBuf::from("/tmp/example.py");
        let mut state = ScriptDialogState::default();
        assert_eq!(
            state.save_preset(script.clone(), "Fast", ScriptParams::default()),
            Ok(false)
        );
        state.active_presets.insert(script.clone(), "Fast".into());

        let parsed = parse(&render(&state));
        assert_eq!(parsed.active_preset(&script), Some("Fast"));

        assert!(state.delete_preset(&script, "Fast"));
        assert_eq!(state.active_preset(&script), None);
    }

    #[test]
    fn bundled_presets_match_examples_directory() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/presets");
        let mut disk_files: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let name = entry.file_name().to_string_lossy().into_owned();
                (entry.file_type().ok()?.is_file() && name.ends_with(".preset")).then_some(name)
            })
            .collect();
        disk_files.sort();
        let mut bundled_files: Vec<String> = BUNDLED_PRESETS
            .iter()
            .map(|preset| preset.filename.to_string())
            .collect();
        bundled_files.sort();
        assert_eq!(bundled_files, disk_files);

        let scripts_dir = Path::new("/tmp/based-test-scripts");
        let docs_dir = Path::new("/tmp/based-test-docs");
        for preset in BUNDLED_PRESETS {
            let on_disk = fs::read_to_string(root.join(preset.filename)).unwrap();
            assert_eq!(preset.contents, on_disk, "{}", preset.filename);
            let parsed = parse_bundled_preset(preset, scripts_dir, docs_dir)
                .unwrap_or_else(|| panic!("failed to parse {}", preset.filename));
            assert!(
                scripts::bundled_script(OsStr::new(&parsed.script_filename)).is_some(),
                "preset {} targets unknown bundled script {}",
                preset.filename,
                parsed.script_filename
            );
            assert!(!parsed.name.is_empty());
        }
    }

    #[test]
    fn bundled_presets_detect_missing_modified_and_ignore_explicit_defaults() {
        let dir =
            std::env::temp_dir().join(format!("based-bundled-presets-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let scripts_dir = dir.join("scripts");
        let docs_dir = dir.join("docs");
        let external_dir = dir.join("external");
        fs::create_dir_all(&external_dir).unwrap();

        let packer = scripts::bundled_script(OsStr::new("prompt-packer.py")).unwrap();
        let installed_packer = scripts::install_bundled_script(packer, &scripts_dir).unwrap();
        let archive = scripts::bundled_script(OsStr::new("create-archive.sh")).unwrap();
        let installed_archive = scripts::install_bundled_script(archive, &scripts_dir).unwrap();

        // ensure_bundled_scripts_doc writes docs/scripts.md once without overwriting.
        let doc_path = scripts::ensure_bundled_scripts_doc(&docs_dir).unwrap();
        assert_eq!(
            fs::read_to_string(&doc_path).unwrap(),
            scripts::BUNDLED_SCRIPTS_DOC
        );
        fs::write(&doc_path, "custom doc\n").unwrap();
        scripts::ensure_bundled_scripts_doc(&docs_dir).unwrap();
        assert_eq!(fs::read_to_string(&doc_path).unwrap(), "custom doc\n");

        let mut state = ScriptDialogState::default();

        // External copy of prompt-packer.py is ignored.
        let external_packer = external_dir.join("prompt-packer.py");
        fs::write(&external_packer, packer.bytes).unwrap();
        assert!(diff_bundled_presets(&state, &external_packer, &scripts_dir, &docs_dir).is_empty());

        // Bundled script with no presets returns an empty diff.
        assert!(
            diff_bundled_presets(&state, &installed_archive, &scripts_dir, &docs_dir).is_empty()
        );

        // Installed prompt-packer.py reports both bundled presets as missing.
        let diff = diff_bundled_presets(&state, &installed_packer, &scripts_dir, &docs_dir);
        assert_eq!(diff.missing.len(), 2);
        assert!(diff.modified.is_empty());

        let key = canonical_script_key(&installed_packer);
        for preset in diff.missing {
            state
                .save_preset(key.clone(), &preset.name, preset.params)
                .unwrap();
        }
        assert!(
            diff_bundled_presets(&state, &installed_packer, &scripts_dir, &docs_dir).is_empty()
        );

        // Explicit default slider values and default sandbox mode still match bundled.
        let mut explicit_defaults = state
            .presets_for(&key)
            .unwrap()
            .get("Create a Based Script!")
            .unwrap()
            .clone();
        explicit_defaults.sandbox = Some(SandboxDefault::ReadOnly);
        explicit_defaults
            .fields
            .insert("max_file_size".into(), SavedFieldValue::Text("1M".into()));
        explicit_defaults
            .fields
            .insert("max_total_size".into(), SavedFieldValue::Text("8M".into()));
        state
            .save_preset(key.clone(), "Create a Based Script!", explicit_defaults)
            .unwrap();
        assert!(
            diff_bundled_presets(&state, &installed_packer, &scripts_dir, &docs_dir).is_empty()
        );

        // Modifying one preset and deleting the other reports one modified and one missing.
        let mut edited = state
            .presets_for(&key)
            .unwrap()
            .get("Create a Based Script!")
            .unwrap()
            .clone();
        edited.fields.insert(
            "prompt".into(),
            SavedFieldValue::Text("Edited prompt".into()),
        );
        state
            .save_preset(key.clone(), "Create a Based Script!", edited)
            .unwrap();
        assert!(state.delete_preset(&key, "Greenfield Project Development"));

        let diff = diff_bundled_presets(&state, &installed_packer, &scripts_dir, &docs_dir);
        assert_eq!(diff.missing.len(), 1);
        assert_eq!(diff.missing[0].name, "Greenfield Project Development");
        assert_eq!(diff.modified.len(), 1);
        assert_eq!(diff.modified[0].name, "Create a Based Script!");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn transfer_script_state_moves_draft_presets_active_and_pins() {
        let mut state = ScriptDialogState::default();
        let src = PathBuf::from("/tmp/browsed/tool.py");
        let dst = PathBuf::from("/home/user/.local/share/based/scripts/tool.py");
        let other = PathBuf::from("/home/user/.local/share/based/scripts/other.py");

        state.selected_script = Some(src.clone());

        let mut draft = ScriptParams {
            sandbox: Some(SandboxDefault::None),
            ..Default::default()
        };
        draft
            .fields
            .insert("q".into(), SavedFieldValue::Text("draft-val".into()));
        state.set_script_params(src.clone(), draft.clone());

        let mut preset_params = ScriptParams::default();
        preset_params
            .fields
            .insert("q".into(), SavedFieldValue::Text("preset-val".into()));
        state
            .save_preset(src.clone(), "MyPresets", preset_params.clone())
            .unwrap();
        state
            .save_preset(other.clone(), "Other", ScriptParams::default())
            .unwrap();
        state.active_presets.insert(src.clone(), "MyPresets".into());
        assert!(state.toggle_pin(other.clone(), "Other".into()));
        assert!(state.toggle_pin(src.clone(), "MyPresets".into()));

        assert!(state.transfer_script_state(&src, dst.clone()));

        assert_eq!(state.selected_script.as_ref(), Some(&dst));
        assert!(!state.scripts.contains_key(&src));
        assert_eq!(state.scripts.get(&dst), Some(&draft));
        assert!(state.presets_for(&src).is_none());
        assert_eq!(
            state.presets_for(&dst).and_then(|m| m.get("MyPresets")),
            Some(&preset_params)
        );
        assert_eq!(state.active_preset(&src), None);
        assert_eq!(state.active_preset(&dst), Some("MyPresets"));
        assert_eq!(
            state.pinned_presets(),
            vec![
                (other.clone(), "Other".into()),
                (dst.clone(), "MyPresets".into()),
            ]
        );

        let parsed = parse(&render(&state));
        assert_eq!(parsed, state);

        // No-op when source has no remaining state, same path, or relative destination.
        assert!(!state.transfer_script_state(&src, dst.clone()));
        assert!(!state.transfer_script_state(&dst, dst.clone()));
        assert!(!state.transfer_script_state(&dst, PathBuf::from("relative/tool.py")));
    }

    #[test]
    fn transfer_script_state_merges_leftover_destination_presets_and_respects_cap() {
        let mut state = ScriptDialogState::default();
        let src = PathBuf::from("/tmp/browsed/tool.py");
        let dst = PathBuf::from("/home/user/.local/share/based/scripts/tool.py");

        // Leftover presets at dst from a previous "Delete script only".
        let mut stale = ScriptParams::default();
        stale
            .fields
            .insert("q".into(), SavedFieldValue::Text("stale".into()));
        state.save_preset(dst.clone(), "MyPresets", stale).unwrap();
        let mut kept = ScriptParams::default();
        kept.fields
            .insert("q".into(), SavedFieldValue::Text("kept".into()));
        state
            .save_preset(dst.clone(), "Leftover", kept.clone())
            .unwrap();
        assert!(state.toggle_pin(dst.clone(), "MyPresets".into()));

        // Incoming preset with the same name plus another preset.
        let mut fresh = ScriptParams::default();
        fresh
            .fields
            .insert("q".into(), SavedFieldValue::Text("fresh".into()));
        state
            .save_preset(src.clone(), "MyPresets", fresh.clone())
            .unwrap();
        assert!(state.toggle_pin(src.clone(), "MyPresets".into()));

        assert!(state.transfer_script_state(&src, dst.clone()));
        let presets = state.presets_for(&dst).unwrap();
        assert_eq!(presets.get("MyPresets"), Some(&fresh));
        assert_eq!(presets.get("Leftover"), Some(&kept));
        // Duplicate pin on (dst, "MyPresets") is deduplicated.
        assert_eq!(
            state.pinned_presets(),
            vec![(dst.clone(), "MyPresets".into())]
        );

        // Cap enforcement: incoming presets take precedence over leftover destination presets.
        let mut capped = ScriptDialogState::default();
        for i in 0..5 {
            capped
                .save_preset(
                    dst.clone(),
                    &format!("zzz-leftover-{i:02}"),
                    ScriptParams::default(),
                )
                .unwrap();
        }
        assert!(capped.toggle_pin(dst.clone(), "zzz-leftover-04".into()));
        for i in 0..MAX_PRESETS_PER_SCRIPT {
            capped
                .save_preset(
                    src.clone(),
                    &format!("incoming-{i:02}"),
                    ScriptParams::default(),
                )
                .unwrap();
        }
        assert!(capped.transfer_script_state(&src, dst.clone()));
        let merged = capped.presets_for(&dst).unwrap();
        assert_eq!(merged.len(), MAX_PRESETS_PER_SCRIPT);
        assert!(merged.contains_key("incoming-00"));
        assert!(!merged.contains_key("zzz-leftover-04"));
        assert!(capped.pinned_presets().is_empty());
    }

    #[test]
    fn rename_preset_updates_active_and_pin_and_rejects_collisions() {
        let mut state = ScriptDialogState::default();
        let script = PathBuf::from("/scripts/tool.py");
        let other = PathBuf::from("/scripts/other.py");

        let mut p1 = ScriptParams::default();
        p1.fields
            .insert("q".into(), SavedFieldValue::Text("one".into()));
        state
            .save_preset(script.clone(), "Old", p1.clone())
            .unwrap();
        state
            .save_preset(script.clone(), "Taken", ScriptParams::default())
            .unwrap();
        state
            .save_preset(other.clone(), "Other", ScriptParams::default())
            .unwrap();
        state.active_presets.insert(script.clone(), "Old".into());
        assert!(state.toggle_pin(other.clone(), "Other".into()));
        assert!(state.toggle_pin(script.clone(), "Old".into()));

        assert!(state.rename_preset(&script, "Old", "Taken").is_err());
        assert!(state.rename_preset(&script, "Old", "   ").is_err());
        assert!(state.rename_preset(&script, "Missing", "New").is_err());
        assert_eq!(
            state.rename_preset(&script, "Old", "  New  "),
            Ok("New".into())
        );

        assert!(state.presets_for(&script).unwrap().get("Old").is_none());
        assert_eq!(state.presets_for(&script).unwrap().get("New"), Some(&p1));
        assert_eq!(state.active_preset(&script), Some("New"));
        assert_eq!(
            state.pinned_presets(),
            vec![(other, "Other".into()), (script, "New".into())]
        );
    }

    #[test]
    fn relink_preset_moves_single_preset_and_pin_and_rejects_collisions() {
        let mut state = ScriptDialogState::default();
        let old_script = PathBuf::from("/deleted/tool.py");
        let new_script = PathBuf::from("/scripts/tool.py");

        let mut p1 = ScriptParams::default();
        p1.fields
            .insert("q".into(), SavedFieldValue::Text("alpha".into()));
        let mut p2 = ScriptParams::default();
        p2.fields
            .insert("q".into(), SavedFieldValue::Text("beta".into()));
        state
            .save_preset(old_script.clone(), "Keep", p1.clone())
            .unwrap();
        state
            .save_preset(old_script.clone(), "MoveMe", p2.clone())
            .unwrap();
        state
            .save_preset(new_script.clone(), "Existing", ScriptParams::default())
            .unwrap();
        state
            .active_presets
            .insert(old_script.clone(), "MoveMe".into());
        assert!(state.toggle_pin(old_script.clone(), "MoveMe".into()));

        assert!(
            state
                .relink_preset(&old_script, "MoveMe", PathBuf::from("relative.py"))
                .is_err()
        );
        assert!(
            state
                .relink_preset(&old_script, "MoveMe", new_script.clone())
                .is_ok()
        );

        assert_eq!(
            state.presets_for(&old_script).unwrap().get("Keep"),
            Some(&p1)
        );
        assert!(
            state
                .presets_for(&old_script)
                .unwrap()
                .get("MoveMe")
                .is_none()
        );
        assert_eq!(
            state.presets_for(&new_script).unwrap().get("MoveMe"),
            Some(&p2)
        );
        assert_eq!(state.active_preset(&old_script), None);
        assert_eq!(
            state.pinned_presets(),
            vec![(new_script.clone(), "MoveMe".into())]
        );

        // Collision on destination is rejected without mutating either side.
        state
            .save_preset(old_script.clone(), "Existing", p1.clone())
            .unwrap();
        assert!(
            state
                .relink_preset(&old_script, "Existing", new_script.clone())
                .is_err()
        );
        assert_eq!(
            state.presets_for(&old_script).unwrap().get("Existing"),
            Some(&p1)
        );
    }

    #[test]
    fn transfer_path_relocates_single_file_and_directory_subtrees() {
        let dir = temp_dir();
        let store = ScriptStateStore::at(dir.join("script-state"));

        // Missing state file is a no-op.
        assert!(
            !store
                .transfer_path(Path::new("/a/tool.py"), Path::new("/b/tool.py"), false)
                .unwrap()
        );

        let old_dir = PathBuf::from("/workspace/scripts");
        let new_dir = PathBuf::from("/workspace/tools");
        let s1 = old_dir.join("one.py");
        let s2 = old_dir.join("nested/two.py");
        let sibling = PathBuf::from("/workspace/scripts-other/stay.py");

        let mut state = ScriptDialogState {
            selected_script: Some(s1.clone()),
            ..Default::default()
        };
        let mut params = ScriptParams::default();
        params
            .fields
            .insert("q".into(), SavedFieldValue::Text("hello".into()));
        state.save_preset(s1.clone(), "P1", params.clone()).unwrap();
        state.save_preset(s2.clone(), "P2", params.clone()).unwrap();
        state
            .save_preset(sibling.clone(), "Stay", params.clone())
            .unwrap();
        state.active_presets.insert(s1.clone(), "P1".into());
        assert!(state.toggle_pin(s2.clone(), "P2".into()));
        store.try_save(&state).unwrap();

        // Unrelated file move does not rewrite state.
        assert!(
            !store
                .transfer_path(Path::new("/unrelated.txt"), Path::new("/moved.txt"), false)
                .unwrap()
        );

        // Single-file rename moves just that script's state.
        let s1_renamed = old_dir.join("one-renamed.py");
        assert!(store.transfer_path(&s1, &s1_renamed, false).unwrap());
        let after_file = store.load();
        assert_eq!(after_file.selected_script.as_ref(), Some(&s1_renamed));
        assert!(after_file.presets_for(&s1).is_none());
        assert_eq!(
            after_file
                .presets_for(&s1_renamed)
                .and_then(|m| m.get("P1")),
            Some(&params)
        );
        assert_eq!(after_file.active_preset(&s1_renamed), Some("P1"));

        // Directory rename relocates all nested scripts without touching sibling directories.
        assert!(store.transfer_path(&old_dir, &new_dir, true).unwrap());
        let after_dir = store.load();
        let s1_final = new_dir.join("one-renamed.py");
        let s2_final = new_dir.join("nested/two.py");
        assert_eq!(after_dir.selected_script.as_ref(), Some(&s1_final));
        assert!(after_dir.presets_for(&s1_renamed).is_none());
        assert!(after_dir.presets_for(&s2).is_none());
        assert_eq!(
            after_dir.presets_for(&s1_final).and_then(|m| m.get("P1")),
            Some(&params)
        );
        assert_eq!(
            after_dir.presets_for(&s2_final).and_then(|m| m.get("P2")),
            Some(&params)
        );
        assert_eq!(after_dir.active_preset(&s1_final), Some("P1"));
        assert_eq!(after_dir.pinned_presets(), vec![(s2_final, "P2".into())]);
        assert_eq!(
            after_dir.presets_for(&sibling).and_then(|m| m.get("Stay")),
            Some(&params)
        );

        let _ = fs::remove_dir_all(dir);
    }
}
