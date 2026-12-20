//! Bundled script catalog, installation and user script/docs directory helpers.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::parse_metadata;
use crate::core::fsutil::{copy_file_noreplace, data_home, write_bytes_atomic};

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
        bytes: include_bytes!("../../../examples/scripts/coding-project-report.py"),
    },
    BundledScript {
        filename: "create-archive.sh",
        bytes: include_bytes!("../../../examples/scripts/create-archive.sh"),
    },
    BundledScript {
        filename: "prompt-packer.py",
        bytes: include_bytes!("../../../examples/scripts/prompt-packer.py"),
    },
    BundledScript {
        filename: "shell-command.sh",
        bytes: include_bytes!("../../../examples/scripts/shell-command.sh"),
    },
];

/// Bundled scripting guide embedded in the binary so bundled presets referencing
/// `@DOCS_DIR@/scripts.md` can ensure it exists even without running `install.sh`.
pub const BUNDLED_SCRIPTS_DOC: &str = include_str!("../../../docs/scripts.md");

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
