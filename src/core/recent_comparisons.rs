//! Recently opened file and folder comparisons with bounded storage and lazy pruning.
//!
//! The state is app-written plain text under `$XDG_DATA_HOME/based/recent-comparisons`:
//! one tab-separated record per line (`file\t<left>\t<right>` or
//! `folder\t<left>\t<right>`), newest first. Nothing is read or stat-ed at
//! startup; the list is loaded when a comparison is recorded or when the
//! Compare dialog is opened. Missing or wrong-kind entries are dropped then.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::baseline_store::{LivePathState, live_path_state};
use super::fsutil::{atomic_write_if_changed, data_home, read_utf8_limited};

/// More entries per [`CompareKind`] are never remembered or shown (10 total max).
pub const MAX_RECENT_COMPARISONS_PER_KIND: usize = 5;

/// The state file is a short list; refuse to read an unexpectedly large file.
const MAX_STATE_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompareKind {
    File,
    Folder,
}

impl CompareKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "file" => Some(Self::File),
            "folder" => Some(Self::Folder),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentComparison {
    pub kind: CompareKind,
    pub left: PathBuf,
    pub right: PathBuf,
}

impl RecentComparison {
    pub fn matches_unordered(&self, kind: CompareKind, a: &Path, b: &Path) -> bool {
        self.kind == kind
            && ((self.left == a && self.right == b) || (self.left == b && self.right == a))
    }
}

#[derive(Clone, Debug)]
pub struct RecentComparisons {
    path: Option<PathBuf>,
}

impl Default for RecentComparisons {
    fn default() -> Self {
        Self::at(Self::default_path())
    }
}

impl RecentComparisons {
    pub fn default_path() -> PathBuf {
        data_home().join("based").join("recent-comparisons")
    }

    pub fn at(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    /// Keep no recent state instead of touching the real file.
    #[cfg(test)]
    pub fn disabled() -> Self {
        Self { path: None }
    }

    /// Put `(kind, left, right)` at the front of the list, removing any earlier
    /// occurrence of the same unordered pair and dropping entries beyond
    /// [`MAX_RECENT_COMPARISONS_PER_KIND`] for each [`CompareKind`]. Paths that
    /// cannot be stored as single UTF-8 tab-separated fields are ignored. Write
    /// failures are silent: the recent list is disposable state.
    pub fn record(&self, kind: CompareKind, left: &Path, right: &Path) {
        let Some(state) = &self.path else {
            return;
        };
        if !rememberable(left) || !rememberable(right) || left == right {
            return;
        }
        let mut entries = self.load();
        entries.retain(|existing| !existing.matches_unordered(kind, left, right));
        entries.insert(
            0,
            RecentComparison {
                kind,
                left: left.to_path_buf(),
                right: right.to_path_buf(),
            },
        );
        cap_per_kind(&mut entries);
        let _ = atomic_write_if_changed(state, &render(&entries), true);
    }

    /// Remove a specific unordered comparison pair from the persisted list.
    pub fn remove(&self, kind: CompareKind, left: &Path, right: &Path) {
        let Some(state) = &self.path else {
            return;
        };
        let mut entries = self.load();
        let before = entries.len();
        entries.retain(|existing| !existing.matches_unordered(kind, left, right));
        if entries.len() == before {
            return;
        }
        if entries.is_empty() {
            let _ = fs::remove_file(state);
        } else {
            let _ = atomic_write_if_changed(state, &render(&entries), true);
        }
    }

    /// The remembered comparisons, newest first, with missing or wrong-kind
    /// entries removed. The state file is rewritten only when pruning changed
    /// the list or normalized its text.
    pub fn pruned_entries(&self) -> Vec<RecentComparison> {
        let Some(state) = &self.path else {
            return Vec::new();
        };
        let text = self.read_text();
        let remembered = parse(&text);
        let mut pruned: Vec<RecentComparison> = Vec::new();
        let mut file_count = 0usize;
        let mut folder_count = 0usize;
        for entry in remembered {
            let count = match entry.kind {
                CompareKind::File => &mut file_count,
                CompareKind::Folder => &mut folder_count,
            };
            if *count >= MAX_RECENT_COMPARISONS_PER_KIND {
                continue;
            }
            if !rememberable(&entry.left)
                || !rememberable(&entry.right)
                || entry.left == entry.right
            {
                continue;
            }
            if pruned
                .iter()
                .any(|seen| seen.matches_unordered(entry.kind, &entry.left, &entry.right))
            {
                continue;
            }
            if !side_present(entry.kind, &entry.left) || !side_present(entry.kind, &entry.right) {
                continue;
            }
            *count += 1;
            pruned.push(entry);
            if file_count >= MAX_RECENT_COMPARISONS_PER_KIND
                && folder_count >= MAX_RECENT_COMPARISONS_PER_KIND
            {
                break;
            }
        }

        if pruned.is_empty() {
            let _ = fs::remove_file(state);
        } else {
            let rendered = render(&pruned);
            if rendered != text {
                let _ = atomic_write_if_changed(state, &rendered, true);
            }
        }
        pruned
    }

    /// Forget every remembered comparison by deleting the state file. A missing
    /// state file is already clear.
    pub fn clear(&self) -> io::Result<()> {
        let Some(state) = &self.path else {
            return Ok(());
        };
        match fs::remove_file(state) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    fn load(&self) -> Vec<RecentComparison> {
        parse(&self.read_text())
    }

    fn read_text(&self) -> String {
        let Some(state) = &self.path else {
            return String::new();
        };
        read_utf8_limited(state, MAX_STATE_BYTES).unwrap_or_default()
    }
}

fn cap_per_kind(entries: &mut Vec<RecentComparison>) {
    let mut file_count = 0usize;
    let mut folder_count = 0usize;
    entries.retain(|entry| {
        let count = match entry.kind {
            CompareKind::File => &mut file_count,
            CompareKind::Folder => &mut folder_count,
        };
        if *count >= MAX_RECENT_COMPARISONS_PER_KIND {
            return false;
        }
        *count += 1;
        true
    });
}

fn rememberable(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|text| !text.is_empty() && !text.contains(['\n', '\r', '\0', '\t']))
}

fn side_present(kind: CompareKind, path: &Path) -> bool {
    match kind {
        CompareKind::File => {
            matches!(
                live_path_state(path),
                LivePathState::Present | LivePathState::Unavailable
            ) && !path.is_dir()
        }
        CompareKind::Folder => match live_path_state(path) {
            LivePathState::Present => path.is_dir(),
            LivePathState::Unavailable => true,
            LivePathState::Orphan => false,
        },
    }
}

fn parse(text: &str) -> Vec<RecentComparison> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let kind = CompareKind::parse(parts.next()?)?;
            let left = PathBuf::from(parts.next()?);
            let right = PathBuf::from(parts.next()?);
            if !rememberable(&left) || !rememberable(&right) || left == right {
                return None;
            }
            Some(RecentComparison { kind, left, right })
        })
        .collect()
}

fn render(entries: &[RecentComparison]) -> String {
    let mut out = String::new();
    for entry in entries {
        if let (Some(left), Some(right)) = (entry.left.to_str(), entry.right.to_str()) {
            out.push_str(entry.kind.as_str());
            out.push('\t');
            out.push_str(left);
            out.push('\t');
            out.push_str(right);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "based-recent-compares-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn record_deduplicates_unordered_pairs_and_caps() {
        let dir = temp_dir("dedup");
        let store = RecentComparisons::at(dir.join("recent-comparisons"));
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        let c = dir.join("c.txt");
        for p in [&a, &b, &c] {
            fs::write(p, "x").unwrap();
        }

        store.record(CompareKind::File, &a, &b);
        store.record(CompareKind::File, &a, &c);
        // Re-recording (b, a) moves it to front with updated order.
        store.record(CompareKind::File, &b, &a);

        let entries = store.pruned_entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].left, b);
        assert_eq!(entries[0].right, a);
        assert_eq!(entries[1].left, a);
        assert_eq!(entries[1].right, c);

        // Cap per kind: recording many files must not evict remembered folders.
        let d1 = dir.join("d1");
        let d2 = dir.join("d2");
        fs::create_dir(&d1).unwrap();
        fs::create_dir(&d2).unwrap();
        store.record(CompareKind::Folder, &d1, &d2);

        for i in 0..8 {
            let p1 = dir.join(format!("f{i}_1.txt"));
            let p2 = dir.join(format!("f{i}_2.txt"));
            fs::write(&p1, "x").unwrap();
            fs::write(&p2, "x").unwrap();
            store.record(CompareKind::File, &p1, &p2);
        }
        let entries = store.pruned_entries();
        let file_entries: Vec<_> = entries
            .iter()
            .filter(|e| e.kind == CompareKind::File)
            .collect();
        let folder_entries: Vec<_> = entries
            .iter()
            .filter(|e| e.kind == CompareKind::Folder)
            .collect();
        assert_eq!(file_entries.len(), MAX_RECENT_COMPARISONS_PER_KIND);
        assert_eq!(folder_entries.len(), 1);
        assert_eq!(folder_entries[0].left, d1);
        assert_eq!(folder_entries[0].right, d2);

        // Recording more than the cap of folders leaves file entries intact.
        for i in 0..7 {
            let da = dir.join(format!("dir{i}_a"));
            let db = dir.join(format!("dir{i}_b"));
            fs::create_dir(&da).unwrap();
            fs::create_dir(&db).unwrap();
            store.record(CompareKind::Folder, &da, &db);
        }
        let entries = store.pruned_entries();
        assert_eq!(
            entries
                .iter()
                .filter(|e| e.kind == CompareKind::File)
                .count(),
            MAX_RECENT_COMPARISONS_PER_KIND
        );
        assert_eq!(
            entries
                .iter()
                .filter(|e| e.kind == CompareKind::Folder)
                .count(),
            MAX_RECENT_COMPARISONS_PER_KIND
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pruned_entries_drop_missing_and_wrong_kind() {
        let dir = temp_dir("prune");
        let store = RecentComparisons::at(dir.join("recent-comparisons"));
        let f1 = dir.join("one.txt");
        let f2 = dir.join("two.txt");
        let d1 = dir.join("d1");
        let d2 = dir.join("d2");
        let gone = dir.join("gone.txt");
        fs::write(&f1, "1").unwrap();
        fs::write(&f2, "2").unwrap();
        fs::create_dir(&d1).unwrap();
        fs::create_dir(&d2).unwrap();

        store.record(CompareKind::File, &f1, &gone);
        store.record(CompareKind::Folder, &f1, &f2);
        store.record(CompareKind::File, &d1, &d2);
        store.record(CompareKind::Folder, &d1, &d2);
        store.record(CompareKind::File, &f1, &f2);

        let entries = store.pruned_entries();
        assert_eq!(
            entries,
            vec![
                RecentComparison {
                    kind: CompareKind::File,
                    left: f1,
                    right: f2,
                },
                RecentComparison {
                    kind: CompareKind::Folder,
                    left: d1,
                    right: d2,
                },
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_and_clear_and_disabled() {
        let dir = temp_dir("remove");
        let state = dir.join("recent-comparisons");
        let store = RecentComparisons::at(state.clone());
        let f1 = dir.join("1.txt");
        let f2 = dir.join("2.txt");
        fs::write(&f1, "1").unwrap();
        fs::write(&f2, "2").unwrap();

        store.record(CompareKind::File, &f1, &f2);
        // Remove works with reversed pair order.
        store.remove(CompareKind::File, &f2, &f1);
        assert!(store.pruned_entries().is_empty());
        assert!(!state.exists());

        store.record(CompareKind::File, &f1, &f2);
        store.clear().unwrap();
        assert!(!state.exists());

        let disabled = RecentComparisons::disabled();
        disabled.record(CompareKind::File, &f1, &f2);
        assert!(disabled.pruned_entries().is_empty());
        disabled.clear().unwrap();

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignores_invalid_paths_and_self_pairs() {
        let dir = temp_dir("invalid");
        let store = RecentComparisons::at(dir.join("recent-comparisons"));
        let a = dir.join("a.txt");
        fs::write(&a, "a").unwrap();

        store.record(CompareKind::File, &a, &a);
        store.record(CompareKind::File, Path::new("relative.txt"), &a);
        store.record(CompareKind::File, Path::new("/tmp/bad\tname"), &a);
        store.record(CompareKind::File, Path::new("/tmp/bad\nname"), &a);
        assert!(store.pruned_entries().is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
