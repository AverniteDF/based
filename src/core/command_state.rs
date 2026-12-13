//! Persistent state for Run Command (`$XDG_DATA_HOME/based/commands`).
//!
//! Stores saved shell commands, their working directory, sandbox mode,
//! writable folder, status-bar pins, unsandboxed trust hashes, and the last
//! active page of the Run Command or Script dialog. Plain text, atomic writes.

use std::collections::BTreeMap;
use std::fs;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

use super::fsutil::{ReadError, atomic_write, data_home, read_utf8_limited};
use super::scripts::SandboxDefault;

/// Refuse unexpectedly large state files.
const MAX_STATE_BYTES: u64 = 1024 * 1024;

/// Maximum number of saved commands.
pub const MAX_SAVED_COMMANDS: usize = 128;

/// Maximum length of a command name in Unicode scalar values.
pub const MAX_COMMAND_NAME_CHARS: usize = 64;

/// Which tab of the Run Command or Script dialog was last active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunDialogPage {
    #[default]
    Commands,
    Scripts,
}

impl RunDialogPage {
    fn as_str(self) -> &'static str {
        match self {
            Self::Commands => "commands",
            Self::Scripts => "scripts",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "commands" => Some(Self::Commands),
            "scripts" => Some(Self::Scripts),
            _ => None,
        }
    }
}

/// Where a command's output is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommandOutput {
    #[default]
    DocumentTab,
    None,
}

impl CommandOutput {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DocumentTab => "document-tab",
            Self::None => "none",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "document-tab" => Some(Self::DocumentTab),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// A saved, reusable shell command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandConfig {
    pub name: String,
    pub command: String,
    /// `None` uses the active folder (Folder Sidebar root → active document's
    /// folder → home). `Some(path)` runs in that explicit folder.
    pub working_dir: Option<PathBuf>,
    pub sandbox: SandboxDefault,
    pub writable_dir: Option<PathBuf>,
    /// Where to send command output (`DocumentTab` or `None`).
    pub output: CommandOutput,
    /// User pre-approved this exact command for unsandboxed runs; effective
    /// only while `trusted_hash` matches `trusted_command_hash(self)`.
    pub trusted: bool,
    pub trusted_hash: Option<String>,
}

impl CommandConfig {
    pub fn new(name: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            command: command.into(),
            working_dir: None,
            sandbox: SandboxDefault::ReadOnly,
            writable_dir: None,
            output: CommandOutput::DocumentTab,
            trusted: false,
            trusted_hash: None,
        }
    }

    /// True when this command is trusted for unsandboxed execution and its
    /// saved content still matches the hash recorded when trust was granted.
    pub fn is_trusted_unsandboxed(&self) -> bool {
        self.sandbox == SandboxDefault::None
            && self.trusted
            && self
                .trusted_hash
                .as_deref()
                .is_some_and(|saved| saved == trusted_command_hash(self))
    }

    /// Mark this command as trusted for unsandboxed execution at its current
    /// definition.
    pub fn grant_trust(&mut self) {
        self.trusted = true;
        self.trusted_hash = Some(trusted_command_hash(self));
    }

    /// Revoke any unsandboxed trust (e.g. after editing the command).
    pub fn clear_trust(&mut self) {
        self.trusted = false;
        self.trusted_hash = None;
    }
}

/// Deterministic SHA-256 hash of a command's security-relevant fields.
pub fn trusted_command_hash(config: &CommandConfig) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"based-command-v1\0");
    hasher.update(config.command.as_bytes());
    hasher.update(b"\0");
    if let Some(dir) = &config.working_dir {
        hasher.update(dir.as_os_str().as_encoded_bytes());
    }
    hasher.update(b"\0");
    hasher.update(sandbox_str(config.sandbox).as_bytes());
    hasher.update(b"\0");
    if let Some(dir) = &config.writable_dir {
        hasher.update(dir.as_os_str().as_encoded_bytes());
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Validate a saved command name.
pub fn validate_command_name(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a command name.");
    }
    if trimmed.chars().count() > MAX_COMMAND_NAME_CHARS {
        return Err("Command name must be at most 64 characters.");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Command name cannot contain control characters.");
    }
    Ok(trimmed.to_string())
}

/// Top-level persisted state for Run Command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandState {
    pub last_page: RunDialogPage,
    pub selected_command: Option<String>,
    pub writable_dir: Option<PathBuf>,
    pub commands: BTreeMap<String, CommandConfig>,
    pub pinned: Vec<String>,
}

impl CommandState {
    pub fn is_pinned(&self, name: &str) -> bool {
        self.pinned.iter().any(|p| p == name)
    }

    pub fn set_pinned(&mut self, name: &str, pinned: bool) {
        if pinned {
            if self.commands.contains_key(name) && !self.is_pinned(name) {
                self.pinned.push(name.to_string());
            }
        } else {
            self.pinned.retain(|p| p != name);
        }
    }

    pub fn pinned_commands(&self) -> Vec<&CommandConfig> {
        self.pinned
            .iter()
            .filter_map(|name| self.commands.get(name))
            .collect()
    }

    pub fn upsert(&mut self, config: CommandConfig) -> Result<(), &'static str> {
        if !self.commands.contains_key(&config.name) && self.commands.len() >= MAX_SAVED_COMMANDS {
            return Err("Maximum number of saved commands reached.");
        }
        self.commands.insert(config.name.clone(), config);
        Ok(())
    }

    pub fn rename(&mut self, old_name: &str, new_name: &str) -> Result<(), &'static str> {
        let new_name = validate_command_name(new_name)?;
        if old_name == new_name {
            return Ok(());
        }
        if self.commands.contains_key(&new_name) {
            return Err("A command with that name already exists.");
        }
        let Some(mut cfg) = self.commands.remove(old_name) else {
            return Err("Command not found.");
        };
        cfg.name = new_name.clone();
        self.commands.insert(new_name.clone(), cfg);
        for pin in &mut self.pinned {
            if pin == old_name {
                *pin = new_name.clone();
            }
        }
        if self.selected_command.as_deref() == Some(old_name) {
            self.selected_command = Some(new_name);
        }
        Ok(())
    }

    pub fn delete(&mut self, name: &str) {
        self.commands.remove(name);
        self.pinned.retain(|p| p != name);
        if self.selected_command.as_deref() == Some(name) {
            self.selected_command = None;
        }
    }

    pub fn prune(&mut self) {
        self.pinned.retain(|name| self.commands.contains_key(name));
        if let Some(sel) = &self.selected_command
            && !self.commands.contains_key(sel)
        {
            self.selected_command = None;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.last_page == RunDialogPage::default()
            && self.selected_command.is_none()
            && self.writable_dir.is_none()
            && self.commands.is_empty()
            && self.pinned.is_empty()
    }

    pub fn serialize(&self) -> String {
        let mut out = String::new();
        out.push_str("version = 1\n");
        if self.last_page != RunDialogPage::default() {
            out.push_str(&format!("last_page = {}\n", self.last_page.as_str()));
        }
        if let Some(sel) = &self.selected_command {
            out.push_str(&format!("selected = {}\n", escape_value(sel)));
        }
        if let Some(dir) = &self.writable_dir {
            out.push_str(&format!(
                "writable_dir = {}\n",
                escape_value(&dir.to_string_lossy())
            ));
        }
        for pin in &self.pinned {
            if self.commands.contains_key(pin) {
                out.push_str(&format!("pinned = {}\n", escape_value(pin)));
            }
        }
        for cfg in self.commands.values() {
            out.push('\n');
            out.push_str("[command]\n");
            out.push_str(&format!("name = {}\n", escape_value(&cfg.name)));
            out.push_str(&format!("command = {}\n", escape_value(&cfg.command)));
            if let Some(dir) = &cfg.working_dir {
                out.push_str(&format!(
                    "working_dir = {}\n",
                    escape_value(&dir.to_string_lossy())
                ));
            }
            out.push_str(&format!("sandbox = {}\n", sandbox_str(cfg.sandbox)));
            if let Some(dir) = &cfg.writable_dir {
                out.push_str(&format!(
                    "writable_dir = {}\n",
                    escape_value(&dir.to_string_lossy())
                ));
            }
            if cfg.output != CommandOutput::DocumentTab {
                out.push_str(&format!("output = {}\n", cfg.output.as_str()));
            }
            if cfg.trusted {
                out.push_str("trusted = true\n");
            }
            if let Some(hash) = &cfg.trusted_hash {
                out.push_str(&format!("trusted_hash = {}\n", escape_value(hash)));
            }
        }
        out
    }

    pub fn parse(text: &str) -> Self {
        let mut state = Self::default();
        let mut current: Option<CommandConfig> = None;

        let commit = |state: &mut Self, current: &mut Option<CommandConfig>| {
            if let Some(cfg) = current.take()
                && validate_command_name(&cfg.name).is_ok()
                && state.commands.len() < MAX_SAVED_COMMANDS
            {
                state.commands.insert(cfg.name.clone(), cfg);
            }
        };

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line == "[command]" {
                commit(&mut state, &mut current);
                current = Some(CommandConfig::new("", ""));
                continue;
            }
            let Some((key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let raw_val = raw_val.trim();
            let Some(val) = unescape_value(raw_val) else {
                continue;
            };

            if let Some(cfg) = current.as_mut() {
                match key {
                    "name" => cfg.name = val,
                    "command" => cfg.command = val,
                    "working_dir" if !val.is_empty() => cfg.working_dir = Some(PathBuf::from(val)),
                    "sandbox" => {
                        if let Some(mode) = parse_sandbox(&val) {
                            cfg.sandbox = mode;
                        }
                    }
                    "writable_dir" if !val.is_empty() => {
                        cfg.writable_dir = Some(PathBuf::from(val));
                    }
                    "output" => {
                        if let Some(output) = CommandOutput::parse(&val) {
                            cfg.output = output;
                        }
                    }
                    "trusted" => cfg.trusted = val == "true",
                    "trusted_hash" if !val.is_empty() => cfg.trusted_hash = Some(val),
                    _ => {}
                }
            } else {
                match key {
                    "last_page" => {
                        if let Some(page) = RunDialogPage::parse(&val) {
                            state.last_page = page;
                        }
                    }
                    "selected" if !val.is_empty() => state.selected_command = Some(val),
                    "writable_dir" if !val.is_empty() => {
                        state.writable_dir = Some(PathBuf::from(val));
                    }
                    "pinned" if !val.is_empty() && !state.pinned.contains(&val) => {
                        state.pinned.push(val);
                    }
                    _ => {}
                }
            }
        }
        commit(&mut state, &mut current);
        state.prune();
        state
    }
}

/// Handle for reading and writing `$XDG_DATA_HOME/based/commands`.
#[derive(Clone, Debug)]
pub struct CommandStateStore {
    path: PathBuf,
}

impl Default for CommandStateStore {
    fn default() -> Self {
        Self {
            path: data_home().join("based/commands"),
        }
    }
}

impl CommandStateStore {
    #[cfg(test)]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load(&self) -> CommandState {
        match read_utf8_limited(&self.path, MAX_STATE_BYTES) {
            Ok(text) => CommandState::parse(&text),
            Err(ReadError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                CommandState::default()
            }
            Err(_) => CommandState::default(),
        }
    }

    pub fn save(&self, state: &CommandState) -> std::io::Result<()> {
        let mut cleaned = state.clone();
        cleaned.prune();
        if cleaned.is_empty() {
            match fs::remove_file(&self.path) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(err) => return Err(err),
            }
        }
        let encoded = cleaned.serialize();
        if let Ok(existing) = read_utf8_limited(&self.path, MAX_STATE_BYTES)
            && existing == encoded
        {
            return Ok(());
        }
        atomic_write(&self.path, &encoded, true)
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn sandbox_str(mode: SandboxDefault) -> &'static str {
    match mode {
        SandboxDefault::ReadOnly => "read-only",
        SandboxDefault::WritableDir => "writable-dir",
        SandboxDefault::None => "none",
    }
}

fn parse_sandbox(raw: &str) -> Option<SandboxDefault> {
    match raw.trim() {
        "read-only" => Some(SandboxDefault::ReadOnly),
        "writable-dir" => Some(SandboxDefault::WritableDir),
        "none" => Some(SandboxDefault::None),
        _ => None,
    }
}

fn escape_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn unescape_value(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_multiline_and_trust() {
        let mut state = CommandState {
            last_page: RunDialogPage::Scripts,
            selected_command: Some("Dev Server".into()),
            writable_dir: Some(PathBuf::from("/tmp/work")),
            ..Default::default()
        };
        let mut cfg = CommandConfig::new("Dev Server", "echo \"hello\"\ncargo run --release");
        cfg.working_dir = Some(PathBuf::from("/home/user/proj"));
        cfg.sandbox = SandboxDefault::None;
        cfg.output = CommandOutput::None;
        cfg.grant_trust();
        assert!(cfg.is_trusted_unsandboxed());

        state.upsert(cfg).unwrap();
        state.set_pinned("Dev Server", true);

        let serialized = state.serialize();
        let parsed = CommandState::parse(&serialized);
        assert_eq!(parsed, state);
        assert_eq!(parsed.commands["Dev Server"].output, CommandOutput::None);
        assert!(parsed.commands["Dev Server"].is_trusted_unsandboxed());
    }

    #[test]
    fn editing_command_invalidates_trust() {
        let mut cfg = CommandConfig::new("Run", "echo safe");
        cfg.sandbox = SandboxDefault::None;
        cfg.grant_trust();
        assert!(cfg.is_trusted_unsandboxed());

        cfg.command = "echo modified".into();
        assert!(!cfg.is_trusted_unsandboxed());
    }

    #[test]
    fn rename_updates_pins_and_selection() {
        let mut state = CommandState::default();
        state.upsert(CommandConfig::new("Old", "ls")).unwrap();
        state.set_pinned("Old", true);
        state.selected_command = Some("Old".into());

        state.rename("Old", "New").unwrap();
        assert!(!state.commands.contains_key("Old"));
        assert!(state.commands.contains_key("New"));
        assert_eq!(state.pinned, vec!["New".to_string()]);
        assert_eq!(state.selected_command.as_deref(), Some("New"));
    }

    #[test]
    fn store_writes_and_cleans_up_empty() {
        let dir = std::env::temp_dir().join(format!("based-cmd-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let store = CommandStateStore::new(dir.join("commands"));

        assert_eq!(store.load(), CommandState::default());

        let mut state = CommandState::default();
        state.upsert(CommandConfig::new("Ping", "echo hi")).unwrap();
        store.save(&state).unwrap();
        assert!(store.path().exists());
        assert_eq!(store.load(), state);

        state.delete("Ping");
        store.save(&state).unwrap();
        assert!(!store.path().exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
