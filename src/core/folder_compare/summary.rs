//! Read-only row summary cards, recursive folder counting, and side-action
//! eligibility for Folder Compare rows.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use crate::core::explorer::format_file_size;
use crate::core::textstats::format_thousands;

use super::{CompareNode, CompareStatus, EntryKind};

/// Visual icon category for a read-only row summary card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntrySummaryKind {
    File,
    Folder,
    BrokenLink,
    Other,
}

/// Read-only metadata summary displayed in one pane of a summary view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntrySummary {
    pub kind: EntrySummaryKind,
    pub label: &'static str,
    pub detail_lines: Vec<String>,
}

/// Recursive folder content counts used by Folder summary cards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderCount {
    pub folders: usize,
    pub files: usize,
    pub truncated: bool,
    pub unreadable: bool,
}

impl FolderCount {
    pub fn total(&self) -> usize {
        self.folders.saturating_add(self.files)
    }
}

impl EntrySummary {
    /// Append an extra note line separated by a blank row above it.
    pub fn with_extra_note(mut self, note: &str) -> Self {
        self.detail_lines.push(String::new());
        self.detail_lines.push(note.to_string());
        self
    }

    /// Insert a symlink target detail line immediately after `Type:` when
    /// present.
    pub fn with_symlink_target(mut self, target: &str) -> Self {
        let insert_at = self
            .detail_lines
            .iter()
            .position(|l| l.starts_with("Type:"))
            .map(|i| i + 1)
            .unwrap_or(self.detail_lines.len());
        self.detail_lines
            .insert(insert_at, format!("Target: {target}"));
        self
    }
}

/// Format a [`FolderCount`] for display inside a folder summary card.
pub fn format_folder_count(count: &FolderCount) -> String {
    if count.unreadable {
        return "Contents unavailable".to_string();
    }
    if count.truncated {
        return format!("{}+ entries", format_thousands(count.total()));
    }
    let folder_noun = if count.folders == 1 {
        "folder"
    } else {
        "folders"
    };
    let file_noun = if count.files == 1 { "file" } else { "files" };
    format!(
        "{} {folder_noun}, {} {file_noun}",
        format_thousands(count.folders),
        format_thousands(count.files)
    )
}

/// Build an [`EntrySummary`] for one side of a row summary view.
///
/// The modified timestamp is displayed in the pane header rather than repeated
/// below the icon. When `folder_count` is `Some`, a `Dir` entry displays the
/// formatted count line; when `None`, it displays `"Counting…"` until
/// background counting completes.
pub fn build_entry_summary(
    kind: EntryKind,
    size: Option<u64>,
    too_large_note: bool,
    folder_count: Option<&FolderCount>,
) -> EntrySummary {
    let mut detail_lines = Vec::new();
    match kind {
        EntryKind::File | EntryKind::SymlinkFile => {
            let size_text = size
                .map(format_file_size)
                .unwrap_or_else(|| "—".to_string());
            detail_lines.push(format!("Size: {size_text}"));
            detail_lines.push(format!("Type: {}", kind.type_description()));
            if too_large_note {
                detail_lines.push(String::new());
                detail_lines.push("Too large to display (16 MiB limit)".to_string());
            }
            EntrySummary {
                kind: EntrySummaryKind::File,
                label: "File",
                detail_lines,
            }
        }
        EntryKind::Dir => {
            let contents = match folder_count {
                Some(count) => format_folder_count(count),
                None => "Counting…".to_string(),
            };
            detail_lines.push(contents);
            EntrySummary {
                kind: EntrySummaryKind::Folder,
                label: "Folder",
                detail_lines,
            }
        }
        EntryKind::BrokenSymlink => {
            detail_lines.push(format!("Type: {}", kind.type_description()));
            EntrySummary {
                kind: EntrySummaryKind::BrokenLink,
                label: "Broken link",
                detail_lines,
            }
        }
        EntryKind::SymlinkDir | EntryKind::Other => {
            detail_lines.push(format!("Type: {}", kind.type_description()));
            EntrySummary {
                kind: EntrySummaryKind::Other,
                label: "Other",
                detail_lines,
            }
        }
    }
}

/// Recursively count folders and files under `dir`, including hidden entries,
/// without following symlinked directories.
///
/// Returns `None` if cancelled via `cancel`. Stops and sets `truncated = true`
/// when `max_entries` is reached.
pub fn count_folder_contents(
    dir: &Path,
    max_entries: usize,
    cancel: &AtomicBool,
) -> Option<FolderCount> {
    let mut count = FolderCount::default();
    let root_entries = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(_) => {
            count.unreadable = true;
            return Some(count);
        }
    };
    let mut stack = vec![root_entries];
    while let Some(iter) = stack.last_mut() {
        if cancel.load(AtomicOrdering::Relaxed) {
            return None;
        }
        let Some(entry_res) = iter.next() else {
            stack.pop();
            continue;
        };
        if count.total() >= max_entries {
            count.truncated = true;
            break;
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        let Ok(sym) = fs::symlink_metadata(&path) else {
            continue;
        };
        let ft = sym.file_type();
        if ft.is_symlink() {
            if fs::metadata(&path).is_ok_and(|target| target.is_file()) {
                count.files += 1;
            }
        } else if ft.is_dir() {
            count.folders += 1;
            if let Ok(sub) = fs::read_dir(&path) {
                stack.push(sub);
            }
        } else if ft.is_file() {
            count.files += 1;
        }
    }
    Some(count)
}

/// Whole-entry side actions available in row views and context menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideAction {
    CopyToRight,
    CopyToLeft,
    OverwriteRight,
    OverwriteLeft,
    DeleteFile,
    DeleteFolder,
}

impl SideAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::CopyToRight => "Copy to Right",
            Self::CopyToLeft => "Copy to Left",
            Self::OverwriteRight => "Overwrite Right Side",
            Self::OverwriteLeft => "Overwrite Left Side",
            Self::DeleteFile => "Delete File",
            Self::DeleteFolder => "Delete Folder",
        }
    }

    pub fn is_destructive(self) -> bool {
        matches!(
            self,
            Self::OverwriteRight | Self::OverwriteLeft | Self::DeleteFile | Self::DeleteFolder
        )
    }
}

/// Left and right side actions for a single row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowSideActions {
    pub left: Option<SideAction>,
    pub right: Option<SideAction>,
}

/// True when `node` represents a pair whose existing entries can overwrite each
/// other (regular files, file symlinks, and real folders in cross-type pairs).
fn is_replaceable_pair(node: &CompareNode) -> bool {
    matches!(
        node.status,
        CompareStatus::Different
            | CompareStatus::BinaryDiffers
            | CompareStatus::TooLarge
            | CompareStatus::TypeDiffers
    ) && matches!(
        (node.kind_left, node.kind_right),
        (Some(kl), Some(kr))
            if kl.is_copyable()
                && kr.is_copyable()
                && !(kl == EntryKind::Dir && kr == EntryKind::Dir)
    )
}

/// True when copying left → right is supported for `node`.
pub fn can_copy_right(node: &CompareNode) -> bool {
    match node.status {
        CompareStatus::LeftOnly => node.kind_left.is_some_and(EntryKind::is_copyable),
        CompareStatus::Different
        | CompareStatus::BinaryDiffers
        | CompareStatus::TooLarge
        | CompareStatus::TypeDiffers => is_replaceable_pair(node),
        _ => false,
    }
}

/// True when copying right → left is supported for `node`.
pub fn can_copy_left(node: &CompareNode) -> bool {
    match node.status {
        CompareStatus::RightOnly => node.kind_right.is_some_and(EntryKind::is_copyable),
        CompareStatus::Different
        | CompareStatus::BinaryDiffers
        | CompareStatus::TooLarge
        | CompareStatus::TypeDiffers => is_replaceable_pair(node),
        _ => false,
    }
}

/// True when activating `node` opens the read-only two-pane summary view.
pub fn is_summary_openable(node: &CompareNode) -> bool {
    match node.status {
        CompareStatus::TypeDiffers | CompareStatus::TooLarge | CompareStatus::BinaryDiffers => true,
        CompareStatus::LeftOnly | CompareStatus::RightOnly => node.is_dir(),
        _ => false,
    }
}

/// Derive the explicit left/right side actions for a row view.
pub fn row_side_actions(node: &CompareNode) -> RowSideActions {
    match node.status {
        CompareStatus::LeftOnly => RowSideActions {
            left: node.kind_left.map(|k| {
                if k == EntryKind::Dir {
                    SideAction::DeleteFolder
                } else {
                    SideAction::DeleteFile
                }
            }),
            right: node
                .kind_left
                .filter(|k| k.is_copyable())
                .map(|_| SideAction::CopyToRight),
        },
        CompareStatus::RightOnly => RowSideActions {
            left: node
                .kind_right
                .filter(|k| k.is_copyable())
                .map(|_| SideAction::CopyToLeft),
            right: node.kind_right.map(|k| {
                if k == EntryKind::Dir {
                    SideAction::DeleteFolder
                } else {
                    SideAction::DeleteFile
                }
            }),
        },
        CompareStatus::Different
        | CompareStatus::BinaryDiffers
        | CompareStatus::TooLarge
        | CompareStatus::TypeDiffers => RowSideActions {
            left: can_copy_left(node).then_some(SideAction::OverwriteLeft),
            right: can_copy_right(node).then_some(SideAction::OverwriteRight),
        },
        CompareStatus::Identical | CompareStatus::Unreadable => RowSideActions::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::temp_dir;
    use super::*;
    use crate::core::MAX_OPEN_BYTES;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    #[test]
    fn entry_summary_and_folder_count_formatting() {
        let file = build_entry_summary(EntryKind::File, Some(2048), false, None);
        assert_eq!(file.kind, EntrySummaryKind::File);
        assert_eq!(file.label, "File");
        assert!(file.detail_lines.iter().any(|l| l.contains("2.0 KiB")));
        assert!(file.detail_lines.iter().any(|l| l == "Type: Regular file"));
        assert!(!file.detail_lines.iter().any(|l| l.starts_with("Modified:")));
        assert!(!file.detail_lines.iter().any(|l| l.contains("16 MiB")));

        let large =
            build_entry_summary(EntryKind::SymlinkFile, Some(MAX_OPEN_BYTES + 1), true, None)
                .with_symlink_target("/tmp/real.bin");
        assert_eq!(large.kind, EntrySummaryKind::File);
        assert_eq!(
            large.detail_lines,
            vec![
                "Size: 16.0 MiB".to_string(),
                "Type: Symbolic link to file".to_string(),
                "Target: /tmp/real.bin".to_string(),
                String::new(),
                "Too large to display (16 MiB limit)".to_string(),
            ]
        );

        let binary = build_entry_summary(EntryKind::File, Some(512), false, None)
            .with_extra_note("Binary or non-UTF-8 file");
        assert_eq!(
            binary.detail_lines,
            vec![
                "Size: 512 B".to_string(),
                "Type: Regular file".to_string(),
                String::new(),
                "Binary or non-UTF-8 file".to_string(),
            ]
        );

        let counting = build_entry_summary(EntryKind::Dir, None, false, None);
        assert_eq!(counting.kind, EntrySummaryKind::Folder);
        assert_eq!(counting.label, "Folder");
        assert_eq!(counting.detail_lines, vec!["Counting…".to_string()]);

        assert_eq!(
            format_folder_count(&FolderCount {
                folders: 1,
                files: 1,
                truncated: false,
                unreadable: false,
            }),
            "1 folder, 1 file"
        );
        assert_eq!(
            format_folder_count(&FolderCount {
                folders: 0,
                files: 2,
                truncated: false,
                unreadable: false,
            }),
            "0 folders, 2 files"
        );
        assert_eq!(
            format_folder_count(&FolderCount {
                folders: 100,
                files: 49_900,
                truncated: true,
                unreadable: false,
            }),
            "50,000+ entries"
        );
        assert_eq!(
            format_folder_count(&FolderCount {
                unreadable: true,
                ..FolderCount::default()
            }),
            "Contents unavailable"
        );

        let broken = build_entry_summary(EntryKind::BrokenSymlink, None, false, None);
        assert_eq!(broken.kind, EntrySummaryKind::BrokenLink);
        assert_eq!(broken.label, "Broken link");

        let other = build_entry_summary(EntryKind::SymlinkDir, None, false, None);
        assert_eq!(other.kind, EntrySummaryKind::Other);
        assert_eq!(other.label, "Other");
    }

    #[test]
    fn count_folder_contents_includes_hidden_skips_dir_symlinks_and_truncates() {
        let base = temp_dir("folder-count");
        let root = base.join("root");
        let sub = root.join("sub");
        let ext = base.join("ext");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&ext).unwrap();
        fs::write(root.join("a.txt"), "a").unwrap();
        fs::write(root.join(".hidden"), "h").unwrap();
        fs::write(sub.join("b.txt"), "b").unwrap();
        fs::write(ext.join("outside.txt"), "x").unwrap();
        symlink(root.join("a.txt"), root.join("file_link")).unwrap();
        symlink(&ext, root.join("dir_link")).unwrap();
        symlink(base.join("missing"), root.join("broken_link")).unwrap();

        let cancel = AtomicBool::new(false);
        let count = count_folder_contents(&root, 100, &cancel).unwrap();
        assert_eq!(count.folders, 1);
        assert_eq!(count.files, 4); // a.txt, .hidden, sub/b.txt, file_link
        assert!(!count.truncated);
        assert!(!count.unreadable);

        let truncated = count_folder_contents(&root, 2, &cancel).unwrap();
        assert!(truncated.truncated);
        assert_eq!(truncated.total(), 2);

        let cancelled = AtomicBool::new(true);
        assert!(count_folder_contents(&root, 100, &cancelled).is_none());

        let missing = count_folder_contents(&base.join("does-not-exist"), 100, &cancel).unwrap();
        assert!(missing.unreadable);

        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn side_action_matrix_and_labels() {
        let make = |kl, kr, status| CompareNode {
            name: "x".to_string(),
            rel_path: PathBuf::from("x"),
            kind_left: kl,
            kind_right: kr,
            size_left: None,
            size_right: None,
            mtime_left: None,
            mtime_right: None,
            status,
            children: Vec::new(),
        };

        assert_eq!(
            row_side_actions(&make(Some(EntryKind::File), None, CompareStatus::LeftOnly)),
            RowSideActions {
                left: Some(SideAction::DeleteFile),
                right: Some(SideAction::CopyToRight),
            }
        );
        assert_eq!(
            row_side_actions(&make(Some(EntryKind::Dir), None, CompareStatus::LeftOnly)),
            RowSideActions {
                left: Some(SideAction::DeleteFolder),
                right: Some(SideAction::CopyToRight),
            }
        );
        assert_eq!(
            row_side_actions(&make(None, Some(EntryKind::File), CompareStatus::RightOnly)),
            RowSideActions {
                left: Some(SideAction::CopyToLeft),
                right: Some(SideAction::DeleteFile),
            }
        );
        assert_eq!(
            row_side_actions(&make(None, Some(EntryKind::Dir), CompareStatus::RightOnly)),
            RowSideActions {
                left: Some(SideAction::CopyToLeft),
                right: Some(SideAction::DeleteFolder),
            }
        );
        assert_eq!(
            row_side_actions(&make(
                Some(EntryKind::File),
                Some(EntryKind::File),
                CompareStatus::TooLarge
            )),
            RowSideActions {
                left: Some(SideAction::OverwriteLeft),
                right: Some(SideAction::OverwriteRight),
            }
        );
        assert_eq!(
            row_side_actions(&make(
                Some(EntryKind::File),
                Some(EntryKind::Dir),
                CompareStatus::TypeDiffers
            )),
            RowSideActions {
                left: Some(SideAction::OverwriteLeft),
                right: Some(SideAction::OverwriteRight),
            }
        );
        assert_eq!(
            row_side_actions(&make(
                Some(EntryKind::Dir),
                Some(EntryKind::SymlinkDir),
                CompareStatus::TypeDiffers
            )),
            RowSideActions {
                left: None,
                right: None,
            }
        );
        assert_eq!(SideAction::CopyToRight.label(), "Copy to Right");
        assert_eq!(SideAction::CopyToLeft.label(), "Copy to Left");
        assert_eq!(SideAction::OverwriteRight.label(), "Overwrite Right Side");
        assert_eq!(SideAction::OverwriteLeft.label(), "Overwrite Left Side");
        assert_eq!(SideAction::DeleteFile.label(), "Delete File");
        assert_eq!(SideAction::DeleteFolder.label(), "Delete Folder");
    }
}
