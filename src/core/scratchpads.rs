//! Fixed slots for persistent, app-owned notes.

mod journal;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::MAX_OPEN_BYTES;
use super::document::ensure_save_size;
use super::fsutil::{self, ReadError};
use journal::{Edit, State};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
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
            Self::Red => "Red Tab",
            Self::Amber => "Amber Tab",
            Self::Green => "Green Tab",
            Self::Blue => "Blue Tab",
            Self::Violet => "Violet Tab",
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

    pub fn load(self, root: &Path) -> Result<Option<String>, ReadError> {
        let directory = match fsutil::open_directory(root) {
            Ok(directory) => directory,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(ReadError::Io(err)),
        };
        directory.lock_shared().map_err(ReadError::Io)?;
        self.read_stored(root).map(|(text, _)| text)
    }

    fn journal_path(self, root: &Path) -> PathBuf {
        self.path(root).with_extension("journal")
    }

    fn read_stored(self, root: &Path) -> Result<(Option<String>, State), ReadError> {
        let mut text = self.read_checkpoint(root)?;
        let Some(bytes) = journal::read(&self.journal_path(root)).map_err(ReadError::Io)? else {
            return Ok((text, State::Absent));
        };
        let checkpoint = text.as_mut().ok_or_else(|| {
            ReadError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "The scratchpad journal is missing its checkpoint.",
            ))
        })?;
        let state = journal::replay(&bytes, checkpoint).map_err(ReadError::Io)?;
        Ok((text, state))
    }

    /// Only an absent checkpoint starts out empty. A symlink or non-regular
    /// file is a storage error.
    fn read_checkpoint(self, root: &Path) -> Result<Option<String>, ReadError> {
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
        self.save_inner(root, previous, text)
            .map_err(|err| err.to_string())
    }

    fn save_inner(self, root: &Path, previous: &str, text: &str) -> io::Result<()> {
        ensure_save_size(text)?;
        if text.as_bytes().contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                ReadError::NulByte,
            ));
        }
        let directory = fsutil::create_private_directory(root)?;
        // Serialize checkpoint replacement and journal appends across app instances.
        directory.lock()?;
        let (on_disk, state) = self.read_stored(root).map_err(|err| {
            io::Error::other(format!(
                "{err} Use Save a Copy… to keep your edits in a separate file."
            ))
        })?;
        let journal_path = self.journal_path(root);
        if let Some(saved) = on_disk {
            if saved == text {
                // An earlier write may have reached the file before its sync
                // failed. Retry the sync without recording the same edit twice.
                if saved != previous {
                    if state == State::Absent {
                        fs::File::open(self.path(root))?.sync_all()?;
                    } else {
                        journal::sync(&journal_path)?;
                    }
                    directory.sync_all()?;
                }
                return Ok(());
            }
            if saved != previous {
                return Err(io::Error::other(
                    "The scratchpad changed on disk. Use Save a Copy… to keep your edits in a separate file.",
                ));
            }
            if Self::write_edit(root, &journal_path, &directory, &state, previous, text)? {
                return Ok(());
            }
            self.write_checkpoint(root, &journal_path, &directory, state, text, true)
        } else {
            self.write_checkpoint(root, &journal_path, &directory, state, text, false)
        }
    }

    fn write_edit(
        root: &Path,
        path: &Path,
        directory: &fs::File,
        state: &State,
        previous: &str,
        text: &str,
    ) -> io::Result<bool> {
        let edit = Edit::between(previous, text);
        let (append_at, overhead, edits) = match state {
            State::Active {
                append_at, edits, ..
            } => (*append_at, 0, *edits),
            _ => (journal::HEADER_SIZE, journal::HEADER_SIZE, 0),
        };
        if edit.frame_size() + overhead >= text.len()
            || append_at + edit.frame_size() > journal::MAX_JOURNAL_BYTES
            || edits >= journal::MAX_EDITS
        {
            return Ok(false);
        }
        let frame = edit.frame();
        match state {
            State::Active { .. } => journal::append(path, append_at, &frame)?,
            State::Absent | State::Compacted => {
                if *state == State::Compacted {
                    directory.sync_all()?;
                }
                let bytes = journal::start(journal::hash(previous.as_bytes()), &frame);
                fsutil::write_private_bytes(root, path, &bytes, *state == State::Compacted)?;
                directory.sync_all()?;
            }
        }
        Ok(true)
    }

    fn write_checkpoint(
        self,
        root: &Path,
        journal_path: &Path,
        directory: &fs::File,
        state: State,
        text: &str,
        overwrite: bool,
    ) -> io::Result<()> {
        match state {
            State::Active {
                base, append_at, ..
            } => {
                let target = journal::hash(text.as_bytes());
                if target == base {
                    // The checkpoint already holds the desired bytes. Removing
                    // the journal is the only operation needed to publish them.
                    fs::remove_file(journal_path)?;
                    return directory.sync_all();
                }
                // Before replacing the checkpoint, durably record its new
                // hash. The old text still replays if the rename never lands.
                journal::append(journal_path, append_at, &journal::checkpoint_frame(target))?;
            }
            State::Compacted => {
                directory.sync_all()?;
                fs::remove_file(journal_path)?;
                directory.sync_all()?;
            }
            State::Absent => {}
        }
        fsutil::write_private(root, &self.path(root), text, overwrite)?;
        directory.sync_all()?;
        if matches!(state, State::Active { .. }) {
            // A resurrected journal after a crash is harmless: the checkpoint
            // matches its final marker. Cleanup must never precede the sync.
            let _ = fs::remove_file(journal_path).and_then(|()| directory.sync_all());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_dir() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "based-scratchpad-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn small_unicode_edit_to_a_large_pad_writes_only_a_private_journal() {
        let root = test_dir();
        let pad = Scratchpad::Blue;
        let base = format!("{}é{}", "a".repeat(512 * 1024), "z".repeat(512 * 1024));
        let edited = base.replacen('é', "ê", 1);
        let edited_again = format!("{edited}\r\n🦀");
        pad.save(&root, "", &base).unwrap();
        pad.save(&root, &base, &edited).unwrap();
        let checkpoint = pad.path(&root);
        let journal = pad.journal_path(&root);
        let first_len = journal.metadata().unwrap().len();
        assert_eq!(first_len, 91);
        assert_eq!(
            journal.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        pad.save(&root, &edited, &edited_again).unwrap();
        assert_eq!(journal.metadata().unwrap().len() - first_len, 55);
        assert_eq!(fs::read_to_string(checkpoint).unwrap(), base);
        assert_eq!(
            pad.load(&root).unwrap().as_deref(),
            Some(edited_again.as_str())
        );
        let unchanged_journal = fs::read(&journal).unwrap();
        pad.save(&root, &edited_again, &edited_again).unwrap();
        assert_eq!(fs::read(&journal).unwrap(), unchanged_journal);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn torn_tail_is_ignored_and_replaced_on_the_next_append() {
        let root = test_dir();
        let pad = Scratchpad::Amber;
        let base = "a".repeat(4096);
        let saved = format!("{base}b");
        let next = format!("{saved}c");
        pad.save(&root, "", &base).unwrap();
        pad.save(&root, &base, &saved).unwrap();
        let path = pad.journal_path(&root);
        let frame = Edit::between(&saved, &next).frame();
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&frame[..frame.len() - 1])
            .unwrap();
        assert_eq!(pad.load(&root).unwrap().as_deref(), Some(saved.as_str()));
        pad.save(&root, &saved, &next).unwrap();
        assert_eq!(pad.load(&root).unwrap().as_deref(), Some(next.as_str()));

        let mut damaged = fs::read(&path).unwrap();
        // A bad checksum in the first record cannot be treated as a torn tail.
        damaged[journal::HEADER_SIZE + frame.len() - 1] ^= 1;
        fs::write(&path, &damaged).unwrap();
        assert!(pad.load(&root).is_err());
        assert!(pad.save(&root, &next, "another edit").is_err());
        assert_eq!(fs::read(&path).unwrap(), damaged);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compaction_recovers_before_and_after_checkpoint_replacement() {
        let root = test_dir();
        let pad = Scratchpad::Green;
        let base = "a".repeat(4096);
        let saved = format!("{base}b");
        let compacted = "x".repeat(4096);
        pad.save(&root, "", &base).unwrap();
        pad.save(&root, &base, &saved).unwrap();
        let path = pad.journal_path(&root);
        let mark = || {
            let State::Active { append_at, .. } = pad.read_stored(&root).unwrap().1 else {
                panic!("expected active journal");
            };
            journal::append(
                &path,
                append_at,
                &journal::checkpoint_frame(journal::hash(compacted.as_bytes())),
            )
            .unwrap();
        };
        mark();
        assert_eq!(pad.load(&root).unwrap().as_deref(), Some(saved.as_str()));
        let later = format!("{saved}c");
        pad.save(&root, &saved, &later).unwrap();
        assert_eq!(pad.load(&root).unwrap().as_deref(), Some(later.as_str()));
        mark();
        fsutil::write_private(&root, &pad.path(&root), &compacted, true).unwrap();
        assert_eq!(
            pad.load(&root).unwrap().as_deref(),
            Some(compacted.as_str())
        );
        let after_compaction = format!("{compacted}d");
        pad.save(&root, &compacted, &after_compaction).unwrap();
        assert_eq!(
            pad.load(&root).unwrap().as_deref(),
            Some(after_compaction.as_str())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn journal_compacts_at_the_size_and_replay_limits() {
        let root = test_dir();
        let pad = Scratchpad::Violet;
        let base = "a".repeat(512 * 1024);
        pad.save(&root, "", &base).unwrap();
        let mut saved = base;
        for letter in ['b', 'c', 'd'] {
            let mut edited = saved.clone();
            edited.extend(std::iter::repeat_n(letter, 100 * 1024));
            pad.save(&root, &saved, &edited).unwrap();
            saved = edited;
        }
        assert!(!pad.journal_path(&root).exists());
        assert_eq!(fs::read_to_string(pad.path(&root)).unwrap(), saved);

        let checkpoint = saved.clone();
        for _ in 0..journal::MAX_EDITS {
            let edited = format!("{saved}é");
            pad.save(&root, &saved, &edited).unwrap();
            saved = edited;
        }
        assert!(pad.journal_path(&root).exists());
        // Compacting to the old checkpoint must not replay the removed edits.
        pad.save(&root, &saved, &checkpoint).unwrap();
        assert!(!pad.journal_path(&root).exists());
        assert_eq!(
            pad.load(&root).unwrap().as_deref(),
            Some(checkpoint.as_str())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn divergent_saves_and_external_checkpoint_changes_are_refused() {
        let root = test_dir();
        let pad = Scratchpad::Red;
        let base = "a".repeat(4096);
        pad.save(&root, "", &base).unwrap();
        let left = format!("{base}b");
        let right = format!("{base}c");
        std::thread::scope(|scope| {
            let first = scope.spawn(|| pad.save(&root, &base, &left));
            let second = scope.spawn(|| pad.save(&root, &base, &right));
            assert_ne!(
                first.join().unwrap().is_ok(),
                second.join().unwrap().is_ok()
            );
        });
        let saved = pad.load(&root).unwrap().unwrap();
        assert!(saved == left || saved == right);
        fs::write(pad.path(&root), "external edit").unwrap();
        assert!(pad.load(&root).is_err());
        let journal = fs::read(pad.journal_path(&root)).unwrap();
        assert!(pad.save(&root, &saved, "my new edit").is_err());
        assert_eq!(
            fs::read_to_string(pad.path(&root)).unwrap(),
            "external edit"
        );
        assert_eq!(fs::read(pad.journal_path(&root)).unwrap(), journal);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn truncated_tail_recovers_while_corrupt_complete_tail_is_preserved() {
        let root = test_dir();
        let pad = Scratchpad::Green;
        let base = "a".repeat(4096);
        let first_edit = format!("{base}1");
        let second_edit = format!("{first_edit}2");
        pad.save(&root, "", &base).unwrap();
        pad.save(&root, &base, &first_edit).unwrap();
        let after_first = fs::read(pad.journal_path(&root)).unwrap();
        pad.save(&root, &first_edit, &second_edit).unwrap();
        let full_journal = fs::read(pad.journal_path(&root)).unwrap();

        // A genuinely truncated final frame recovers to the last complete edit.
        let truncated = &full_journal[..full_journal.len() - 1];
        assert!(truncated.len() > after_first.len());
        fs::write(pad.journal_path(&root), truncated).unwrap();
        assert_eq!(
            pad.load(&root).unwrap().as_deref(),
            Some(first_edit.as_str())
        );

        // A complete-length final frame with a bad checksum fails and stays intact.
        let mut damaged = full_journal.clone();
        *damaged.last_mut().unwrap() ^= 0xff;
        fs::write(pad.journal_path(&root), &damaged).unwrap();
        assert!(pad.load(&root).is_err());
        assert!(pad.save(&root, &first_edit, "new text").is_err());
        assert_eq!(fs::read(pad.journal_path(&root)).unwrap(), damaged);
        fs::remove_dir_all(root).unwrap();
    }
}
