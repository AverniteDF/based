//! Renaming or moving the open document's file, carrying its baseline along,
//! free of any toolkit types.
//!
//! The user supplies either a new file name (rename in place) or a path
//! (move). A path may be absolute, relative to the file's current folder, or
//! start with `~/`. A path that names an existing folder, or ends in `/`,
//! moves the file into that folder under its current name. The destination
//! folder must already exist and nothing is overwritten.
//!
//! The live file is moved first because it is the source of truth; the
//! baseline follows. If the baseline cannot be moved, the file stays where it
//! went and the old baseline remains an orphan that Manage App… → Baseline
//! Snapshots can link.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::fsutil::{self, CopiedFile};
use super::snapshot_store::SnapshotStore;

#[derive(Debug)]
pub enum RenameError {
    /// The input is empty (after trimming).
    Empty,
    /// The input contains NUL or does not end in a usable file name.
    InvalidName,
    /// The destination is the file's current path.
    Unchanged,
    /// The destination folder does not exist.
    MissingFolder(PathBuf),
    /// Another file already has the destination path.
    TargetExists(PathBuf),
    /// A folder cannot be moved into itself or one of its descendants.
    IntoSelf,
    OpenDestination,
    ScratchpadDestination,
    ScratchpadSource,
    ReviewingFile,
    ReviewingFolder,
    Io(io::Error),
}

impl fmt::Display for RenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenameError::Empty => write!(f, "That is not a valid file name or path"),
            RenameError::InvalidName => write!(f, "That is not a valid file name or path"),
            RenameError::Unchanged => write!(f, "The file is already there."),
            RenameError::MissingFolder(path) => {
                write!(f, "The folder {} does not exist", path.display())
            }
            RenameError::TargetExists(path) => {
                write!(f, "{} already exists.", path.display())
            }
            RenameError::IntoSelf => write!(f, "A folder cannot be moved into itself."),
            RenameError::OpenDestination => write!(f, "That file is already open in another tab."),
            RenameError::ScratchpadDestination => {
                write!(f, "Choose a location outside Based’s scratchpad storage.")
            }
            RenameError::ScratchpadSource => {
                write!(
                    f,
                    "Based’s scratchpad storage cannot be moved or deleted here. Use Save a Copy… to export a scratchpad."
                )
            }
            RenameError::ReviewingFile => {
                write!(f, "Leave Diff Mode before renaming or moving this file.")
            }
            RenameError::ReviewingFolder => write!(
                f,
                "Leave Diff Mode on open files inside this folder before renaming or moving it."
            ),
            RenameError::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for RenameError {}

/// Expand a leading `~` or `~/` to the home folder, when `HOME` is set.
fn expand_home(input: &str) -> PathBuf {
    if (input == "~" || input.starts_with("~/"))
        && let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty())
    {
        let rest = input.trim_start_matches('~').trim_start_matches('/');
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(input)
}

/// Work out the new canonical path for `current` from the user's `input`.
/// The destination folder is canonicalized, so it must exist.
fn plan(current: &Path, input: &str) -> Result<PathBuf, RenameError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(RenameError::Empty);
    }
    if input.contains('\0') {
        return Err(RenameError::InvalidName);
    }

    let current_name = current.file_name().ok_or(RenameError::InvalidName)?;
    let base = current.parent().unwrap_or_else(|| Path::new("/"));
    // An absolute input replaces the base when joined.
    let requested = base.join(expand_home(input));

    let target = if input.ends_with('/') || requested.is_dir() {
        requested.join(current_name)
    } else {
        requested
    };

    let name = target
        .file_name()
        .ok_or(RenameError::InvalidName)?
        .to_owned();
    let folder = target.parent().unwrap_or_else(|| Path::new("/"));
    let canonical_folder = fs::canonicalize(folder).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
            RenameError::MissingFolder(folder.to_path_buf())
        }
        _ => RenameError::Io(err),
    })?;
    if !canonical_folder.is_dir() {
        return Err(RenameError::MissingFolder(folder.to_path_buf()));
    }

    let planned = canonical_folder.join(name);
    if planned == current {
        Err(RenameError::Unchanged)
    } else {
        Ok(planned)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveKind {
    File,
    Directory,
    Symlink,
}

#[derive(Debug)]
pub struct MovePlan {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub kind: MoveKind,
}

pub struct MoveOutcome {
    pub copied: Option<CopiedFile>,
    pub baseline_failures: Vec<(PathBuf, io::Error)>,
}

impl MovePlan {
    pub fn from_input(path: &Path, input: &str) -> Result<Self, RenameError> {
        Self::build(path, |source| plan(source, input))
    }

    pub fn into_folder(path: &Path, folder: &Path) -> Result<Self, RenameError> {
        let folder = fs::canonicalize(folder).map_err(RenameError::Io)?;
        if !folder.is_dir() {
            return Err(RenameError::MissingFolder(folder));
        }
        Self::build(path, |source| {
            Ok(folder.join(source.file_name().ok_or(RenameError::InvalidName)?))
        })
    }

    fn build(
        path: &Path,
        destination: impl FnOnce(&Path) -> Result<PathBuf, RenameError>,
    ) -> Result<Self, RenameError> {
        let meta = fs::symlink_metadata(path).map_err(RenameError::Io)?;
        let (source, kind) = if meta.file_type().is_symlink() {
            let name = path.file_name().ok_or(RenameError::InvalidName)?;
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            (
                fs::canonicalize(parent)
                    .map_err(RenameError::Io)?
                    .join(name),
                MoveKind::Symlink,
            )
        } else {
            let kind = if meta.is_dir() {
                MoveKind::Directory
            } else {
                MoveKind::File
            };
            (fs::canonicalize(path).map_err(RenameError::Io)?, kind)
        };
        let destination = destination(&source)?;
        if source == destination {
            return Err(RenameError::Unchanged);
        }
        if kind == MoveKind::Directory && destination.starts_with(&source) {
            return Err(RenameError::IntoSelf);
        }
        Ok(Self {
            source,
            destination,
            kind,
        })
    }

    /// Move the live entry exclusively, then attempt its baseline separately.
    pub fn execute(&self, store: &SnapshotStore) -> Result<MoveOutcome, RenameError> {
        let copied = match self.kind {
            MoveKind::File => fsutil::move_file(&self.source, &self.destination),
            MoveKind::Directory | MoveKind::Symlink => {
                fsutil::rename_noreplace(&self.source, &self.destination).map(|()| None)
            }
        }
        .map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                RenameError::TargetExists(self.destination.clone())
            } else {
                RenameError::Io(err)
            }
        })?;
        let baseline_failures = match self.kind {
            MoveKind::File => store
                .move_baseline(&self.source, &self.destination)
                .err()
                .map(|err| (self.source.clone(), err))
                .into_iter()
                .collect(),
            MoveKind::Directory => {
                store
                    .move_baselines_under(&self.source, &self.destination)
                    .1
            }
            MoveKind::Symlink => Vec::new(),
        };
        Ok(MoveOutcome {
            copied,
            baseline_failures,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::document::Document;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn validation_toasts_have_no_trailing_period() {
        assert_eq!(
            RenameError::Empty.to_string(),
            RenameError::InvalidName.to_string()
        );
        assert_eq!(
            RenameError::InvalidName.to_string(),
            "That is not a valid file name or path"
        );
        assert_eq!(
            RenameError::MissingFolder(PathBuf::from("/missing")).to_string(),
            "The folder /missing does not exist"
        );
    }

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "based-rename-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn open(dir: &Path, name: &str, text: &str) -> Document {
        let path = dir.join(name);
        fs::write(&path, text).unwrap();
        Document::open(&path).unwrap()
    }

    fn move_document(
        doc: &mut Document,
        store: &SnapshotStore,
        input: &str,
    ) -> Result<MoveOutcome, RenameError> {
        let plan = MovePlan::from_input(doc.path().unwrap(), input)?;
        let outcome = plan.execute(store)?;
        doc.retarget_path(plan.destination, outcome.copied.as_ref());
        Ok(outcome)
    }

    #[test]
    fn plain_names_rename_in_place() {
        let dir = test_dir();
        let current = dir.join("a.md");
        assert_eq!(plan(&current, " b.md ").unwrap(), dir.join("b.md"));
        assert_eq!(plan(&current, "./b.md").unwrap(), dir.join("b.md"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_input_is_refused() {
        let dir = test_dir();
        let current = dir.join("a.md");
        assert!(matches!(plan(&current, "   "), Err(RenameError::Empty)));
        assert!(matches!(
            plan(&current, "a\0b"),
            Err(RenameError::InvalidName)
        ));
        assert!(matches!(
            plan(&current, "nope/.."),
            Err(RenameError::InvalidName)
        ));
        assert!(matches!(
            plan(&current, "a.md"),
            Err(RenameError::Unchanged)
        ));
        assert!(matches!(plan(&current, "."), Err(RenameError::Unchanged)));
        assert!(matches!(
            plan(&current, "nope/b.md"),
            Err(RenameError::MissingFolder(_))
        ));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn paths_and_folders_move_the_file() {
        let dir = test_dir();
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let current = dir.join("a.md");

        // A folder (with or without a trailing slash) keeps the file name.
        assert_eq!(plan(&current, "sub/").unwrap(), sub.join("a.md"));
        assert_eq!(plan(&current, "sub").unwrap(), sub.join("a.md"));
        // A path with a new name.
        assert_eq!(plan(&current, "sub/b.md").unwrap(), sub.join("b.md"));
        // Absolute and parent-relative paths.
        let absolute = sub.join("c.md");
        assert_eq!(
            plan(&current, absolute.to_str().unwrap()).unwrap(),
            absolute
        );
        let from_sub = sub.join("a.md");
        assert_eq!(plan(&from_sub, "../a.md").unwrap(), dir.join("a.md"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_moves_file_and_baseline() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let mut doc = open(&dir, "a.md", "live\r\n");
        let old = doc.path().unwrap().to_path_buf();
        store.write_for_canonical(&old, "base\r\n").unwrap();

        let outcome = move_document(&mut doc, &store, "b.md").unwrap();
        assert!(outcome.baseline_failures.is_empty());

        let new = dir.join("b.md");
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(&new).unwrap(), "live\r\n");
        assert_eq!(doc.path(), Some(new.as_path()));
        assert_eq!(doc.text(), "live\r\n");
        assert_eq!(
            store.read_for_canonical(&new).unwrap().as_deref(),
            Some("base\r\n")
        );
        assert!(!store.has_for_canonical(&old));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn moving_to_another_folder_carries_the_baseline() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let mut doc = open(&dir, "a.md", "live\n");
        let old = doc.path().unwrap().to_path_buf();
        store.write_for_canonical(&old, "base\n").unwrap();

        let outcome = move_document(&mut doc, &store, "sub/").unwrap();
        assert!(outcome.baseline_failures.is_empty());

        let new = sub.join("a.md");
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(&new).unwrap(), "live\n");
        assert_eq!(doc.path(), Some(new.as_path()));
        assert!(!store.has_for_canonical(&old));
        assert_eq!(
            store.read_for_canonical(&new).unwrap().as_deref(),
            Some("base\n")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_without_a_baseline_succeeds() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let mut doc = open(&dir, "a.md", "live\n");
        let outcome = move_document(&mut doc, &store, "b.md").unwrap();
        assert!(outcome.baseline_failures.is_empty());
        assert!(dir.join("b.md").exists());
        assert!(!store.has_for_canonical(&dir.join("b.md")));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn existing_target_is_refused_and_nothing_changes() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let mut doc = open(&dir, "a.md", "live\n");
        fs::write(dir.join("b.md"), "other\n").unwrap();
        let old = doc.path().unwrap().to_path_buf();
        store.write_for_canonical(&old, "base\n").unwrap();

        let result = move_document(&mut doc, &store, "b.md");
        assert!(matches!(result, Err(RenameError::TargetExists(_))));
        assert_eq!(doc.path(), Some(old.as_path()));
        assert_eq!(fs::read_to_string(dir.join("b.md")).unwrap(), "other\n");
        assert_eq!(fs::read_to_string(&old).unwrap(), "live\n");
        assert!(store.has_for_canonical(&old));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn leftover_baseline_at_the_new_path_is_replaced() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let mut doc = open(&dir, "a.md", "live\n");
        let old = doc.path().unwrap().to_path_buf();
        let new = dir.join("b.md");
        store.write_for_canonical(&old, "fresh\n").unwrap();
        store.write_for_canonical(&new, "stale\n").unwrap();

        let outcome = move_document(&mut doc, &store, "b.md").unwrap();
        assert!(outcome.baseline_failures.is_empty());
        assert_eq!(
            store.read_for_canonical(&new).unwrap().as_deref(),
            Some("fresh\n")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn baseline_failure_keeps_the_live_move_and_the_old_baseline() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let file = dir.join("a.md");
        let destination = dir.join("sub");
        fs::write(&file, "live").unwrap();
        fs::create_dir(&destination).unwrap();
        store.write_for_canonical(&file, "baseline").unwrap();
        store
            .write_for_canonical(&destination, "old file baseline")
            .unwrap();
        let plan = MovePlan::into_folder(&file, &destination).unwrap();
        let outcome = plan.execute(&store).unwrap();
        assert_eq!(outcome.baseline_failures.len(), 1);
        assert_eq!(fs::read_to_string(&plan.destination).unwrap(), "live");
        assert!(!file.exists());
        assert_eq!(
            store.read_for_canonical(&file).unwrap().as_deref(),
            Some("baseline")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn regular_file_cannot_be_used_as_parent_folder() {
        let dir = test_dir();
        let current = dir.join("a.md");
        let blocker = dir.join("blocker.md");
        fs::write(&current, "a\n").unwrap();
        fs::write(&blocker, "b\n").unwrap();
        let err = plan(&current, "blocker.md/new.md").unwrap_err();
        assert!(matches!(err, RenameError::MissingFolder(_)));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn plan_directory_refuses_moving_into_self_or_descendant() {
        let dir = test_dir();
        let folder = dir.join("folder");
        let child = folder.join("child");
        fs::create_dir_all(&child).unwrap();
        let err = MovePlan::from_input(&folder, "folder/child/moved").unwrap_err();
        assert!(matches!(err, RenameError::IntoSelf));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_directory_moves_folder_and_nested_baselines() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let folder = dir.join("alpha");
        let sub = folder.join("nested");
        fs::create_dir_all(&sub).unwrap();
        let file = sub.join("note.md");
        fs::write(&file, "live\n").unwrap();
        let old_file = file.canonicalize().unwrap();
        store.write_for_canonical(&old_file, "base\n").unwrap();

        let plan = MovePlan::from_input(&folder, "beta").unwrap();
        let outcome = plan.execute(&store).unwrap();
        let new_dir = plan.destination;
        assert_eq!(new_dir, dir.join("beta"));
        assert!(outcome.baseline_failures.is_empty());
        assert!(!folder.exists());
        assert!(!store.has_for_canonical(&old_file));
        assert_eq!(
            store
                .read_for_canonical(&new_dir.join("nested/note.md"))
                .unwrap()
                .as_deref(),
            Some("base\n")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_file_path_moves_unopened_file_and_baseline() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let file = dir.join("one.md");
        fs::write(&file, "hello\n").unwrap();
        let old = file.canonicalize().unwrap();
        store.write_for_canonical(&old, "base\n").unwrap();

        let plan = MovePlan::from_input(&file, "two.md").unwrap();
        let outcome = plan.execute(&store).unwrap();
        let new_path = plan.destination;
        assert_eq!(new_path, dir.join("two.md"));
        assert!(outcome.baseline_failures.is_empty());
        assert!(!store.has_for_canonical(&old));
        assert_eq!(
            store.read_for_canonical(&new_path).unwrap().as_deref(),
            Some("base\n")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_rename_moves_link_without_touching_target_baseline() {
        use std::os::unix::fs::symlink;

        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let target = dir.join("real.md");
        fs::write(&target, "real\n").unwrap();
        let canon_target = target.canonicalize().unwrap();
        store.write_for_canonical(&canon_target, "base\n").unwrap();

        let link = dir.join("link.md");
        symlink(&target, &link).unwrap();

        let plan = MovePlan::from_input(&link, "link2.md").unwrap();
        let outcome = plan.execute(&store).unwrap();
        let renamed = plan.destination;
        assert_eq!(renamed, dir.join("link2.md"));
        assert!(outcome.baseline_failures.is_empty());
        assert!(
            fs::symlink_metadata(&renamed)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(store.has_for_canonical(&canon_target));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn entries_created_after_planning_are_never_replaced() {
        let dir = test_dir();
        let store = SnapshotStore::at(dir.join("store"));
        let source = dir.join("source");
        let destination = dir.join("destination");
        fs::create_dir(&source).unwrap();
        let plan = MovePlan::from_input(&source, "destination").unwrap();
        fs::create_dir(&destination).unwrap();
        assert!(matches!(
            plan.execute(&store),
            Err(RenameError::TargetExists(_))
        ));
        assert!(source.is_dir());

        let link = dir.join("link");
        std::os::unix::fs::symlink(&source, &link).unwrap();
        let plan = MovePlan::from_input(&link, "late").unwrap();
        fs::write(&plan.destination, "keep this").unwrap();
        assert!(matches!(
            plan.execute(&store),
            Err(RenameError::TargetExists(_))
        ));
        assert_eq!(fs::read_link(link).unwrap(), source);
        assert_eq!(fs::read_to_string(plan.destination).unwrap(), "keep this");
        let _ = fs::remove_dir_all(dir);
    }
}
