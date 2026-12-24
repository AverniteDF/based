//! The restorable part of a window: tab identities and sidebar layout.

use std::ffi::OsString;
use std::fmt::Write;
use std::fs;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::folder_compare::CompareSortColumn;
use super::fsutil::{self, ReadError};
use super::scratchpads::Scratchpad;
use super::trash::SortDirection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabViewState {
    pub read_only: bool,
    pub word_wrap: bool,
    pub markdown_preview: bool,
}

impl Default for TabViewState {
    fn default() -> Self {
        Self {
            read_only: false,
            word_wrap: true,
            markdown_preview: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderCompareViewState {
    pub show_identical: bool,
    pub show_different: bool,
    pub show_left_only: bool,
    pub show_right_only: bool,
    pub show_issues: bool,
    pub show_hidden: bool,
    pub sort_column: CompareSortColumn,
    pub sort_direction: SortDirection,
}

impl Default for FolderCompareViewState {
    fn default() -> Self {
        Self {
            show_identical: true,
            show_different: true,
            show_left_only: true,
            show_right_only: true,
            show_issues: true,
            show_hidden: false,
            sort_column: CompareSortColumn::Status,
            sort_direction: SortDirection::Ascending,
        }
    }
}

fn sort_column_name(column: CompareSortColumn) -> &'static str {
    match column {
        CompareSortColumn::Name => "name",
        CompareSortColumn::Location => "location",
        CompareSortColumn::Status => "status",
        CompareSortColumn::LeftSize => "left_size",
        CompareSortColumn::LeftModified => "left_modified",
        CompareSortColumn::RightSize => "right_size",
        CompareSortColumn::RightModified => "right_modified",
    }
}

fn parse_sort_column(name: &str) -> Option<CompareSortColumn> {
    match name {
        "name" => Some(CompareSortColumn::Name),
        "location" => Some(CompareSortColumn::Location),
        "status" => Some(CompareSortColumn::Status),
        "left_size" => Some(CompareSortColumn::LeftSize),
        "left_modified" => Some(CompareSortColumn::LeftModified),
        "right_size" => Some(CompareSortColumn::RightSize),
        "right_modified" => Some(CompareSortColumn::RightModified),
        _ => None,
    }
}

fn sort_direction_name(direction: SortDirection) -> &'static str {
    match direction {
        SortDirection::Ascending => "asc",
        SortDirection::Descending => "desc",
    }
}

fn parse_sort_direction(name: &str) -> Option<SortDirection> {
    match name {
        "asc" => Some(SortDirection::Ascending),
        "desc" => Some(SortDirection::Descending),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionTab {
    File {
        path: PathBuf,
        view: TabViewState,
    },
    Scratchpad {
        pad: Scratchpad,
        view: TabViewState,
    },
    Compare {
        left: PathBuf,
        right: PathBuf,
        folder_view: Option<FolderCompareViewState>,
    },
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
                SessionTab::File { path, view } => {
                    let _ = writeln!(
                        text,
                        "file\t{active}\t{}\t{}\t{}\t{}",
                        encode_path(path),
                        view.read_only,
                        view.word_wrap,
                        view.markdown_preview
                    );
                }
                SessionTab::Scratchpad { pad, view } => {
                    let _ = writeln!(
                        text,
                        "scratchpad\t{active}\t{}\t{}\t{}\tfalse",
                        pad.file_name(),
                        view.read_only,
                        view.word_wrap
                    );
                }
                SessionTab::Compare {
                    left,
                    right,
                    folder_view: Some(view),
                } => {
                    let _ = writeln!(
                        text,
                        "compare\t{active}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                        encode_path(left),
                        encode_path(right),
                        view.show_identical,
                        view.show_different,
                        view.show_left_only,
                        view.show_right_only,
                        view.show_issues,
                        view.show_hidden,
                        sort_column_name(view.sort_column),
                        sort_direction_name(view.sort_direction)
                    );
                }
                SessionTab::Compare {
                    left,
                    right,
                    folder_view: None,
                } => {
                    let _ = writeln!(
                        text,
                        "compare\t{active}\t{}\t{}",
                        encode_path(left),
                        encode_path(right)
                    );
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
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.as_slice() {
                [
                    kind @ ("file" | "scratchpad"),
                    active,
                    value,
                    read_only,
                    word_wrap,
                    markdown_preview,
                ] => {
                    let (Ok(read_only), Ok(word_wrap), Ok(markdown_preview)) = (
                        read_only.parse(),
                        word_wrap.parse(),
                        markdown_preview.parse(),
                    ) else {
                        continue;
                    };
                    let tab = if *kind == "file" {
                        decode_path(value).map(|path| SessionTab::File {
                            path,
                            view: TabViewState {
                                read_only,
                                word_wrap,
                                markdown_preview,
                            },
                        })
                    } else {
                        Scratchpad::ALL
                            .into_iter()
                            .find(|pad| pad.file_name() == *value)
                            .map(|pad| SessionTab::Scratchpad {
                                pad,
                                view: TabViewState {
                                    read_only,
                                    word_wrap,
                                    markdown_preview: false,
                                },
                            })
                    };
                    if let Some(tab) = tab {
                        if *active == "true" {
                            layout.active = Some(layout.tabs.len());
                        }
                        layout.tabs.push(tab);
                    }
                }
                [
                    "compare",
                    active,
                    left,
                    right,
                    show_identical,
                    show_different,
                    show_left_only,
                    show_right_only,
                    show_issues,
                    show_hidden,
                    sort_column,
                    sort_direction,
                ] => {
                    if let (
                        Some(left),
                        Some(right),
                        Ok(show_identical),
                        Ok(show_different),
                        Ok(show_left_only),
                        Ok(show_right_only),
                        Ok(show_issues),
                        Ok(show_hidden),
                        Some(sort_column),
                        Some(sort_direction),
                    ) = (
                        decode_path(left),
                        decode_path(right),
                        show_identical.parse(),
                        show_different.parse(),
                        show_left_only.parse(),
                        show_right_only.parse(),
                        show_issues.parse(),
                        show_hidden.parse(),
                        parse_sort_column(sort_column),
                        parse_sort_direction(sort_direction),
                    ) {
                        if *active == "true" {
                            layout.active = Some(layout.tabs.len());
                        }
                        layout.tabs.push(SessionTab::Compare {
                            left,
                            right,
                            folder_view: Some(FolderCompareViewState {
                                show_identical,
                                show_different,
                                show_left_only,
                                show_right_only,
                                show_issues,
                                show_hidden,
                                sort_column,
                                sort_direction,
                            }),
                        });
                    }
                }
                ["compare", active, left, right] => {
                    if let (Some(left), Some(right)) = (decode_path(left), decode_path(right)) {
                        if *active == "true" {
                            layout.active = Some(layout.tabs.len());
                        }
                        layout.tabs.push(SessionTab::Compare {
                            left,
                            right,
                            folder_view: None,
                        });
                    }
                }
                ["sidebar", visible, width, folder] => {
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
                SessionTab::File {
                    path: unusual_path.clone(),
                    view: TabViewState {
                        read_only: true,
                        word_wrap: false,
                        markdown_preview: true,
                    },
                },
                SessionTab::Scratchpad {
                    pad: Scratchpad::Blue,
                    view: TabViewState {
                        read_only: false,
                        word_wrap: false,
                        markdown_preview: false,
                    },
                },
                SessionTab::Compare {
                    left: unusual_path.clone(),
                    right: PathBuf::from("/notes/other"),
                    folder_view: None,
                },
                SessionTab::Compare {
                    left: PathBuf::from("/notes/left"),
                    right: PathBuf::from("/notes/right"),
                    folder_view: Some(FolderCompareViewState {
                        show_identical: false,
                        show_different: true,
                        show_left_only: true,
                        show_right_only: false,
                        show_issues: false,
                        show_hidden: true,
                        sort_column: CompareSortColumn::LeftModified,
                        sort_direction: SortDirection::Descending,
                    }),
                },
            ],
            active: Some(1),
            sidebar: Some(SidebarLayout {
                folder: unusual_path,
                visible: false,
                width: 320,
            }),
        };
        let text = format!(
            "file\ttrue\t00\tfalse\ttrue\tfalse\nfile\ttrue\tno-path\tfalse\ttrue\tfalse\nscratchpad\ttrue\tunknown.txt\tfalse\ttrue\tfalse\ncompare\tfalse\t2f61\t2f62\ttrue\ttrue\ttrue\tfalse\tfalse\tstatus\tasc\n{}",
            layout.encode()
        );
        assert_eq!(SessionLayout::parse(&text), layout);
    }
}
