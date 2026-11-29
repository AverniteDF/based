//! Fixed slots for persistent, app-owned notes.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::MAX_OPEN_BYTES;
use super::document::ensure_save_size;
use super::fsutil::{self, ReadError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scratchpad {
    Red,
    Amber,
    Green,
    Blue,
    Violet,
}

impl Scratchpad {
    pub const ALL: [Self; 5] = [
        Self::Red,
        Self::Amber,
        Self::Green,
        Self::Blue,
        Self::Violet,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Red => "Red Scratchpad",
            Self::Amber => "Amber Scratchpad",
            Self::Green => "Green Scratchpad",
            Self::Blue => "Blue Scratchpad",
            Self::Violet => "Violet Scratchpad",
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Red => "red.txt",
            Self::Amber => "amber.txt",
            Self::Green => "green.txt",
            Self::Blue => "blue.txt",
            Self::Violet => "violet.txt",
        }
    }

    pub fn path(self, root: &Path) -> PathBuf {
        root.join(self.file_name())
    }

    /// Only an absent slot starts out empty. A symlink or non-regular file is
    /// a storage error, even if opening it as an ordinary file would work.
    pub fn load(self, root: &Path) -> Result<Option<String>, ReadError> {
        let path = self.path(root);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                fsutil::read_utf8_limited(&path, MAX_OPEN_BYTES).map(Some)
            }
            Ok(_) => Err(ReadError::NotRegularFile),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(ReadError::Io(err)),
        }
    }

    pub fn save(self, root: &Path, previous: &str, text: &str) -> Result<(), String> {
        ensure_save_size(text).map_err(|err| err.to_string())?;
        if text.as_bytes().contains(&0) {
            return Err(ReadError::NulByte.to_string());
        }
        let on_disk = self.load(root).map_err(|err| err.to_string())?;
        if on_disk.as_deref().is_some_and(|saved| saved != previous) {
            return Err("The scratchpad changed on disk. Use Save a Copy… to keep your edits in a separate file.".to_string());
        }
        fsutil::write_private(root, &self.path(root), text, on_disk.is_some())
            .map_err(|err| err.to_string())
    }
}
