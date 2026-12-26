//! Command-line argument resolution and validation.
//!
//! Pure, GTK-free helpers shared by `main.rs` (command-line dispatch) and
//! `ui::window` (defensive compare-pair classification).

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::core::recent_comparisons::CompareKind;

/// A validated, canonicalized pair of files or folders to compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparePair {
    pub kind: CompareKind,
    pub left: PathBuf,
    pub right: PathBuf,
}

/// The parsed action requested by a CLI invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliAction {
    /// No paths and no `--compare`: present or create the main window.
    Activate,
    /// Positional paths resolved against the invoking process's cwd.
    OpenPaths(Vec<PathBuf>),
    /// Validated `--compare <A> <B>` pair.
    Compare(ComparePair),
}

/// The full parsed CLI command, including whether the caller requested `--wait`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliCommand {
    pub action: CliAction,
    pub wait: bool,
}

/// Errors reported on CLI validation or compare-pair classification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliError {
    CompareArgCount,
    WaitWithoutTarget,
    EmptyPath,
    MissingCwd(PathBuf),
    CannotOpen { path: PathBuf, reason: String },
    MixedKinds,
    UnsupportedKind(PathBuf),
    SameTarget(CompareKind),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CompareArgCount => {
                write!(
                    f,
                    "--compare requires exactly two paths\nUsage: based --compare <A> <B>"
                )
            }
            Self::WaitWithoutTarget => {
                write!(f, "--wait requires at least one file or --compare <A> <B>")
            }
            Self::EmptyPath => write!(f, "path argument cannot be empty"),
            Self::MissingCwd(path) => write!(
                f,
                "cannot resolve relative path '{}': working directory is unavailable",
                path.display()
            ),
            Self::CannotOpen { path, reason } => {
                write!(f, "cannot open '{}': {reason}", path.display())
            }
            Self::MixedKinds => {
                write!(f, "both paths must be files or both must be folders")
            }
            Self::UnsupportedKind(path) => {
                write!(
                    f,
                    "'{}' is neither a regular file nor a folder",
                    path.display()
                )
            }
            Self::SameTarget(CompareKind::File) => {
                write!(f, "cannot compare a file with itself")
            }
            Self::SameTarget(CompareKind::Folder) => {
                write!(f, "cannot compare a folder with itself")
            }
        }
    }
}

/// Resolve a single CLI path argument against `cwd` when relative.
pub fn resolve_cli_path(arg: &OsStr, cwd: Option<&Path>) -> Result<PathBuf, CliError> {
    if arg.is_empty() {
        return Err(CliError::EmptyPath);
    }
    let path = Path::new(arg);
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else if let Some(dir) = cwd {
        Ok(dir.join(path))
    } else {
        Err(CliError::MissingCwd(path.to_path_buf()))
    }
}

/// Canonicalize and validate a pair of paths for comparison: both must exist,
/// both must be regular files or both must be folders, and they must not
/// resolve to the same canonical path.
pub fn classify_compare_pair(left: &Path, right: &Path) -> Result<ComparePair, CliError> {
    let left_canon = fs::canonicalize(left).map_err(|err| CliError::CannotOpen {
        path: left.to_path_buf(),
        reason: err.to_string(),
    })?;
    let right_canon = fs::canonicalize(right).map_err(|err| CliError::CannotOpen {
        path: right.to_path_buf(),
        reason: err.to_string(),
    })?;
    let left_meta = fs::metadata(&left_canon).map_err(|err| CliError::CannotOpen {
        path: left.to_path_buf(),
        reason: err.to_string(),
    })?;
    let right_meta = fs::metadata(&right_canon).map_err(|err| CliError::CannotOpen {
        path: right.to_path_buf(),
        reason: err.to_string(),
    })?;

    let left_kind = if left_meta.is_dir() {
        CompareKind::Folder
    } else if left_meta.is_file() {
        CompareKind::File
    } else {
        return Err(CliError::UnsupportedKind(left.to_path_buf()));
    };
    let right_kind = if right_meta.is_dir() {
        CompareKind::Folder
    } else if right_meta.is_file() {
        CompareKind::File
    } else {
        return Err(CliError::UnsupportedKind(right.to_path_buf()));
    };

    if left_kind != right_kind {
        return Err(CliError::MixedKinds);
    }
    if left_canon == right_canon {
        return Err(CliError::SameTarget(left_kind));
    }

    Ok(ComparePair {
        kind: left_kind,
        left: left_canon,
        right: right_canon,
    })
}

/// Strip a single GLib-preserved `--` end-of-options separator.
///
/// `GOptionContext` removes `--` automatically unless a later argument begins
/// with `-`, in which case it leaves `--` in `command_line.arguments()`.
fn strip_option_terminator(positional: &[OsString]) -> Vec<&OsStr> {
    let mut skipped_terminator = false;
    let mut out = Vec::with_capacity(positional.len());
    for (idx, arg) in positional.iter().enumerate() {
        if !skipped_terminator
            && arg == "--"
            && positional[idx + 1..]
                .iter()
                .any(|next| next.as_encoded_bytes().starts_with(b"-"))
        {
            skipped_terminator = true;
            continue;
        }
        out.push(arg.as_os_str());
    }
    out
}

/// Parse `command_line.arguments()` (including `argv[0]`), resolving relative
/// paths against `cwd` and validating `--compare` and `--wait` invocations.
pub fn parse_command_line(
    args: &[OsString],
    cwd: Option<&Path>,
    compare: bool,
    wait: bool,
) -> Result<CliCommand, CliError> {
    let positional = strip_option_terminator(args.get(1..).unwrap_or(&[]));
    if compare {
        if positional.len() != 2 {
            return Err(CliError::CompareArgCount);
        }
        let left = resolve_cli_path(positional[0], cwd)?;
        let right = resolve_cli_path(positional[1], cwd)?;
        return Ok(CliCommand {
            action: CliAction::Compare(classify_compare_pair(&left, &right)?),
            wait,
        });
    }

    if positional.is_empty() {
        if wait {
            return Err(CliError::WaitWithoutTarget);
        }
        return Ok(CliCommand {
            action: CliAction::Activate,
            wait: false,
        });
    }

    let mut paths = Vec::with_capacity(positional.len());
    for arg in positional {
        paths.push(resolve_cli_path(arg, cwd)?);
    }
    if wait && paths.iter().all(|path| path.is_dir()) {
        return Err(CliError::WaitWithoutTarget);
    }
    Ok(CliCommand {
        action: CliAction::OpenPaths(paths),
        wait,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "based-cli-{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn os(s: &str) -> OsString {
        OsString::from(s)
    }

    fn ok(action: CliAction) -> Result<CliCommand, CliError> {
        Ok(CliCommand {
            action,
            wait: false,
        })
    }

    #[test]
    fn no_args_activates_window() {
        let res = parse_command_line(&[os("based")], None, false, false);
        assert_eq!(res, ok(CliAction::Activate));
    }

    #[test]
    fn positional_paths_resolve_relative_against_cwd() {
        let cwd = Path::new("/tmp/caller-dir");
        let res = parse_command_line(
            &[os("based"), os("notes.md"), os("/abs/file.txt")],
            Some(cwd),
            false,
            false,
        );
        assert_eq!(
            res,
            ok(CliAction::OpenPaths(vec![
                PathBuf::from("/tmp/caller-dir/notes.md"),
                PathBuf::from("/abs/file.txt"),
            ]))
        );
    }

    #[test]
    fn positional_relative_path_without_cwd_fails() {
        let res = parse_command_line(&[os("based"), os("notes.md")], None, false, false);
        assert_eq!(res, Err(CliError::MissingCwd(PathBuf::from("notes.md"))));
    }

    #[test]
    fn positional_absolute_path_without_cwd_succeeds() {
        let res = parse_command_line(&[os("based"), os("/abs/file.txt")], None, false, false);
        assert_eq!(
            res,
            ok(CliAction::OpenPaths(vec![PathBuf::from("/abs/file.txt")]))
        );
    }

    #[test]
    fn empty_path_argument_is_rejected() {
        assert_eq!(
            parse_command_line(
                &[os("based"), os("")],
                Some(Path::new("/tmp")),
                false,
                false
            ),
            Err(CliError::EmptyPath)
        );
        assert_eq!(
            parse_command_line(
                &[os("based"), os(""), os("/tmp")],
                Some(Path::new("/tmp")),
                true,
                false,
            ),
            Err(CliError::EmptyPath)
        );
    }

    #[test]
    fn compare_requires_exactly_two_paths() {
        let cwd = Some(Path::new("/tmp"));
        assert_eq!(
            parse_command_line(&[os("based")], cwd, true, false),
            Err(CliError::CompareArgCount)
        );
        assert_eq!(
            parse_command_line(&[os("based"), os("a")], cwd, true, false),
            Err(CliError::CompareArgCount)
        );
        assert_eq!(
            parse_command_line(&[os("based"), os("a"), os("b"), os("c")], cwd, true, false),
            Err(CliError::CompareArgCount)
        );
    }

    #[test]
    fn wait_requires_file_or_compare_target() {
        let dir = temp_dir("wait");
        let sub = dir.join("sub");
        let file = dir.join("note.txt");
        let file2 = dir.join("note2.txt");
        fs::create_dir(&sub).unwrap();
        fs::write(&file, "hello").unwrap();
        fs::write(&file2, "world").unwrap();

        // --wait with no args is rejected.
        assert_eq!(
            parse_command_line(&[os("based")], Some(&dir), false, true),
            Err(CliError::WaitWithoutTarget)
        );

        // --wait with only directory positional argument(s) is rejected.
        assert_eq!(
            parse_command_line(&[os("based"), os("sub")], Some(&dir), false, true),
            Err(CliError::WaitWithoutTarget)
        );

        // --wait with a file (alone or alongside a folder) succeeds.
        assert_eq!(
            parse_command_line(
                &[os("based"), os("sub"), os("note.txt")],
                Some(&dir),
                false,
                true
            ),
            Ok(CliCommand {
                action: CliAction::OpenPaths(vec![sub.clone(), file.clone()]),
                wait: true,
            })
        );

        // --wait with --compare (files or folders) succeeds.
        assert_eq!(
            parse_command_line(
                &[os("based"), os("note.txt"), os("note2.txt")],
                Some(&dir),
                true,
                true,
            ),
            Ok(CliCommand {
                action: CliAction::Compare(ComparePair {
                    kind: CompareKind::File,
                    left: file.canonicalize().unwrap(),
                    right: file2.canonicalize().unwrap(),
                }),
                wait: true,
            })
        );
        assert_eq!(
            parse_command_line(&[os("based"), os("."), os("sub")], Some(&dir), true, true),
            Ok(CliCommand {
                action: CliAction::Compare(ComparePair {
                    kind: CompareKind::Folder,
                    left: dir.canonicalize().unwrap(),
                    right: sub.canonicalize().unwrap(),
                }),
                wait: true,
            })
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compare_classifies_files_folders_mixed_missing_and_self() {
        let dir = temp_dir("classify");
        let file_a = dir.join("a.txt");
        let file_b = dir.join("b.txt");
        let link_a = dir.join("link_a.txt");
        let broken = dir.join("broken.txt");
        let dir_a = dir.join("dir_a");
        let dir_b = dir.join("dir_b");
        let link_dir_a = dir.join("link_dir_a");
        fs::write(&file_a, "a").unwrap();
        fs::write(&file_b, "b").unwrap();
        fs::create_dir(&dir_a).unwrap();
        fs::create_dir(&dir_b).unwrap();
        symlink(&file_a, &link_a).unwrap();
        symlink(&dir_a, &link_dir_a).unwrap();
        symlink(dir.join("missing.txt"), &broken).unwrap();

        let file_a_canon = file_a.canonicalize().unwrap();
        let file_b_canon = file_b.canonicalize().unwrap();
        let dir_a_canon = dir_a.canonicalize().unwrap();
        let dir_b_canon = dir_b.canonicalize().unwrap();

        // Relative two files resolved against caller cwd.
        assert_eq!(
            parse_command_line(
                &[os("based"), os("a.txt"), os("b.txt")],
                Some(&dir),
                true,
                false,
            ),
            ok(CliAction::Compare(ComparePair {
                kind: CompareKind::File,
                left: file_a_canon.clone(),
                right: file_b_canon.clone(),
            }))
        );

        // Relative two folders resolved against caller cwd.
        assert_eq!(
            parse_command_line(
                &[os("based"), os("dir_a"), os("dir_b")],
                Some(&dir),
                true,
                false,
            ),
            ok(CliAction::Compare(ComparePair {
                kind: CompareKind::Folder,
                left: dir_a_canon.clone(),
                right: dir_b_canon.clone(),
            }))
        );

        // Mixed file and folder (both orders).
        assert_eq!(
            parse_command_line(
                &[os("based"), os("a.txt"), os("dir_b")],
                Some(&dir),
                true,
                false,
            ),
            Err(CliError::MixedKinds)
        );
        assert_eq!(
            parse_command_line(
                &[os("based"), os("dir_a"), os("b.txt")],
                Some(&dir),
                true,
                false,
            ),
            Err(CliError::MixedKinds)
        );

        // Identical file directly or via symlink.
        assert_eq!(
            parse_command_line(
                &[os("based"), os("a.txt"), os("a.txt")],
                Some(&dir),
                true,
                false,
            ),
            Err(CliError::SameTarget(CompareKind::File))
        );
        assert_eq!(
            parse_command_line(
                &[os("based"), os("a.txt"), os("link_a.txt")],
                Some(&dir),
                true,
                false,
            ),
            Err(CliError::SameTarget(CompareKind::File))
        );

        // Identical folder directly or via symlink.
        assert_eq!(
            parse_command_line(
                &[os("based"), os("dir_a"), os("dir_a")],
                Some(&dir),
                true,
                false,
            ),
            Err(CliError::SameTarget(CompareKind::Folder))
        );
        assert_eq!(
            parse_command_line(
                &[os("based"), os("dir_a"), os("link_dir_a")],
                Some(&dir),
                true,
                false,
            ),
            Err(CliError::SameTarget(CompareKind::Folder))
        );

        // Missing path and broken symlink.
        assert!(matches!(
            parse_command_line(
                &[os("based"), os("no_such.txt"), os("b.txt")],
                Some(&dir),
                true,
                false,
            ),
            Err(CliError::CannotOpen { .. })
        ));
        assert!(matches!(
            parse_command_line(
                &[os("based"), os("broken.txt"), os("b.txt")],
                Some(&dir),
                true,
                false,
            ),
            Err(CliError::CannotOpen { .. })
        ));

        // Special file (device node /dev/null) is neither a regular file nor a folder.
        assert!(matches!(
            classify_compare_pair(Path::new("/dev/null"), &file_b),
            Err(CliError::UnsupportedKind(_))
        ));
        assert!(matches!(
            classify_compare_pair(Path::new("/dev/null"), Path::new("/dev/null")),
            Err(CliError::UnsupportedKind(_))
        ));

        // Relative compare path without cwd fails cleanly.
        assert_eq!(
            parse_command_line(&[os("based"), os("a.txt"), os("b.txt")], None, true, false),
            Err(CliError::MissingCwd(PathBuf::from("a.txt")))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn glib_preserved_option_terminator_is_stripped_once() {
        let dir = temp_dir("dash");
        let dash_a = dir.join("-a.txt");
        let dash_b = dir.join("-b.txt");
        let lit_dd = dir.join("--");
        fs::write(&dash_a, "a").unwrap();
        fs::write(&dash_b, "b").unwrap();
        fs::write(&lit_dd, "dd").unwrap();

        assert_eq!(
            parse_command_line(
                &[os("based"), os("--"), os("-a.txt")],
                Some(&dir),
                false,
                false,
            ),
            ok(CliAction::OpenPaths(vec![dash_a.clone()]))
        );
        assert_eq!(
            parse_command_line(&[os("based"), os("--"), os("--")], Some(&dir), false, false,),
            ok(CliAction::OpenPaths(vec![lit_dd.clone()]))
        );
        assert_eq!(
            parse_command_line(
                &[os("based"), os("--"), os("-a.txt"), os("-b.txt")],
                Some(&dir),
                true,
                false,
            ),
            ok(CliAction::Compare(ComparePair {
                kind: CompareKind::File,
                left: dash_a.canonicalize().unwrap(),
                right: dash_b.canonicalize().unwrap(),
            }))
        );
        assert_eq!(
            parse_command_line(
                &[os("based"), os("--"), os("--"), os("-b.txt")],
                Some(&dir),
                true,
                false,
            ),
            ok(CliAction::Compare(ComparePair {
                kind: CompareKind::File,
                left: lit_dd.canonicalize().unwrap(),
                right: dash_b.canonicalize().unwrap(),
            }))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_utf8_paths_are_preserved() {
        let dir = temp_dir("non-utf8");
        let name_a = OsStr::from_bytes(b"file-\xff-a.txt");
        let name_b = OsStr::from_bytes(b"file-\xfe-b.txt");
        let path_a = dir.join(name_a);
        let path_b = dir.join(name_b);
        fs::write(&path_a, "a").unwrap();
        fs::write(&path_b, "b").unwrap();

        let open = parse_command_line(
            &[os("based"), name_a.to_os_string()],
            Some(&dir),
            false,
            false,
        );
        assert_eq!(open, ok(CliAction::OpenPaths(vec![path_a.clone()])));

        let cmp = parse_command_line(
            &[os("based"), name_a.to_os_string(), name_b.to_os_string()],
            Some(&dir),
            true,
            false,
        );
        assert_eq!(
            cmp,
            ok(CliAction::Compare(ComparePair {
                kind: CompareKind::File,
                left: path_a.canonicalize().unwrap(),
                right: path_b.canonicalize().unwrap(),
            }))
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
