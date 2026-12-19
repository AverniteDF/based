//! Script metadata parsing, discovery, invocation building and sandboxed execution (no GTK).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
#[cfg(test)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use super::fsutil::{copy_file_noreplace, data_home, write_bytes_atomic};
pub use super::process::is_executable_file;
use super::process::{SandboxBuildError, build_sandboxed_command, find_in_path};
use super::process_stream::{StreamEvent, run_streaming_prepared};

/// A bundled example script embedded in the binary so it can be restored or
/// reinstalled from Run Script even when the source repository is absent.
#[derive(Clone, Copy, Debug)]
pub struct BundledScript {
    pub filename: &'static str,
    pub bytes: &'static [u8],
}

impl BundledScript {
    /// Display name parsed from the bundled script's metadata, falling back to its filename.
    pub fn display_name(&self) -> String {
        std::str::from_utf8(self.bytes)
            .ok()
            .and_then(|text| parse_metadata(text, Path::new(self.filename)).ok())
            .map(|meta| meta.name)
            .unwrap_or_else(|| self.filename.to_string())
    }
}

pub const BUNDLED_SCRIPTS: &[BundledScript] = &[
    BundledScript {
        filename: "coding-project-report.py",
        bytes: include_bytes!("../../examples/scripts/coding-project-report.py"),
    },
    BundledScript {
        filename: "create-archive.sh",
        bytes: include_bytes!("../../examples/scripts/create-archive.sh"),
    },
    BundledScript {
        filename: "prompt-packer.py",
        bytes: include_bytes!("../../examples/scripts/prompt-packer.py"),
    },
    BundledScript {
        filename: "shell-command.sh",
        bytes: include_bytes!("../../examples/scripts/shell-command.sh"),
    },
];

/// Bundled scripting guide embedded in the binary so bundled presets referencing
/// `@DOCS_DIR@/scripts.md` can ensure it exists even without running `install.sh`.
pub const BUNDLED_SCRIPTS_DOC: &str = include_str!("../../docs/scripts.md");

/// Metadata blocks are read from the top of the script file, bounded so large
/// scripts do not waste I/O during discovery.
const MAX_HEADER_BYTES: usize = 64 * 1024;

const START_MARKER: &str = "--- based-script ---";
const END_MARKER: &str = "--- end-based-script ---";

/// Default user scripts directory (`$XDG_DATA_HOME/based/scripts`).
pub fn scripts_directory() -> PathBuf {
    data_home().join("based/scripts")
}

/// Default user docs directory (`$XDG_DATA_HOME/based/docs`).
pub fn docs_directory() -> PathBuf {
    data_home().join("based/docs")
}

/// Ensure `$XDG_DATA_HOME/based/docs/scripts.md` exists on disk without
/// overwriting an existing file.
pub fn ensure_bundled_scripts_doc(docs_dir: &Path) -> io::Result<PathBuf> {
    let destination = docs_dir.join("scripts.md");
    if fs::symlink_metadata(&destination).is_ok() {
        return Ok(destination);
    }
    fs::create_dir_all(docs_dir)?;
    match write_bytes_atomic(&destination, BUNDLED_SCRIPTS_DOC.as_bytes(), 0o644, false) {
        Ok(()) => Ok(destination),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(destination),
        Err(err) => Err(err),
    }
}

/// Whether this path is an entry in the installed scripts directory.
pub fn is_installed(path: &Path, directory: &Path) -> bool {
    path.parent().is_some_and(|parent| {
        parent == directory
            || parent.canonicalize().is_ok_and(|parent| {
                directory
                    .canonicalize()
                    .is_ok_and(|directory| directory == parent)
            })
    })
}

/// Install an executable copy under a visible filename, leaving the source intact.
pub fn install_script(source: &Path, directory: &Path, name: &OsStr) -> io::Result<PathBuf> {
    if Path::new(name).file_name() != Some(name)
        || name.as_encoded_bytes().starts_with(b".")
        || name.to_string_lossy().chars().any(char::is_control)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter a visible file name without slashes or control characters.",
        ));
    }
    fs::create_dir_all(directory)?;
    let destination = directory.join(name);
    copy_file_noreplace(source, &destination, 0o700)?;
    Ok(destination)
}

/// Look up a bundled script by exact filename.
pub fn bundled_script(filename: &OsStr) -> Option<&'static BundledScript> {
    BUNDLED_SCRIPTS
        .iter()
        .find(|script| OsStr::new(script.filename) == filename)
}

/// If `path` is an installed script whose filename matches a bundled script and
/// whose on-disk contents differ from the bundled bytes, return that bundled script.
pub fn differs_from_bundled(path: &Path, directory: &Path) -> Option<&'static BundledScript> {
    if !is_installed(path, directory) {
        return None;
    }
    let bundled = bundled_script(path.file_name()?)?;
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() != bundled.bytes.len() as u64 {
        return Some(bundled);
    }
    let bytes = fs::read(path).ok()?;
    (bytes.as_slice() != bundled.bytes).then_some(bundled)
}

/// Bundled scripts not currently present in `directory` (in catalog order).
pub fn missing_bundled_scripts(directory: &Path) -> Vec<&'static BundledScript> {
    BUNDLED_SCRIPTS
        .iter()
        .filter(|script| {
            matches!(
                fs::symlink_metadata(directory.join(script.filename)),
                Err(err) if err.kind() == io::ErrorKind::NotFound
            )
        })
        .collect()
}

/// Install a missing bundled script into `directory` without replacing an existing file.
pub fn install_bundled_script(bundled: &BundledScript, directory: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let destination = directory.join(bundled.filename);
    write_bytes_atomic(&destination, bundled.bytes, 0o700, false)?;
    Ok(destination)
}

/// Atomically replace an installed script in `directory` with its bundled copy.
pub fn reinstall_bundled_script(bundled: &BundledScript, directory: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let destination = directory.join(bundled.filename);
    write_bytes_atomic(&destination, bundled.bytes, 0o700, true)?;
    Ok(destination)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SandboxDefault {
    #[default]
    ReadOnly,
    WritableDir,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxMode {
    ReadOnly,
    WritableDir(PathBuf),
    None,
}

impl SandboxMode {
    pub fn as_env_str(&self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WritableDir(_) => "writable-dir",
            Self::None => "none",
        }
    }
}

/// How a script's streamed `stdout` and `stderr` are presented: merged into a
/// read-only process tab (`Mixed`, the default), `stdout` streamed cleanly into
/// a read-only tab with `stderr` streamed behind an inline **Log** toggle
/// (`Stdout`), or `stdout` discarded in the background with `stderr` surfaced
/// lazily via **Show Output** / **View stderr** (`Stderr`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputMode {
    #[default]
    Mixed,
    Stdout,
    Stderr,
}

impl OutputMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "mixed" => Some(Self::Mixed),
            "stdout" => Some(Self::Stdout),
            "stderr" => Some(Self::Stderr),
            _ => None,
        }
    }

    pub fn as_env_str(&self) -> &'static str {
        match self {
            Self::Mixed => "mixed",
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldType {
    Text,
    Multiline,
    Int,
    Bool,
    Choice,
    Slider,
    File,
    Dir,
    Paths,
    List,
}

impl FieldType {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "text" => Ok(Self::Text),
            "multiline" => Ok(Self::Multiline),
            "int" => Ok(Self::Int),
            "bool" => Ok(Self::Bool),
            "choice" => Ok(Self::Choice),
            "slider" => Ok(Self::Slider),
            "file" => Ok(Self::File),
            "dir" => Ok(Self::Dir),
            "paths" => Ok(Self::Paths),
            "list" => Ok(Self::List),
            other => Err(format!("unknown field type: {other}")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldSpec {
    pub id: String,
    pub label: String,
    pub field_type: FieldType,
    pub default: Option<String>,
    pub placeholder: Option<String>,
    pub help: Option<String>,
    pub required: bool,
    pub arg: Option<String>,
    pub positional: bool,
    pub writable: bool,
    pub monospace: bool,
    pub excludes: bool,
    pub exclude_arg: Option<String>,
    pub options: Vec<String>,
    pub option_labels: Vec<String>,
    pub section: Option<String>,
    pub min: Option<i64>,
    pub max: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptMetadata {
    pub name: String,
    pub description: String,
    pub sandbox: SandboxDefault,
    pub output: OutputMode,
    pub output_field: Option<String>,
    pub output_ext: Option<String>,
    pub fields: Vec<FieldSpec>,
    pub sections: Vec<FormSection>,
    dependencies: Vec<String>,
    form: form::Form,
}

impl ScriptMetadata {
    /// Resolve the active output mode for a launch, honoring `output_field`
    /// when declared and active in `values`, or falling back to `self.output`.
    pub fn effective_output(&self, values: &[(String, FieldValue)]) -> OutputMode {
        if let Some(ref field_id) = self.output_field
            && let Some((_, FieldValue::Text(raw))) = values.iter().find(|(id, _)| id == field_id)
            && let Some(mode) = OutputMode::parse(raw)
        {
            return mode;
        }
        self.output
    }

    pub fn missing_dependencies(&self, script_path: &Path) -> Vec<String> {
        if self.dependencies.is_empty() {
            return Vec::new();
        }
        let Ok(script_path) = script_path.canonicalize() else {
            return self.dependencies.clone();
        };
        self.dependencies
            .iter()
            .filter(|file| {
                let path = script_path.with_file_name(file);
                !path.is_file() || open_regular_file(&path).is_err()
            })
            .cloned()
            .collect()
    }
}

/// Content hash used as a pre-launch accidental-change check for trusted
/// presets: FNV-1a 64 over the script file, then each declared dependency file
/// (name + bytes). `None` when the script or a dependency cannot be read
/// as a regular file. Non-cryptographic by design: it detects accidental
/// change before launch, not forgery or modification between check and exec.
pub fn trusted_content_hash(script_path: &Path, metadata: &ScriptMetadata) -> Option<String> {
    fn update(hasher: &mut u64, bytes: &[u8]) {
        for &byte in bytes {
            *hasher ^= u64::from(byte);
            *hasher = hasher.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn update_file(hasher: &mut u64, path: &Path) -> Option<()> {
        let mut file = open_regular_file(path).ok()?;
        let mut buf = [0u8; 8192];
        loop {
            let n = file.read(&mut buf).ok()?;
            if n == 0 {
                return Some(());
            }
            update(hasher, &buf[..n]);
        }
    }

    let canonical = script_path.canonicalize().ok()?;
    let mut hasher = 0xcbf2_9ce4_8422_2325u64;
    update_file(&mut hasher, &canonical)?;
    update(&mut hasher, &[0]);
    for dep in &metadata.dependencies {
        update(&mut hasher, dep.as_bytes());
        update(&mut hasher, &[0]);
        update_file(&mut hasher, &canonical.with_file_name(dep))?;
        update(&mut hasher, &[0]);
    }
    Some(format!("{hasher:016x}"))
}

mod form;
mod rules;
pub use form::{
    FormEvaluation, FormSection, FormTarget, default_int, evaluate, int_max, int_min, normalize,
    normalize_exclude_entry, resolve_existing_path, validate_paths,
};

#[derive(Clone, Debug)]
pub struct DiscoveredScript {
    pub path: PathBuf,
    pub executable: bool,
    pub metadata: Result<ScriptMetadata, String>,
    pub missing_dependencies: Vec<String>,
}

impl DiscoveredScript {
    pub fn refresh_dependencies(&mut self) {
        self.missing_dependencies = self.metadata.as_ref().map_or_else(
            |_| Vec::new(),
            |metadata| metadata.missing_dependencies(&self.path),
        );
    }

    pub fn display_name(&self) -> String {
        match &self.metadata {
            Ok(meta) => meta.name.clone(),
            Err(_) => default_script_name(&self.path),
        }
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldValue {
    Text(String),
    Int(i64),
    Bool(bool),
    List(Vec<String>),
    Paths {
        include: Vec<String>,
        exclude: Vec<String>,
    },
}

impl FieldValue {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Text(s) => s.trim().is_empty(),
            Self::Int(_) | Self::Bool(_) => false,
            Self::List(items) => items.iter().all(|item| item.trim().is_empty()),
            Self::Paths { include, exclude } => !include
                .iter()
                .any(|item| !item.trim().is_empty() && !path_is_excluded(item, exclude)),
        }
    }
}

/// Returns `true` if `path` is matched by any pattern or path in `excludes`.
pub(super) fn path_is_excluded(path: &str, excludes: &[String]) -> bool {
    let trimmed_path = path.trim();
    if trimmed_path.is_empty() || excludes.is_empty() {
        return false;
    }
    let norm_path = if trimmed_path == "/" {
        "/"
    } else {
        trimmed_path.trim_end_matches('/')
    };
    let file_name = Path::new(norm_path).file_name().and_then(|n| n.to_str());
    let is_existing_file = Path::new(norm_path).is_file();

    excludes
        .iter()
        .any(|raw| path_matches_exclude_pattern(norm_path, file_name, is_existing_file, raw))
}

fn path_matches_exclude_pattern(
    norm_path: &str,
    file_name: Option<&str>,
    is_file: bool,
    raw_pat: &str,
) -> bool {
    let pat = raw_pat.trim();
    if pat.is_empty() {
        return false;
    }
    let dir_only = pat.ends_with('/');
    if dir_only && is_file {
        return false;
    }
    let mut pat = pat.trim_end_matches('/');
    while let Some(rest) = pat.strip_prefix("./") {
        pat = rest;
    }
    if pat.is_empty() {
        return false;
    }
    if pat.starts_with('/') {
        norm_path == pat
            || norm_path
                .strip_prefix(pat)
                .is_some_and(|rest| rest.starts_with('/'))
            || crate::core::find_in_files::glob_match(pat, norm_path)
    } else if pat.contains('/') {
        crate::core::find_in_files::glob_match(pat, norm_path.trim_start_matches('/'))
            || crate::core::find_in_files::glob_match(&format!("*/{pat}"), norm_path)
    } else {
        file_name.is_some_and(|name| crate::core::find_in_files::glob_match(pat, name))
    }
}

/// Returns a `Vec<bool>` parallel to `patterns` where `true` means the pattern
/// matched zero files or folders under `include`.
///
/// When `include` is empty or the walk hits `max_entries`, returns `false` for
/// any still-unmatched patterns to avoid false positives on empty lists or huge
/// directory trees.
pub fn unmatched_exclude_patterns(
    include: &[PathBuf],
    patterns: &[String],
    max_entries: usize,
) -> Vec<bool> {
    if include.is_empty() || patterns.is_empty() {
        return vec![false; patterns.len()];
    }
    let mut matched = vec![false; patterns.len()];
    let mut remaining = patterns.len();

    let mut check_path = |path: &Path, is_file: bool| -> bool {
        let path_str = path.to_string_lossy();
        let norm_path = if path_str == "/" {
            "/"
        } else {
            path_str.trim_end_matches('/')
        };
        let file_name = path.file_name().and_then(|n| n.to_str());
        for (idx, pat) in patterns.iter().enumerate() {
            if !matched[idx] && path_matches_exclude_pattern(norm_path, file_name, is_file, pat) {
                matched[idx] = true;
                remaining -= 1;
            }
        }
        remaining == 0
    };

    let mut dir_stack = Vec::new();
    for root in include {
        let Ok(meta) = fs::metadata(root) else {
            continue;
        };
        let is_dir = meta.is_dir();
        if check_path(root, !is_dir) {
            return vec![false; patterns.len()];
        }
        if is_dir {
            dir_stack.push(root.clone());
        }
    }

    let mut visited = 0usize;
    let mut truncated = false;
    while let Some(dir) = dir_stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > max_entries {
                truncated = true;
                break;
            }
            let entry_path = entry.path();
            let is_dir = entry.file_type().ok().is_some_and(|ft| ft.is_dir());
            if check_path(&entry_path, !is_dir) {
                return vec![false; patterns.len()];
            }
            if is_dir {
                dir_stack.push(entry_path);
            }
        }
        if truncated {
            break;
        }
    }

    if truncated {
        return vec![false; patterns.len()];
    }
    matched.into_iter().map(|m| !m).collect()
}

#[derive(Clone, Debug)]
pub struct InvocationContext {
    pub current_file: Option<PathBuf>,
    pub current_dir: Option<PathBuf>,
    pub sandbox: SandboxMode,
    pub output: OutputMode,
}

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

/// Default display name derived from a script's filename stem.
pub fn default_script_name(path: &Path) -> String {
    path.file_stem()
        .or_else(|| path.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "script".to_string())
}

/// Format a timestamped filename (`<stem>-<timestamp>.<ext>`) for Save As on a
/// process output tab.
pub fn format_output_filename(script_path: &Path, output_ext: &str, timestamp: &str) -> String {
    let raw_stem = default_script_name(script_path);
    let stem: String = raw_stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-');
    let stem = if stem.is_empty() { "script" } else { stem };
    let ext = output_ext.trim_start_matches('.');
    if ext.is_empty() {
        format!("{stem}-{timestamp}")
    } else {
        format!("{stem}-{timestamp}.{ext}")
    }
}

/// Whether stderr has any non-whitespace content.
pub fn has_stderr_content(stderr: &str) -> bool {
    stderr.lines().any(|line| !line.trim().is_empty())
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

/// Add execute permission using the same rules as `chmod +x`, including umask.
pub fn make_executable(path: &Path) -> Result<(), String> {
    if !fs::metadata(path).map_err(|err| err.to_string())?.is_file() {
        return Err("The selected path is not a regular file.".into());
    }
    let output = Command::new("chmod")
        .args(["+x", "--"])
        .arg(path)
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.trim().is_empty() {
            format!("chmod failed ({})", output.status)
        } else {
            stderr.trim().to_owned()
        });
    }
    if !is_executable_file(path) {
        return Err("The script still has no execute permission.".into());
    }
    Ok(())
}

/// Inspect a single script file on disk: checks executable bit and parses its
/// optional `--- based-script ---` metadata header.
pub fn inspect_script(path: &Path) -> DiscoveredScript {
    let executable = is_executable_file(path);
    let metadata = read_header_prefix(path)
        .map_err(|err| err.to_string())
        .and_then(|text| parse_metadata(&text, path));
    let mut script = DiscoveredScript {
        path: path.to_path_buf(),
        executable,
        metadata,
        missing_dependencies: Vec::new(),
    };
    script.refresh_dependencies();
    script
}

fn open_regular_file(path: &Path) -> io::Result<fs::File> {
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

fn read_header_prefix(path: &Path) -> io::Result<String> {
    let mut file = open_regular_file(path)?;
    let mut buf = Vec::new();
    file.by_ref()
        .take(MAX_HEADER_BYTES as u64)
        .read_to_end(&mut buf)?;
    // Truncate at a valid UTF-8 boundary if the 64 KiB slice split a multibyte char.
    while !buf.is_empty() {
        match std::str::from_utf8(&buf) {
            Ok(s) => return Ok(s.to_owned()),
            Err(err) if err.error_len().is_none() => {
                let valid = err.valid_up_to();
                buf.truncate(valid);
            }
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "script header is not valid UTF-8",
                ));
            }
        }
    }
    Ok(String::new())
}

/// Discover scripts in `root`. Missing `root` is normal and returns an empty list.
pub fn discover(root: &Path) -> (Vec<DiscoveredScript>, Vec<String>) {
    let mut diagnostics = Vec::new();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (Vec::new(), diagnostics),
        Err(err) => return (Vec::new(), vec![format!("{}: {err}", root.display())]),
    };

    let mut scripts = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                diagnostics.push(format!("{}: {err}", root.display()));
                continue;
            }
        };
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let is_file = fs::metadata(&path).map(|m| m.is_file()).unwrap_or(false);
        if !is_file {
            continue;
        }
        scripts.push(inspect_script(&path));
    }

    sort_discovered_scripts(&mut scripts);
    (scripts, diagnostics)
}

/// Sort discovered scripts by case-insensitive display name, then filename.
pub fn sort_discovered_scripts(scripts: &mut [DiscoveredScript]) {
    scripts.sort_by(|a, b| {
        a.display_name()
            .to_lowercase()
            .cmp(&b.display_name().to_lowercase())
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });
}

/// Detect a supported comment prefix (`#`, `//`, or `--`) on a marker line.
fn detect_comment_prefix(line: &str) -> Option<&'static str> {
    let trimmed = line.trim_start();
    for prefix in ["#", "//", "--"] {
        if let Some(rest) = trimmed.strip_prefix(prefix)
            && rest.trim() == START_MARKER
        {
            return Some(prefix);
        }
    }
    None
}

/// Parse an optional `--- based-script ---` metadata block from `text`.
/// A script without a marker block returns default metadata with no fields.
pub fn parse_metadata(text: &str, script_path: &Path) -> Result<ScriptMetadata, String> {
    let mut lines = text.lines().enumerate();
    let mut prefix: Option<&'static str> = None;
    let mut start_line = 0usize;

    for (index, line) in lines.by_ref() {
        if let Some(found) = detect_comment_prefix(line) {
            prefix = Some(found);
            start_line = index + 1;
            break;
        }
    }

    let Some(prefix) = prefix else {
        return Ok(ScriptMetadata {
            name: default_script_name(script_path),
            description: String::new(),
            sandbox: SandboxDefault::ReadOnly,
            output: OutputMode::Mixed,
            output_field: None,
            output_ext: None,
            fields: Vec::new(),
            sections: Vec::new(),
            dependencies: Vec::new(),
            form: form::Form::default(),
        });
    };

    let mut header_keys: BTreeMap<String, String> = BTreeMap::new();
    let mut field_order: Vec<String> = Vec::new();
    let mut field_maps: BTreeMap<String, (usize, BTreeMap<String, String>)> = BTreeMap::new();
    let mut field_env_keys = BTreeSet::new();
    let mut current_field: Option<String> = None;
    let mut current_section = None;
    let mut field_sections = BTreeMap::new();
    let mut extra = form::HeaderBlocks::default();
    let mut in_extra = false;
    let mut closed = false;

    for (index, raw_line) in lines {
        let line_no = index + 1;
        let trimmed = raw_line.trim_start();
        let Some(body) = trimmed.strip_prefix(prefix) else {
            return Err(format!(
                "line {line_no}: expected comment prefix `{prefix}` inside metadata block"
            ));
        };
        let content = body.trim();
        if content == END_MARKER {
            closed = true;
            break;
        }
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        if let Some(section) = content.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let section = section.trim();
            let field = section
                .strip_prefix("field.")
                .filter(|id| !id.contains('.'));
            let Some(id) = field else {
                if let Some(id) = extra.start(section, line_no, current_field.as_deref())? {
                    current_section = Some(id);
                }
                if !section.starts_with("field.") {
                    current_field = None;
                }
                in_extra = true;
                continue;
            };
            in_extra = false;
            validate_field_id(id, line_no)?;
            if field_maps.contains_key(id) {
                return Err(format!("line {line_no}: duplicate field id `{id}`"));
            }
            let env_key = input_env_key(id);
            if !field_env_keys.insert(env_key.clone()) {
                return Err(format!(
                    "line {line_no}: field id `{id}` maps to duplicate environment variable `{env_key}`"
                ));
            }
            field_order.push(id.to_string());
            field_sections.insert(id.to_string(), current_section.clone());
            field_maps.insert(id.to_string(), (line_no, BTreeMap::new()));
            current_field = Some(id.to_string());
            continue;
        }

        let Some((key, value)) = content.split_once('=') else {
            return Err(format!("line {line_no}: expected `key = value`"));
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            return Err(format!("line {line_no}: empty key"));
        }
        if value.chars().any(char::is_control) {
            return Err(format!(
                "line {line_no}: control characters are not allowed in `{key}`"
            ));
        }

        if in_extra {
            extra.insert(key, value, line_no)?;
        } else if let Some(ref field_id) = current_field {
            const FIELD_KEYS: &[&str] = &[
                "label",
                "type",
                "default",
                "placeholder",
                "help",
                "required",
                "arg",
                "positional",
                "writable",
                "monospace",
                "excludes",
                "exclude_arg",
                "options",
                "min",
                "max",
                "visible_when",
                "enabled_when",
                "required_when",
            ];
            if !FIELD_KEYS.contains(&key) {
                return Err(format!(
                    "line {line_no}: unknown key `{key}` in [field.{field_id}]"
                ));
            }
            let (_, map) = field_maps.get_mut(field_id).unwrap();
            if map.insert(key.to_string(), value.to_string()).is_some() {
                return Err(format!(
                    "line {line_no}: duplicate key `{key}` in [field.{field_id}]"
                ));
            }
            extra.condition_line(field_id, key, line_no);
        } else {
            const HEADER_KEYS: &[&str] = &[
                "name",
                "description",
                "sandbox",
                "output",
                "output_field",
                "output_ext",
                "form_version",
            ];
            if !HEADER_KEYS.contains(&key) {
                return Err(format!("line {line_no}: unknown header key `{key}`"));
            }
            if header_keys
                .insert(key.to_string(), value.to_string())
                .is_some()
            {
                return Err(format!("line {line_no}: duplicate header key `{key}`"));
            }
            if key == "form_version" && value != "1" {
                return Err(format!(
                    "line {line_no}: unsupported form version `{value}`"
                ));
            }
        }
    }

    if !closed {
        return Err(format!(
            "line {start_line}: unclosed `{START_MARKER}` block (missing `{END_MARKER}`)"
        ));
    }

    let name = header_keys
        .get("name")
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| default_script_name(script_path));
    let description = header_keys.get("description").cloned().unwrap_or_default();
    let sandbox = match header_keys.get("sandbox").map(String::as_str) {
        None | Some("read-only") => SandboxDefault::ReadOnly,
        Some("writable-dir") => SandboxDefault::WritableDir,
        Some("none") => SandboxDefault::None,
        Some(other) => {
            return Err(format!(
                "invalid sandbox value `{other}` (expected read-only, writable-dir, or none)"
            ));
        }
    };
    let output = match header_keys.get("output").map(String::as_str) {
        None => OutputMode::Mixed,
        Some(raw) => OutputMode::parse(raw).ok_or_else(|| {
            format!("invalid output value `{raw}` (expected mixed, stdout, or stderr)")
        })?,
    };
    let output_field = header_keys
        .get("output_field")
        .filter(|s| !s.is_empty())
        .cloned();
    let output_ext = match header_keys.get("output_ext") {
        None => None,
        Some(ext) => {
            let ext = ext.trim_start_matches('.');
            if ext.is_empty() || ext.len() > 16 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(format!("invalid output_ext `{ext}`"));
            }
            Some(ext.to_string())
        }
    };

    let mut fields = Vec::with_capacity(field_order.len());
    let mut conditions = Vec::with_capacity(field_order.len());
    if field_order.len() > 128 {
        return Err(format!("line {start_line}: form exceeds 128 fields"));
    }
    for id in field_order {
        let (section_line, map) = field_maps.remove(&id).unwrap();
        let field_type = match map.get("type") {
            Some(raw) => FieldType::parse(raw)
                .map_err(|err| format!("line {section_line} ([field.{id}]): {err}"))?,
            None => {
                return Err(format!(
                    "line {section_line} ([field.{id}]): missing required key `type`"
                ));
            }
        };
        let label = map
            .get("label")
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| id.clone());
        let required = parse_bool_opt(map.get("required"), "required", section_line, &id)?;
        let positional = parse_bool_opt(map.get("positional"), "positional", section_line, &id)?;
        let writable = parse_bool_opt(map.get("writable"), "writable", section_line, &id)?;
        if writable && field_type != FieldType::Dir {
            return Err(format!(
                "line {section_line} ([field.{id}]): `writable = true` is only valid for `dir` fields"
            ));
        }
        let monospace = parse_bool_opt(map.get("monospace"), "monospace", section_line, &id)?;
        if monospace && !matches!(field_type, FieldType::Text | FieldType::Multiline) {
            return Err(format!(
                "line {section_line} ([field.{id}]): `monospace = true` is only valid for `text` and `multiline` fields"
            ));
        }
        let exclude_arg = map.get("exclude_arg").filter(|s| !s.is_empty()).cloned();
        let excludes = parse_bool_opt(map.get("excludes"), "excludes", section_line, &id)?
            || exclude_arg.is_some();
        if excludes && field_type != FieldType::Paths {
            return Err(format!(
                "line {section_line} ([field.{id}]): `excludes` and `exclude_arg` are only valid for `paths` fields"
            ));
        }
        if excludes {
            let exclude_env_key = format!("{}_EXCLUDE", input_env_key(&id));
            if !field_env_keys.insert(exclude_env_key.clone()) {
                return Err(format!(
                    "line {section_line} ([field.{id}]): exclude environment variable `{exclude_env_key}` collides with another field"
                ));
            }
        }
        let arg = map.get("arg").filter(|s| !s.is_empty()).cloned();
        if positional && arg.is_some() {
            return Err(format!(
                "line {section_line} ([field.{id}]): `arg` and `positional = true` cannot both be set"
            ));
        }
        let min = parse_i64_opt(map.get("min"), "min", section_line, &id)?;
        let max = parse_i64_opt(map.get("max"), "max", section_line, &id)?;
        if field_type == FieldType::Int
            && min.unwrap_or(i32::MIN as i64) > max.unwrap_or(i32::MAX as i64)
        {
            return Err(format!(
                "line {section_line} ([field.{id}]): invalid integer range"
            ));
        }
        if let (Some(lo), Some(hi)) = (min, max)
            && lo > hi
        {
            return Err(format!(
                "line {section_line} ([field.{id}]): `min` ({lo}) is greater than `max` ({hi})"
            ));
        }
        let mut options = match map.get("options") {
            Some(raw) => parse_options(raw),
            None => Vec::new(),
        };
        let mut option_labels = options.clone();
        let explicit_options = extra.options(&id)?;
        if !explicit_options.is_empty() {
            if map.contains_key("options")
                || !matches!(field_type, FieldType::Choice | FieldType::Slider)
            {
                return Err(format!(
                    "line {section_line}: explicit options require a choice or slider without `options` shorthand"
                ));
            }
            (options, option_labels) = explicit_options.into_iter().unzip();
        }
        if matches!(field_type, FieldType::Choice | FieldType::Slider) && options.is_empty() {
            return Err(format!(
                "line {section_line} ([field.{id}]): `{}` field requires non-empty `options`",
                if field_type == FieldType::Choice {
                    "choice"
                } else {
                    "slider"
                }
            ));
        }
        let default = map.get("default").cloned();
        if matches!(field_type, FieldType::Choice | FieldType::Slider)
            && let Some(value) = &default
            && !options.contains(value)
        {
            return Err(format!(
                "line {section_line} ([field.{id}]): unknown default option `{value}`"
            ));
        }
        if field_type == FieldType::Int
            && let Some(ref def) = default
            && !def.is_empty()
            && def.parse::<i64>().is_err()
        {
            return Err(format!(
                "line {section_line} ([field.{id}]): invalid integer default `{def}`"
            ));
        }
        if field_type == FieldType::Bool
            && let Some(ref def) = default
            && !matches!(def.as_str(), "true" | "false" | "1" | "0" | "")
        {
            return Err(format!(
                "line {section_line} ([field.{id}]): invalid boolean default `{def}`"
            ));
        }

        let section = field_sections.remove(&id).flatten();
        conditions.push(extra.conditions(&id, &map));
        fields.push(FieldSpec {
            id,
            label,
            field_type,
            default,
            placeholder: map.get("placeholder").filter(|s| !s.is_empty()).cloned(),
            help: map.get("help").filter(|s| !s.is_empty()).cloned(),
            required,
            arg,
            positional,
            writable,
            monospace,
            excludes,
            exclude_arg,
            options,
            option_labels,
            section,
            min,
            max,
        });
    }

    if let Some(ref field_id) = output_field {
        let Some(field) = fields.iter().find(|field| field.id == *field_id) else {
            return Err(format!(
                "unknown `output_field` `{field_id}` (no matching [field.{field_id}])"
            ));
        };
        if field.field_type != FieldType::Choice {
            return Err(format!(
                "`output_field` `{field_id}` must be a `choice` field"
            ));
        }
        for opt in &field.options {
            if OutputMode::parse(opt).is_none() {
                return Err(format!(
                    "`output_field` `{field_id}` has invalid option `{opt}` (expected mixed, stdout, or stderr)"
                ));
            }
        }
    }

    let dependencies = extra.dependencies()?;
    let (sections, form) = extra.compile(&fields, conditions)?;
    Ok(ScriptMetadata {
        name,
        description,
        sandbox,
        output,
        output_field,
        output_ext,
        fields,
        sections,
        dependencies,
        form,
    })
}

fn validate_field_id(id: &str, line_no: usize) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!("line {line_no}: invalid field id `{id}`"));
    }
    Ok(())
}

fn parse_bool_opt(
    raw: Option<&String>,
    key: &str,
    line_no: usize,
    field_id: &str,
) -> Result<bool, String> {
    match raw.map(String::as_str) {
        None | Some("false") | Some("0") => Ok(false),
        Some("true") | Some("1") => Ok(true),
        Some(other) => Err(format!(
            "line {line_no} ([field.{field_id}]): invalid boolean `{other}` for `{key}`"
        )),
    }
}

fn parse_i64_opt(
    raw: Option<&String>,
    key: &str,
    line_no: usize,
    field_id: &str,
) -> Result<Option<i64>, String> {
    match raw {
        None => Ok(None),
        Some(s) => s.parse::<i64>().map(Some).map_err(|_| {
            format!("line {line_no} ([field.{field_id}]): invalid integer `{s}` for `{key}`")
        }),
    }
}

fn parse_options(raw: &str) -> Vec<String> {
    let sep = if raw.contains('|') { '|' } else { ',' };
    let mut seen = BTreeSet::new();
    raw.split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty() && seen.insert((*s).to_string()))
        .map(ToOwned::to_owned)
        .collect()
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

fn input_env_key(id: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::thread;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "based-scripts-test-{name}-{}-{}",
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

    #[test]
    fn parses_all_field_types_and_comment_prefixes() {
        let script = r#"#!/usr/bin/env python3
# --- based-script ---
# name = Sample Tool
# description = Demonstrates all field types
# sandbox = writable-dir
# output_ext = md
#
# [field.title]
# label = Title
# type = text
# required = true
# arg = --title
# default = Hello
# placeholder = Enter title
#
# [field.notes]
# label = Notes
# type = multiline
# arg = --notes=
#
# [field.count]
# label = Count
# type = int
# arg = -n
# default = 10
# min = 1
# max = 50
#
# [field.verbose]
# label = Verbose
# type = bool
# arg = -v
# default = true
#
# [field.format]
# label = Format
# type = choice
# arg = --format
# options = markdown | json | plain
# default = markdown
#
# [field.limit]
# label = Limit
# type = slider
# arg = --limit
# options = 1K | 4K | 16K
# default = 4K
#
# [field.config]
# label = Config File
# type = file
# arg = --config
#
# [field.workdir]
# label = Work Dir
# type = dir
# arg = --dir
#
# [field.excludes]
# label = Excludes
# type = list
# arg = -x
#
# [field.targets]
# label = Targets
# type = paths
# required = true
# positional = true
# --- end-based-script ---
print("ok")
"#;
        let meta = parse_metadata(script, Path::new("/tmp/sample.py")).unwrap();
        assert_eq!(meta.name, "Sample Tool");
        assert_eq!(meta.description, "Demonstrates all field types");
        assert_eq!(meta.sandbox, SandboxDefault::WritableDir);
        assert_eq!(meta.output_ext.as_deref(), Some("md"));
        assert_eq!(meta.fields.len(), 10);
        assert_eq!(meta.fields[4].options, vec!["markdown", "json", "plain"]);
        assert_eq!(meta.fields[5].field_type, FieldType::Slider);
        assert_eq!(meta.fields[5].options, vec!["1K", "4K", "16K"]);
        assert_eq!(meta.fields[2].min, Some(1));
        assert_eq!(meta.fields[2].max, Some(50));
        assert!(meta.fields[9].positional);
        assert!(meta.fields[9].required);

        // Also supports `//` and `--` prefixes.
        let js = "// --- based-script ---\n// name = JS Tool\n// --- end-based-script ---\n";
        assert_eq!(
            parse_metadata(js, Path::new("tool.js")).unwrap().name,
            "JS Tool"
        );
        let lua = "-- --- based-script ---\n-- name = Lua Tool\n-- --- end-based-script ---\n";
        assert_eq!(
            parse_metadata(lua, Path::new("tool.lua")).unwrap().name,
            "Lua Tool"
        );
    }

    #[test]
    fn script_without_metadata_uses_defaults() {
        let meta = parse_metadata("#!/bin/sh\necho hi\n", Path::new("/tmp/hello.sh")).unwrap();
        assert_eq!(meta.name, "hello");
        assert_eq!(meta.sandbox, SandboxDefault::ReadOnly);
        assert_eq!(meta.output, OutputMode::Mixed);
        assert_eq!(meta.output_ext, None);
        assert!(meta.fields.is_empty());
    }

    #[test]
    fn rejects_invalid_metadata() {
        let p = Path::new("bad.py");
        assert!(parse_metadata("# --- based-script ---\n# name = X\n", p).is_err());
        assert!(
            parse_metadata(
                "# --- based-script ---\n# unknown = 1\n# --- end-based-script ---\n",
                p
            )
            .is_err()
        );
        assert!(
            parse_metadata(
                "# --- based-script ---\n# [field.a]\n# type = choice\n# --- end-based-script ---\n",
                p
            )
            .is_err()
        );
        assert!(
            parse_metadata(
                "# --- based-script ---\n# [field.a]\n# type = slider\n# --- end-based-script ---\n",
                p
            )
            .is_err()
        );
        assert!(
            parse_metadata(
                "# --- based-script ---\n# [field.a]\n# type = text\n# arg = -a\n# positional = true\n# --- end-based-script ---\n",
                p
            )
            .is_err()
        );
        assert!(
            parse_metadata(
                "# --- based-script ---\n# [field.a]\n# type = int\n# min = 10\n# max = 5\n# --- end-based-script ---\n",
                p
            )
            .is_err()
        );
    }

    #[test]
    fn builds_cli_args_and_env_vars() {
        let script = r#"
# --- based-script ---
# name = Test
# [field.prompt]
# type = text
# arg = --prompt
# [field.style]
# type = text
# arg = --style=
# [field.verbose]
# type = bool
# arg = -v
# [field.exclude]
# type = list
# arg = -x
# [field.paths]
# type = paths
# positional = true
# --- end-based-script ---
"#;
        let meta = parse_metadata(script, Path::new("t.py")).unwrap();
        let values = vec![
            ("prompt".into(), FieldValue::Text("hello".into())),
            ("style".into(), FieldValue::Text("short".into())),
            ("verbose".into(), FieldValue::Bool(true)),
            (
                "exclude".into(),
                FieldValue::List(vec!["*.tmp".into(), "dist".into()]),
            ),
            (
                "paths".into(),
                FieldValue::List(vec!["/a".into(), "/b".into()]),
            ),
        ];
        let ctx = InvocationContext {
            current_file: Some(PathBuf::from("/work/doc.md")),
            current_dir: Some(PathBuf::from("/work")),
            sandbox: SandboxMode::ReadOnly,
            output: OutputMode::Mixed,
        };
        let (args, env_vars) = build_invocation(&meta, &values, &ctx);
        assert_eq!(
            args,
            vec![
                "--prompt",
                "hello",
                "--style=short",
                "-v",
                "-x",
                "*.tmp",
                "-x",
                "dist",
                "/a",
                "/b"
            ]
        );
        assert!(env_vars.contains(&("BASED_INPUT_PROMPT".into(), "hello".into())));
        assert!(env_vars.contains(&("BASED_INPUT_VERBOSE".into(), "1".into())));
        assert!(env_vars.contains(&("BASED_CURRENT_FILE".into(), "/work/doc.md".into())));
        assert!(env_vars.contains(&("BASED_SANDBOX".into(), "read-only".into())));
        assert!(env_vars.contains(&("BASED_OUTPUT".into(), "mixed".into())));

        let stdout_ctx = InvocationContext {
            output: OutputMode::Stdout,
            ..ctx.clone()
        };
        let (_, env_vars) = build_invocation(&meta, &values, &stdout_ctx);
        assert!(env_vars.contains(&("BASED_OUTPUT".into(), "stdout".into())));
    }

    type StreamCapture = (
        String,
        String,
        Option<(Option<i32>, Option<i32>, bool)>,
        Option<String>,
    );

    fn collect_stream(
        script: &Path,
        args: &[String],
        env: &[(String, String)],
        ctx: &InvocationContext,
        cancel: &CancelHandle,
    ) -> StreamCapture {
        let mut out_text = String::new();
        let mut err_text = String::new();
        let mut exited = None;
        let mut error = None;
        run_streaming_script(script, args, env, ctx, cancel, |ev| match ev {
            StreamEvent::Chunk { text, is_stderr } => {
                if is_stderr {
                    err_text.push_str(&text);
                } else {
                    out_text.push_str(&text);
                }
            }
            StreamEvent::Exited {
                code,
                signal,
                stopped,
            } => exited = Some((code, signal, stopped)),
            StreamEvent::Error(e) => error = Some(e),
        });
        (out_text, err_text, exited, error)
    }

    #[test]
    fn runs_streaming_script_captures_stdout_stderr_and_sandbox() {
        let dir = temp_dir("exec");
        let ok_script = dir.join("ok.sh");
        write_exec(
            &ok_script,
            "#!/bin/sh\necho \"hello $1\"\necho \"status line\" >&2\n",
        );
        let ctx = InvocationContext {
            current_file: None,
            current_dir: Some(dir.clone()),
            sandbox: SandboxMode::None,
            output: OutputMode::Mixed,
        };
        let (out, err, exited, run_err) = collect_stream(
            &ok_script,
            &["world".into()],
            &[],
            &ctx,
            &CancelHandle::new(),
        );
        assert!(run_err.is_none());
        assert_eq!(out, "hello world\n");
        assert_eq!(err, "status line\n");
        assert_eq!(exited, Some((Some(0), None, false)));
        assert!(has_stderr_content(&err));

        // Non-zero exit returns status and stderr.
        let fail_script = dir.join("fail.sh");
        write_exec(&fail_script, "#!/bin/sh\necho 'bad input' >&2\nexit 2\n");
        let (_, err, exited, _) =
            collect_stream(&fail_script, &[], &[], &ctx, &CancelHandle::new());
        assert_eq!(exited, Some((Some(2), None, false)));
        assert_eq!(err, "bad input\n");

        // Sandbox read-only test when bwrap is available.
        if bwrap_available() {
            let write_script = dir.join("try_write.sh");
            let target = dir.join("should_not_exist.txt");
            write_exec(
                &write_script,
                &format!("#!/bin/sh\necho hi > \"{}\"\n", target.display()),
            );
            let ro_ctx = InvocationContext {
                current_file: None,
                current_dir: Some(dir.clone()),
                sandbox: SandboxMode::ReadOnly,
                output: OutputMode::Mixed,
            };
            let (_, _, exited, _) =
                collect_stream(&write_script, &[], &[], &ro_ctx, &CancelHandle::new());
            assert_ne!(exited, Some((Some(0), None, false)));
            assert!(!target.exists());

            let rw_ctx = InvocationContext {
                current_file: None,
                current_dir: Some(dir.clone()),
                sandbox: SandboxMode::WritableDir(dir.clone()),
                output: OutputMode::Mixed,
            };
            let (_, _, exited, _) =
                collect_stream(&write_script, &[], &[], &rw_ctx, &CancelHandle::new());
            assert_eq!(exited, Some((Some(0), None, false)));
            assert!(target.exists());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn field_ids_must_map_to_distinct_environment_variables() {
        let header = "\
# --- based-script ---\n\
# [field.some-name]\n\
# type = text\n\
# [field.SOME_NAME]\n\
# type = text\n\
# --- end-based-script ---\n";
        let err = parse_metadata(header, Path::new("test.sh")).unwrap_err();
        assert!(err.contains("duplicate environment variable `BASED_INPUT_SOME_NAME`"));
    }

    #[test]
    fn output_mode_header_parsing() {
        let stderr = "# --- based-script ---\n# output = stderr\n# --- end-based-script ---\n";
        assert_eq!(
            parse_metadata(stderr, Path::new("cmd.sh")).unwrap().output,
            OutputMode::Stderr
        );
        assert_eq!(OutputMode::Stderr.as_env_str(), "stderr");
        let stdout = "# --- based-script ---\n# output = stdout\n# --- end-based-script ---\n";
        assert_eq!(
            parse_metadata(stdout, Path::new("doc.sh")).unwrap().output,
            OutputMode::Stdout
        );
        assert_eq!(OutputMode::Stdout.as_env_str(), "stdout");
        let mixed = "# --- based-script ---\n# output = mixed\n# --- end-based-script ---\n";
        assert_eq!(
            parse_metadata(mixed, Path::new("tail.sh")).unwrap().output,
            OutputMode::Mixed
        );
        assert_eq!(OutputMode::Mixed.as_env_str(), "mixed");
        let invalid = "# --- based-script ---\n# output = sideways\n# --- end-based-script ---\n";
        let err = parse_metadata(invalid, Path::new("bad.sh")).unwrap_err();
        assert!(err.contains("invalid output value `sideways`"), "{err}");
        assert!(err.contains("mixed, stdout, or stderr"), "{err}");

        assert!(has_stderr_content(" \n x\n"));
        assert!(!has_stderr_content(" \n\t\n"));
    }

    #[test]
    fn trusted_content_hash_covers_script_and_dependencies() {
        let dir = temp_dir("trusted-hash");
        let script = dir.join("main.sh");
        let helper = dir.join("helper.sh");
        let header = "#!/bin/sh\n\
             # --- based-script ---\n\
             # [dependency.helper]\n\
             # file = helper.sh\n\
             # --- end-based-script ---\n";
        write_exec(&helper, "#!/bin/sh\necho helper v1\n");
        write_exec(&script, &format!("{header}echo v1\n"));
        let meta = parse_metadata(&fs::read_to_string(&script).unwrap(), &script).unwrap();
        let hash = trusted_content_hash(&script, &meta).unwrap();
        assert_eq!(hash, trusted_content_hash(&script, &meta).unwrap());
        assert_eq!(hash.len(), 16);

        // Dependency content changes the hash; restoring it restores the hash.
        write_exec(&helper, "#!/bin/sh\necho helper v2\n");
        assert_ne!(hash, trusted_content_hash(&script, &meta).unwrap());
        write_exec(&helper, "#!/bin/sh\necho helper v1\n");
        assert_eq!(hash, trusted_content_hash(&script, &meta).unwrap());

        // Script body changes the hash even with an identical header.
        write_exec(&script, &format!("{header}echo v2\n"));
        assert_ne!(hash, trusted_content_hash(&script, &meta).unwrap());

        // A missing dependency cannot be hashed.
        fs::remove_file(&helper).unwrap();
        assert_eq!(trusted_content_hash(&script, &meta), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn runner_finishes_when_a_descendant_holds_the_pipes_open() {
        let dir = temp_dir("inherited-pipes");
        let script = dir.join("test.sh");
        let ctx = InvocationContext {
            current_file: None,
            current_dir: Some(dir.clone()),
            sandbox: SandboxMode::None,
            output: OutputMode::Mixed,
        };
        write_exec(&script, "#!/bin/sh\nsleep 5 &\nprintf 'complete\\n'\n");
        let start = std::time::Instant::now();
        let (out, _, exited, _) = collect_stream(&script, &[], &[], &ctx, &CancelHandle::new());
        assert_eq!(out, "complete\n");
        assert_eq!(exited, Some((Some(0), None, false)));
        assert!(start.elapsed() < std::time::Duration::from_secs(3));

        write_exec(&script, "#!/bin/sh\nsleep 5 &\ntouch started\nwait\n");
        let cancel = CancelHandle::new();
        let worker_cancel = cancel.clone();
        let worker = thread::spawn(move || collect_stream(&script, &[], &[], &ctx, &worker_cancel));
        let start = std::time::Instant::now();
        while !dir.join("started").exists() {
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            thread::sleep(std::time::Duration::from_millis(5));
        }
        let start = std::time::Instant::now();
        cancel.cancel();
        let (_, _, exited, _) = worker.join().unwrap();
        assert!(
            matches!(exited, Some((_, _, true))),
            "expected stopped=true, got {exited:?}"
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_and_sorts_scripts() {
        let dir = temp_dir("discover");
        write_exec(
            &dir.join("z.sh"),
            "#!/bin/sh\n# --- based-script ---\n# name = Alpha\n# --- end-based-script ---\n",
        );
        write_exec(
            &dir.join("a.sh"),
            "#!/bin/sh\n# --- based-script ---\n# name = Beta\n# --- end-based-script ---\n",
        );
        fs::write(dir.join(".hidden.sh"), "#!/bin/sh\n").unwrap();
        let (found, diags) = discover(&dir);
        assert!(diags.is_empty());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].display_name(), "Alpha");
        assert_eq!(found[1].display_name(), "Beta");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn installs_executable_copies_without_replacing_existing_files() {
        let dir = temp_dir("install");
        let source = dir.join("source.sh");
        let installed_dir = dir.join("installed");
        let body =
            b"#!/bin/sh\n# --- based-script ---\n# name = My Script\n# --- end-based-script ---\n";
        fs::write(&source, body).unwrap();
        assert!(!is_installed(&source, &installed_dir));

        let name = OsStr::new("renamed.sh");
        let installed = install_script(&source, &installed_dir, name).unwrap();
        assert!(is_installed(&installed, &installed_dir));
        assert!(is_executable_file(&installed));
        assert!(!is_executable_file(&source));
        assert_eq!(fs::read(&installed).unwrap(), body);
        assert_eq!(inspect_script(&installed).display_name(), "My Script");

        fs::write(&source, "#!/bin/sh\nexit 1\n").unwrap();
        let err = install_script(&source, &installed_dir, name).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&installed).unwrap(), body);
        assert_eq!(fs::read_dir(&installed_dir).unwrap().count(), 1);
        assert!(install_script(&source, &installed_dir, OsStr::new("../escape")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dependencies_use_the_resolved_script_folder_and_require_readable_files() {
        let dir = temp_dir("script-dependencies");
        let bundle = dir.join("bundle");
        fs::create_dir(&bundle).unwrap();
        let script = bundle.join("report.py");
        let source = "# --- based-script ---\n# [dependency.packer]\n# file = packer.py\n# [dependency.config]\n# file = report.conf\n# --- end-based-script ---\n";
        fs::write(&script, source).unwrap();
        let alias = dir.join("report.py");
        std::os::unix::fs::symlink(&script, &alias).unwrap();
        fs::write(dir.join("packer.py"), "wrong folder").unwrap();
        fs::create_dir(bundle.join("report.conf")).unwrap();

        let mut script = inspect_script(&alias);
        assert_eq!(script.missing_dependencies, ["packer.py", "report.conf"]);
        let packer = bundle.join("packer.py");
        fs::write(&packer, "").unwrap();
        fs::set_permissions(&packer, fs::Permissions::from_mode(0o600)).unwrap();
        script.refresh_dependencies();
        assert_eq!(script.missing_dependencies, ["report.conf"]);

        for name in ["../packer.py", "/packer.py", "sub/packer.py", "..", "."] {
            let invalid = source.replace("file = packer.py", &format!("file = {name}"));
            assert!(
                parse_metadata(&invalid, &alias)
                    .unwrap_err()
                    .contains("sibling filename")
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shipped_example_scripts_parse_cleanly() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scripts");
        let (found, diags) = discover(&root);
        assert!(diags.is_empty(), "diagnostics: {diags:?}");
        assert!(
            found.len() >= 2,
            "expected shipped example scripts in {}",
            root.display()
        );
        for script in &found {
            assert!(
                script.executable,
                "{} should be executable",
                script.path.display()
            );
            let meta = script
                .metadata
                .as_ref()
                .unwrap_or_else(|err| panic!("{} failed to parse: {err}", script.path.display()));
            assert!(!meta.fields.is_empty());
            assert!(script.missing_dependencies.is_empty());
        }
    }

    #[test]
    fn writable_flag_is_accepted_on_dir_and_rejected_on_other_types() {
        let ok_src = "\
#!/bin/sh
# --- based-script ---
# name = Archive
# sandbox = writable-dir
# [field.dest]
# type = dir
# writable = true
# --- end-based-script ---
";
        let meta = parse_metadata(ok_src, Path::new("archive.sh")).expect("valid writable dir");
        assert!(meta.fields[0].writable);

        let bad_src = "\
#!/bin/sh
# --- based-script ---
# name = Bad
# [field.name]
# type = text
# writable = true
# --- end-based-script ---
";
        let err = parse_metadata(bad_src, Path::new("bad.sh")).unwrap_err();
        assert!(err.contains("writable = true"), "unexpected error: {err}");
    }

    #[test]
    fn bundled_scripts_match_examples_directory() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scripts");
        let mut disk_files: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .filter_map(|entry| {
                let entry = entry.ok()?;
                entry
                    .file_type()
                    .ok()?
                    .is_file()
                    .then(|| entry.file_name().to_string_lossy().into_owned())
            })
            .collect();
        disk_files.sort();
        let mut bundled_files: Vec<String> = BUNDLED_SCRIPTS
            .iter()
            .map(|script| script.filename.to_string())
            .collect();
        bundled_files.sort();
        assert_eq!(bundled_files, disk_files);
        for script in BUNDLED_SCRIPTS {
            let on_disk = fs::read(root.join(script.filename)).unwrap();
            assert_eq!(script.bytes, on_disk.as_slice(), "{}", script.filename);
            assert!(!script.display_name().is_empty());
        }
    }

    #[test]
    fn bundled_scripts_detect_missing_and_modified_and_reinstall_cleanly() {
        let dir = temp_dir("bundled");
        let scripts_dir = dir.join("scripts");
        let external_dir = dir.join("external");
        fs::create_dir_all(&scripts_dir).unwrap();
        fs::create_dir_all(&external_dir).unwrap();

        let missing = missing_bundled_scripts(&scripts_dir);
        assert_eq!(missing.len(), BUNDLED_SCRIPTS.len());

        let report = bundled_script(OsStr::new("coding-project-report.py")).unwrap();
        let installed = install_bundled_script(report, &scripts_dir).unwrap();
        assert_eq!(fs::read(&installed).unwrap(), report.bytes);
        assert_eq!(
            fs::metadata(&installed).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            install_bundled_script(report, &scripts_dir)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            missing_bundled_scripts(&scripts_dir).len(),
            BUNDLED_SCRIPTS.len() - 1
        );
        assert!(differs_from_bundled(&installed, &scripts_dir).is_none());

        // Same filename outside the installed scripts directory is not offered for reinstall.
        let external = external_dir.join(report.filename);
        fs::write(&external, b"custom script\n").unwrap();
        assert!(differs_from_bundled(&external, &scripts_dir).is_none());

        // Different length triggers differs_from_bundled.
        fs::write(&installed, b"#!/bin/sh\necho edited\n").unwrap();
        assert_eq!(
            differs_from_bundled(&installed, &scripts_dir).map(|b| b.filename),
            Some(report.filename)
        );

        // Same length with a single changed byte also triggers differs_from_bundled.
        let mut flipped = report.bytes.to_vec();
        flipped[0] ^= 0x01;
        fs::write(&installed, &flipped).unwrap();
        assert_eq!(
            differs_from_bundled(&installed, &scripts_dir).map(|b| b.filename),
            Some(report.filename)
        );

        // Reinstall atomically restores the bundled bytes and executable permissions.
        reinstall_bundled_script(report, &scripts_dir).unwrap();
        assert_eq!(fs::read(&installed).unwrap(), report.bytes);
        assert_eq!(
            fs::metadata(&installed).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(differs_from_bundled(&installed, &scripts_dir).is_none());

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unmatched_exclude_patterns_detects_zero_matches_and_respects_cap() {
        let dir = temp_dir("unmatched-excludes");
        let src = dir.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("main.rs"), b"fn main() {}\n").unwrap();
        fs::write(dir.join("Cargo.lock"), b"").unwrap();

        let patterns = vec![
            "*.lock".to_owned(),
            "src/".to_owned(),
            "src/*.rs".to_owned(),
            "main.rs/".to_owned(),
            "*.py".to_owned(),
            "missing".to_owned(),
        ];

        // Empty include list stays neutral (all false).
        assert_eq!(
            unmatched_exclude_patterns(&[], &patterns, 1_000),
            vec![false; patterns.len()]
        );

        // Matched patterns are false; zero-match patterns (including dir-only
        // pattern against a file) are true.
        assert_eq!(
            unmatched_exclude_patterns(std::slice::from_ref(&dir), &patterns, 1_000),
            vec![false, false, false, true, true, true]
        );

        // Hitting the entry cap returns all false (no false-positive warnings).
        assert_eq!(
            unmatched_exclude_patterns(std::slice::from_ref(&dir), &patterns, 1),
            vec![false; patterns.len()]
        );

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parses_mixed_output_mode_and_streams_script_output() {
        let dir = temp_dir("stream-script");
        let script = dir.join("stream.sh");
        let source = r#"#!/bin/sh
# --- based-script ---
# name = Stream Demo
# output = mixed
# --- end-based-script ---
printf '\033[32mhello\033[0m %s\n' "$BASED_OUTPUT"
printf 'warn-line\n' >&2
"#;
        write_exec(&script, source);

        let meta = parse_metadata(source, &script).unwrap();
        assert_eq!(meta.output, OutputMode::Mixed);
        assert_eq!(meta.output.as_env_str(), "mixed");

        let ctx = InvocationContext {
            current_file: None,
            current_dir: Some(dir.clone()),
            sandbox: SandboxMode::None,
            output: meta.output,
        };
        let (args, env) = build_invocation(&meta, &[], &ctx);
        let (out_text, err_text, exited, run_err) =
            collect_stream(&script, &args, &env, &ctx, &CancelHandle::new());
        assert!(run_err.is_none());
        assert_eq!(out_text, "hello mixed\n");
        assert_eq!(err_text, "warn-line\n");
        assert_eq!(exited, Some((Some(0), None, false)));

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancels_script_with_sigterm_grace() {
        let dir = temp_dir("sigterm-grace");
        let ready = dir.join("ready");
        let trapped = dir.join("trapped");
        let script = dir.join("trap.sh");
        write_exec(
            &script,
            &format!(
                "#!/bin/sh\ntrap 'touch \"{}\"; exit 0' TERM\ntouch \"{}\"\nsleep 30 &\nwait $!\n",
                trapped.display(),
                ready.display()
            ),
        );

        let ctx = InvocationContext {
            current_file: None,
            current_dir: Some(dir.clone()),
            sandbox: SandboxMode::None,
            output: OutputMode::Mixed,
        };
        let cancel = CancelHandle::new();
        let worker_cancel = cancel.clone();
        let worker_script = script.clone();
        let handle =
            thread::spawn(move || collect_stream(&worker_script, &[], &[], &ctx, &worker_cancel));

        let start = std::time::Instant::now();
        while !ready.exists() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "timed out waiting for script to start"
            );
            thread::sleep(std::time::Duration::from_millis(10));
        }
        cancel.cancel();
        let (_, _, exited, _) = handle.join().unwrap();
        assert!(
            matches!(exited, Some((_, _, true))),
            "expected stopped=true, got {exited:?}"
        );
        assert!(
            trapped.exists(),
            "script should receive SIGTERM before SIGKILL on cancel"
        );

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn output_field_and_monospace_parse_validate_and_resolve() {
        let bundled = bundled_script(OsStr::new("shell-command.sh")).unwrap();
        let source = std::str::from_utf8(bundled.bytes).unwrap();
        let meta = parse_metadata(source, Path::new("shell-command.sh")).unwrap();
        assert_eq!(meta.output, OutputMode::Mixed);
        assert_eq!(meta.output_field.as_deref(), Some("output"));
        assert!(meta.fields[0].monospace);
        assert!(!meta.fields[1].monospace);

        assert_eq!(
            meta.effective_output(&[("output".into(), FieldValue::Text("stderr".into()))]),
            OutputMode::Stderr
        );
        assert_eq!(
            meta.effective_output(&[("output".into(), FieldValue::Text("stdout".into()))]),
            OutputMode::Stdout
        );
        // Falls back to header `output` when field is absent.
        assert_eq!(meta.effective_output(&[]), OutputMode::Mixed);

        // Rejects unknown output_field, non-choice output_field, and invalid option values.
        let bad_missing =
            "# --- based-script ---\n# output_field = nope\n# --- end-based-script ---\n";
        assert!(parse_metadata(bad_missing, Path::new("a.sh")).is_err());

        let bad_type = "# --- based-script ---\n# output_field = mode\n# [field.mode]\n# type = text\n# --- end-based-script ---\n";
        assert!(parse_metadata(bad_type, Path::new("a.sh")).is_err());

        let bad_opt = "# --- based-script ---\n# output_field = mode\n# [field.mode]\n# type = choice\n# options = mixed | bogus\n# --- end-based-script ---\n";
        assert!(parse_metadata(bad_opt, Path::new("a.sh")).is_err());

        // Rejects monospace on non-text/multiline fields.
        let bad_mono = "# --- based-script ---\n# [field.n]\n# type = int\n# monospace = true\n# --- end-based-script ---\n";
        assert!(parse_metadata(bad_mono, Path::new("a.sh")).is_err());
    }
}
