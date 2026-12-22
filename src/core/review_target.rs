//! Policy object separating baseline-store Diff Mode commits from real-file
//! Folder Compare / Compare Files commits.
//!
//! Both review modes reuse `core::session::DiffSession` (left is read-only,
//! right catches up to left one hunk at a time). `ReviewTarget` owns where a
//! Confirm writes, what wording the toolbar shows, and the metadata needed for
//! safe live-file replacement and **Swap Sides**.

use std::io;
use std::path::PathBuf;

use crate::core::MAX_OPEN_BYTES;
use crate::core::baseline_store::BaselineStore;
use crate::core::fsutil::{self, FileVersion, WrittenFile};

/// Toolbar tooltips that depend on whether Confirm writes a baseline or a real
/// right-hand file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReviewToolbarWording {
    pub confirm_tooltip: &'static str,
    pub confirm_all_tooltip: &'static str,
}

impl ReviewToolbarWording {
    pub const BASELINE: Self = Self {
        confirm_tooltip: "Update baseline",
        confirm_all_tooltip: "Sync baseline",
    };

    #[allow(dead_code)]
    pub const FILE_PAIR: Self = Self {
        confirm_tooltip: "Update right file",
        confirm_all_tooltip: "Sync right file",
    };
}

/// Destination policy for a review session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewTarget {
    /// Standard Diff Mode: live document on the left, disposable baseline on
    /// the right. Writes use the private baseline store with no direct-write
    /// fallback.
    Baseline { live_path: PathBuf },
    /// Folder Compare / Compare Files: left file is read-only, right file is
    /// replaced in place using live-file atomic write rules and `FileVersion`
    /// protection.
    #[allow(dead_code)]
    FilePair {
        left: PathBuf,
        right: PathBuf,
        left_version: FileVersion,
        right_version: FileVersion,
        original_right_text: String,
    },
}

impl ReviewTarget {
    #[allow(dead_code)]
    pub fn wording(&self) -> ReviewToolbarWording {
        match self {
            Self::Baseline { .. } => ReviewToolbarWording::BASELINE,
            Self::FilePair { .. } => ReviewToolbarWording::FILE_PAIR,
        }
    }

    /// True when this review commits to a real right-hand file rather than the
    /// baseline store.
    #[allow(dead_code)]
    pub fn is_file_pair(&self) -> bool {
        matches!(self, Self::FilePair { .. })
    }

    /// Write `text` to this target's destination.
    ///
    /// For `Baseline`, delegates to `BaselineStore::write_for_canonical`
    /// (private atomic write, no direct-write fallback) and returns `Ok(None)`.
    ///
    /// For `FilePair`, enforces [`MAX_OPEN_BYTES`] and calls
    /// [`fsutil::atomic_write_expected`]. Passing `expected_override` of
    /// `Some(fresh_or_none)` overrides the stored `right_version` after the
    /// user explicitly confirms **Overwrite** on an external change.
    pub fn commit(
        &self,
        store: &BaselineStore,
        text: &str,
        expected_override: Option<Option<FileVersion>>,
    ) -> io::Result<Option<WrittenFile>> {
        if text.len() as u64 > MAX_OPEN_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("The file exceeds the {MAX_OPEN_BYTES}-byte limit."),
            ));
        }
        match self {
            Self::Baseline { live_path } => {
                store.write_for_canonical(live_path, text)?;
                Ok(None)
            }
            Self::FilePair {
                right,
                right_version,
                ..
            } => {
                let expected = expected_override.unwrap_or(Some(*right_version));
                let written = fsutil::atomic_write_expected(right, text, expected)?;
                Ok(Some(written))
            }
        }
    }

    /// Record the metadata and text from a successful `FilePair` write so a
    /// subsequent partial Confirm is not misread as an external change.
    #[allow(dead_code)]
    pub fn adopt_written(&mut self, written: WrittenFile, written_text: String) {
        if let Self::FilePair {
            right_version,
            original_right_text,
            ..
        } = self
        {
            if let Some(version) = written.version {
                *right_version = version;
            }
            *original_right_text = written_text;
        }
    }

    /// Swap the left and right sides of a `FilePair` target in place, using
    /// the original saved snapshot of the previous left side.
    #[allow(dead_code)]
    pub fn swap_file_pair(&mut self, new_original_right_text: String) {
        if let Self::FilePair {
            left,
            right,
            left_version,
            right_version,
            original_right_text,
        } = self
        {
            std::mem::swap(left, right);
            std::mem::swap(left_version, right_version);
            *original_right_text = new_original_right_text;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::session::DiffSession;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "based-review-target-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn wording_matches_target_kind() {
        let baseline = ReviewTarget::Baseline {
            live_path: PathBuf::from("/tmp/doc.md"),
        };
        assert_eq!(baseline.wording(), ReviewToolbarWording::BASELINE);
        assert_eq!(baseline.wording().confirm_tooltip, "Update baseline");
        assert_eq!(baseline.wording().confirm_all_tooltip, "Sync baseline");
        assert!(!baseline.is_file_pair());

        let dir = temp_dir("wording");
        let left = dir.join("a.txt");
        let right = dir.join("b.txt");
        fs::write(&left, "a").unwrap();
        fs::write(&right, "b").unwrap();
        let (_, _, lv) = fsutil::read_utf8_limited_with_meta(&left, MAX_OPEN_BYTES).unwrap();
        let (rtext, _, rv) = fsutil::read_utf8_limited_with_meta(&right, MAX_OPEN_BYTES).unwrap();
        let pair = ReviewTarget::FilePair {
            left,
            right,
            left_version: lv,
            right_version: rv,
            original_right_text: rtext,
        };
        assert_eq!(pair.wording(), ReviewToolbarWording::FILE_PAIR);
        assert_eq!(pair.wording().confirm_tooltip, "Update right file");
        assert_eq!(pair.wording().confirm_all_tooltip, "Sync right file");
        assert!(pair.is_file_pair());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn baseline_commit_writes_to_store_and_rejects_oversized_text() {
        let dir = temp_dir("baseline");
        let store_dir = dir.join("baselines");
        let live_path = fs::canonicalize(&dir).unwrap().join("note.txt");
        let store = BaselineStore::at(store_dir);
        let target = ReviewTarget::Baseline {
            live_path: live_path.clone(),
        };

        assert!(target.commit(&store, "hello\n", None).unwrap().is_none());
        assert_eq!(
            store.read_for_canonical(&live_path).unwrap().as_deref(),
            Some("hello\n")
        );

        let too_large = "x".repeat(MAX_OPEN_BYTES as usize + 1);
        assert!(target.commit(&store, &too_large, None).is_err());
        assert_eq!(
            store.read_for_canonical(&live_path).unwrap().as_deref(),
            Some("hello\n")
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn file_pair_accept_all_commit_matches_left_and_adopts_new_version() {
        let dir = temp_dir("pair-commit");
        let store = BaselineStore::at(dir.join("baselines"));
        let left = dir.join("left.txt");
        let right = dir.join("right.txt");
        let left_text = "alpha\nbeta\ngamma\n";
        let right_text = "alpha\nBETA\ngamma\n";
        fs::write(&left, left_text).unwrap();
        fs::write(&right, right_text).unwrap();

        let (lt, _, lv) = fsutil::read_utf8_limited_with_meta(&left, MAX_OPEN_BYTES).unwrap();
        let (rt, _, rv) = fsutil::read_utf8_limited_with_meta(&right, MAX_OPEN_BYTES).unwrap();
        let mut target = ReviewTarget::FilePair {
            left: left.clone(),
            right: right.clone(),
            left_version: lv,
            right_version: rv,
            original_right_text: rt.clone(),
        };

        let mut session = DiffSession::new(rt, lt);
        session.accept_all();
        let committed_text = session.baseline().to_owned();
        assert_eq!(committed_text, left_text);

        let written = target
            .commit(&store, &committed_text, None)
            .unwrap()
            .expect("file pair commit returns WrittenFile");
        assert_eq!(fs::read_to_string(&right).unwrap(), left_text);
        target.adopt_written(written, committed_text);

        // A follow-up commit using the adopted version succeeds without false
        // external-change rejection.
        let second = "alpha\nbeta\ngamma\ndelta\n";
        target.commit(&store, second, None).unwrap();
        assert_eq!(fs::read_to_string(&right).unwrap(), second);

        // External modification causes a commit with the stale version to fail,
        // while an explicit override (overwrite confirmation) succeeds.
        fs::write(&right, "external edit\n").unwrap();
        assert!(target.commit(&store, "mine\n", None).is_err());
        assert_eq!(fs::read_to_string(&right).unwrap(), "external edit\n");
        target.commit(&store, "mine\n", Some(None)).unwrap();
        assert_eq!(fs::read_to_string(&right).unwrap(), "mine\n");

        // Swapping flips paths, versions, and saved snapshot.
        let prev_left = left.clone();
        let prev_right = right.clone();
        target.swap_file_pair("new right snapshot".to_string());
        match target {
            ReviewTarget::FilePair {
                left: l,
                right: r,
                original_right_text,
                ..
            } => {
                assert_eq!(l, prev_right);
                assert_eq!(r, prev_left);
                assert_eq!(original_right_text, "new right snapshot");
            }
            _ => panic!("expected FilePair"),
        }

        let _ = fs::remove_dir_all(dir);
    }
}
