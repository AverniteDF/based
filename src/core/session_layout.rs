//! The restorable part of a window: tab identities and sidebar layout.

use std::ffi::OsString;
use std::fmt::Write;
use std::fs;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::fsutil::{self, ReadError};
use super::scratchpads::Scratchpad;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionTab {
    File(PathBuf),
    Scratchpad(Scratchpad),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarLayout {
    pub folder: PathBuf,
    pub visible: bool,
    pub width: i32,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct SessionLayout {
    pub tabs: Vec<SessionTab>,
    pub active: Option<usize>,
    pub sidebar: Option<SidebarLayout>,
}

impl SessionLayout {
    pub fn load(root: &Path) -> Result<Self, ReadError> {
        match fsutil::read_utf8_limited(&root.join("layout"), super::MAX_OPEN_BYTES) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(ReadError::Io(err)) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }

    pub fn save(&self, root: &Path) -> io::Result<()> {
        let path = root.join("layout");
        if self.tabs.is_empty() && self.sidebar.is_none() {
            return match fs::remove_file(path) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            };
        }
        fsutil::write_private(root, &path, &self.encode(), true)
    }

    fn encode(&self) -> String {
        let mut text = String::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            let active = self.active == Some(index);
            match tab {
                SessionTab::File(path) => {
                    let _ = writeln!(text, "file\t{active}\t{}", encode_path(path));
                }
                SessionTab::Scratchpad(pad) => {
                    let _ = writeln!(text, "scratchpad\t{active}\t{}", pad.file_name());
                }
            }
        }
        if let Some(sidebar) = &self.sidebar {
            let _ = writeln!(
                text,
                "sidebar\t{}\t{}\t{}",
                sidebar.visible,
                sidebar.width,
                encode_path(&sidebar.folder)
            );
        }
        text
    }

    fn parse(text: &str) -> Self {
        let mut layout = Self::default();
        for line in text.lines() {
            let mut fields = line.split('\t');
            match (fields.next(), fields.next(), fields.next(), fields.next()) {
                (Some(kind @ ("file" | "scratchpad")), Some(active), Some(value), None) => {
                    let tab = if kind == "file" {
                        decode_path(value).map(SessionTab::File)
                    } else {
                        Scratchpad::ALL
                            .into_iter()
                            .find(|pad| pad.file_name() == value)
                            .map(SessionTab::Scratchpad)
                    };
                    if let Some(tab) = tab {
                        if active == "true" {
                            layout.active = Some(layout.tabs.len());
                        }
                        layout.tabs.push(tab);
                    }
                }
                (Some("sidebar"), Some(visible), Some(width), Some(folder))
                    if fields.next().is_none() =>
                {
                    if let (Ok(visible), Ok(width), Some(folder)) =
                        (visible.parse(), width.parse::<i32>(), decode_path(folder))
                        && width > 0
                    {
                        layout.sidebar = Some(SidebarLayout {
                            folder,
                            visible,
                            width,
                        });
                    }
                }
                _ => {}
            }
        }
        layout
    }
}

// Encode filesystem bytes so paths containing tabs, newlines or non-UTF-8
// names round-trip through the line-based session file.
fn encode_path(path: &Path) -> String {
    let bytes = path.as_os_str().as_bytes();
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn decode_path(encoded: &str) -> Option<PathBuf> {
    let (pairs, remainder) = encoded.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let bytes = pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect::<Option<Vec<_>>>()?;
    if bytes.contains(&0) {
        return None;
    }
    let path = PathBuf::from(OsString::from_vec(bytes));
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_round_trips_arbitrary_paths_and_ignores_invalid_entries() {
        let unusual_path = PathBuf::from(OsString::from_vec(b"/notes\t\n\xff".to_vec()));
        let layout = SessionLayout {
            tabs: vec![
                SessionTab::File(unusual_path.clone()),
                SessionTab::Scratchpad(Scratchpad::Blue),
            ],
            active: Some(1),
            sidebar: Some(SidebarLayout {
                folder: unusual_path,
                visible: false,
                width: 320,
            }),
        };
        let text = format!(
            "file\ttrue\t00\nfile\ttrue\tno-path\nscratchpad\ttrue\tunknown.txt\n{}",
            layout.encode()
        );
        assert_eq!(SessionLayout::parse(&text), layout);
    }
}
