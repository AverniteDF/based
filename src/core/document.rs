//! Live document state: path, text and last-known modification time.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::MAX_OPEN_BYTES;
use super::fsutil::{
    FileVersion, ReadError, SaveTarget, atomic_write_expected, file_mtime, file_mtime_and_version,
    read_utf8_limited_with_meta,
};
use super::textstats::{LineEnding, detect_line_ending};

#[derive(Debug, Default)]
pub struct Document {
    path: Option<PathBuf>,
    text: String,
    saved_chars: usize,
    last_mtime: Option<SystemTime>,
    last_version: Option<FileVersion>,
    line_ending: LineEnding,
}

pub enum DiskChange {
    Unchanged,
    Modified(FileVersion),
    Unavailable(io::Error),
}

/// Check `path` against its last known `(last_mtime, last_version, saved_text)`.
///
/// Uses the full file version (device, inode, size, mtime, ctime) as a fast
/// path. When it changes, verifies whether the bytes still match `saved_text`;
/// if identical and stable across a re-stat, returns the observed timestamp and
/// version so the caller can adopt them silently.
pub fn check_disk_change(
    path: &Path,
    last_mtime: Option<SystemTime>,
    last_version: Option<FileVersion>,
    saved_text: &str,
) -> (DiskChange, Option<(SystemTime, FileVersion)>) {
    let (_time, version) = match file_mtime_and_version(path) {
        Ok((time, version)) if Some(time) == last_mtime && Some(version) == last_version => {
            return (DiskChange::Unchanged, None);
        }
        Ok(meta) => meta,
        Err(err) => return (DiskChange::Unavailable(err), None),
    };
    // A file larger than the saved text cannot be identical.
    match read_utf8_limited_with_meta(path, saved_text.len() as u64) {
        Ok((text, observed_time, observed_version)) if text == saved_text => {
            match file_mtime_and_version(path) {
                Ok((current_time, current_version))
                    if current_time == observed_time && current_version == observed_version =>
                {
                    (
                        DiskChange::Unchanged,
                        Some((observed_time, observed_version)),
                    )
                }
                Ok((_, current_version)) => (DiskChange::Modified(current_version), None),
                Err(err) => (DiskChange::Unavailable(err), None),
            }
        }
        Ok((_, _, observed_version)) => (DiskChange::Modified(observed_version), None),
        Err(ReadError::Io(err)) => (DiskChange::Unavailable(err), None),
        Err(ReadError::NotRegularFile) => (
            DiskChange::Unavailable(io::Error::other("not a regular file")),
            None,
        ),
        Err(_) => (DiskChange::Modified(version), None),
    }
}

impl Document {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(path: &Path) -> Result<Self, ReadError> {
        let canonical = fs::canonicalize(path).map_err(ReadError::Io)?;
        let (text, last_mtime, last_version) =
            read_utf8_limited_with_meta(&canonical, MAX_OPEN_BYTES)?;
        Ok(Self {
            path: Some(canonical),
            line_ending: detect_line_ending(&text),
            saved_chars: text.chars().count(),
            text,
            last_mtime: Some(last_mtime),
            last_version: Some(last_version),
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Number of Unicode scalar values in the last read or written text.
    pub fn saved_chars(&self) -> usize {
        self.saved_chars
    }

    /// The document's line-ending style, used when inserting new breaks.
    /// It is derived from the last open, save or reload and updated by
    /// explicit line-ending conversion.
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn set_line_ending(&mut self, line_ending: LineEnding) {
        self.line_ending = line_ending;
    }

    /// Remember the text saved in a document's backing store.
    pub fn record_saved_text(&mut self, text: String) {
        self.line_ending = detect_line_ending(&text);
        self.saved_chars = text.chars().count();
        self.text = text;
    }

    /// True when `text` is not the text last read from or written to disk.
    /// This is the "is dirty" predicate of a file-backed document. String
    /// comparison checks the length first, so differing sizes are cheap.
    pub fn differs_from(&self, text: &str) -> bool {
        self.text != text
    }

    /// Force a remembered timestamp for deterministic external-change scenarios.
    #[cfg(test)]
    pub fn set_last_mtime(&mut self, mtime: Option<SystemTime>) {
        self.last_mtime = mtime;
        self.last_version = None;
    }

    /// Save the draft to the current path, verifying it still matches the
    /// last known file version.
    pub fn save_live(&mut self, text: String) -> io::Result<()> {
        self.save_live_expected(text, self.last_version)
    }

    /// Save the draft to the current path, verifying it still matches
    /// `expected` when provided (used when overwriting an externally modified
    /// file that the user already approved).
    pub fn save_live_expected(
        &mut self,
        text: String,
        expected: Option<FileVersion>,
    ) -> io::Result<()> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "document has no path"))?;
        ensure_save_size(&text)?;
        let written = atomic_write_expected(&path, &text, expected)?;
        self.record_saved_text(text);
        self.last_mtime = written.mtime;
        self.last_version = written.version;
        Ok(())
    }

    /// Save to the destination observed and approved by the caller.
    pub fn save_to(&mut self, destination: &SaveTarget, text: String) -> io::Result<()> {
        ensure_save_size(&text)?;
        let written = destination.write_with_meta(&text)?;
        let canonical = destination.path().to_path_buf();
        self.path = Some(canonical);
        self.record_saved_text(text);
        self.last_mtime = written.mtime;
        self.last_version = written.version;
        Ok(())
    }

    #[cfg(test)]
    fn save_as(&mut self, path: &Path, text: String) -> io::Result<()> {
        self.save_to(&SaveTarget::observe(path)?, text)
    }

    /// Rename the file on disk to `new_path` and point the document at it.
    /// Retarget an open document after its live entry or ancestor was moved.
    pub fn retarget_path(&mut self, new_path: PathBuf, copied: Option<&super::fsutil::CopiedFile>) {
        self.path = Some(new_path);
        if let Some(copy) = copied {
            self.record_copy(copy);
        }
    }

    fn record_copy(&mut self, copy: &super::fsutil::CopiedFile) {
        // Only acknowledge the destination if its bytes came from the version
        // we already knew. Otherwise force an external-change check.
        self.last_mtime = if self.last_mtime.is_some() && self.last_mtime == copy.source_mtime {
            copy.destination_mtime
        } else {
            None
        };
        // The destination inode differs after a cross-device copy; clear the
        // cached version so the next check verifies identity before saving.
        self.last_version = None;
    }

    pub fn reload(&mut self) -> Result<(), ReadError> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| ReadError::Io(io::Error::from(io::ErrorKind::NotFound)))?;
        let (text, last_mtime, last_version) = read_utf8_limited_with_meta(&path, MAX_OPEN_BYTES)?;
        self.line_ending = detect_line_ending(&text);
        self.saved_chars = text.chars().count();
        self.text = text;
        self.last_mtime = Some(last_mtime);
        self.last_version = Some(last_version);
        Ok(())
    }

    #[cfg(test)]
    pub fn disk_timestamp_changed(&self) -> bool {
        self.disk_mtime()
            .is_some_and(|time| Some(time) != self.last_mtime)
    }

    /// Use the full file version (device, inode, size, mtime, ctime) as a fast
    /// path. When it changes, only acknowledge the new version after verifying
    /// the file still contains the saved text.
    pub fn disk_change(&mut self) -> DiskChange {
        let Some(path) = &self.path else {
            return DiskChange::Unchanged;
        };
        let (change, adopt) =
            check_disk_change(path, self.last_mtime, self.last_version, &self.text);
        if let Some((observed_time, observed_version)) = adopt {
            self.adopt_disk_version(observed_time, observed_version);
        }
        change
    }

    pub fn disk_mtime(&self) -> Option<SystemTime> {
        self.path.as_deref().and_then(|path| file_mtime(path).ok())
    }

    /// Remember the timestamp and version of text already verified to be
    /// identical.
    pub fn adopt_disk_version(&mut self, observed: SystemTime, version: FileVersion) {
        self.last_mtime = Some(observed);
        self.last_version = Some(version);
    }

    /// Read the file, its timestamp and its identity without changing this
    /// document.
    pub fn read_disk_with_meta(&self) -> Result<(String, SystemTime, FileVersion), ReadError> {
        let path = self
            .path
            .as_deref()
            .ok_or_else(|| ReadError::Io(io::Error::from(io::ErrorKind::NotFound)))?;
        read_utf8_limited_with_meta(path, MAX_OPEN_BYTES)
    }
}

/// Refuse to create a file that the editor would refuse to open again.
pub(super) fn ensure_save_size(text: &str) -> io::Result<()> {
    if text.len() as u64 > MAX_OPEN_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "The document is {} bytes, which is more than the {} byte limit for saving. \
                 Remove some text before saving.",
                text.len(),
                MAX_OPEN_BYTES
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "based-doc-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn open_save_and_save_as() {
        let dir = test_dir();
        let first = dir.join("first.md");
        let second = dir.join("second.md");
        fs::write(&first, "hello\r\nworld\r\n").unwrap();

        let mut doc = Document::open(&first).unwrap();
        assert_eq!(doc.text(), "hello\r\nworld\r\n");
        assert!(doc.path().unwrap().is_absolute());

        doc.save_live("hello\r\nthere\r\n".into()).unwrap();
        assert_eq!(fs::read_to_string(&first).unwrap(), "hello\r\nthere\r\n");

        doc.save_as(&second, "new\n".into()).unwrap();
        assert_eq!(fs::read_to_string(&second).unwrap(), "new\n");
        assert_eq!(doc.path(), Some(second.canonicalize().unwrap().as_path()));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn read_disk_leaves_the_document_unchanged() {
        let dir = test_dir();
        let path = dir.join("peek.md");
        fs::write(&path, "old\n").unwrap();
        let doc = Document::open(&path).unwrap();
        fs::write(&path, "new\n").unwrap();
        assert_eq!(doc.read_disk_with_meta().unwrap().0, "new\n");
        assert_eq!(doc.text(), "old\n");
        assert!(Document::new().read_disk_with_meta().is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn disk_change_adopts_the_timestamp_of_identical_text() {
        let dir = test_dir();
        let path = dir.join("same.md");
        fs::write(&path, "same\n").unwrap();
        let mut doc = Document::open(&path).unwrap();
        fs::File::open(&path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        assert!(doc.disk_timestamp_changed());
        assert!(matches!(doc.disk_change(), DiskChange::Unchanged));
        assert!(!doc.disk_timestamp_changed());
        assert_eq!(doc.text(), "same\n");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_timestamps_only_acknowledge_the_known_source() {
        use super::super::fsutil::CopiedFile;

        let dir = test_dir();
        let path = dir.join("copied.md");
        fs::write(&path, "known\n").unwrap();
        let mut doc = Document::open(&path).unwrap();
        let destination_mtime = doc.last_mtime;
        let old_mtime = SystemTime::UNIX_EPOCH;
        doc.set_last_mtime(Some(old_mtime));
        doc.record_copy(&CopiedFile {
            source_mtime: Some(old_mtime),
            destination_mtime,
        });
        assert!(matches!(doc.disk_change(), DiskChange::Unchanged));

        doc.set_last_mtime(Some(old_mtime));
        doc.record_copy(&CopiedFile {
            source_mtime: destination_mtime,
            destination_mtime,
        });
        assert!(doc.disk_timestamp_changed());
        fs::write(&path, "other\n").unwrap();
        assert!(matches!(doc.disk_change(), DiskChange::Modified(_)));

        fs::remove_file(&path).unwrap();
        assert!(matches!(
            doc.disk_change(),
            DiskChange::Unavailable(err) if err.kind() == io::ErrorKind::NotFound
        ));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn differs_from_compares_with_the_saved_text() {
        let dir = test_dir();
        let path = dir.join("d.md");
        fs::write(&path, "abc\n").unwrap();
        let mut doc = Document::open(&path).unwrap();
        assert!(!doc.differs_from("abc\n"));
        assert!(doc.differs_from("abc"));
        assert!(doc.differs_from("abd\n"));
        assert!(doc.differs_from(""));

        doc.save_live("new\n".into()).unwrap();
        assert!(!doc.differs_from("new\n"));
        assert!(doc.differs_from("abc\n"));

        assert!(!Document::new().differs_from(""));
        assert!(Document::new().differs_from("x"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn saved_character_count_follows_open_save_as_and_reload() {
        let dir = test_dir();
        let path = dir.join("a.md");
        fs::write(&path, "é猫\r\n").unwrap();
        assert_eq!(Document::new().saved_chars(), 0);
        let mut doc = Document::open(&path).unwrap();
        assert_eq!(doc.saved_chars(), 4);
        doc.save_live("é".into()).unwrap();
        assert_eq!(doc.saved_chars(), 1);
        let other = dir.join("b.md");
        doc.save_as(&other, "🦀é".into()).unwrap();
        assert_eq!(doc.saved_chars(), 2);
        fs::write(&other, "abc\r\n").unwrap();
        doc.reload().unwrap();
        assert_eq!(doc.saved_chars(), 5);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_utf8_is_reported() {
        let dir = test_dir();
        let path = dir.join("bad.md");
        fs::write(&path, [0xff, 0x00, 0xfe]).unwrap();
        assert!(matches!(Document::open(&path), Err(ReadError::NotUtf8)));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn nul_bytes_are_refused() {
        let dir = test_dir();
        let path = dir.join("nul.md");
        fs::write(&path, b"a\0b").unwrap();
        assert!(matches!(Document::open(&path), Err(ReadError::NulByte)));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_files_are_refused() {
        let dir = test_dir();
        let path = dir.join("large.md");
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_OPEN_BYTES + 1).unwrap();
        assert!(matches!(
            Document::open(&path),
            Err(ReadError::TooLarge { .. })
        ));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_documents_cannot_be_saved() {
        let dir = test_dir();
        let path = dir.join("small.md");
        fs::write(&path, "keep").unwrap();
        let mut document = Document::open(&path).unwrap();
        let too_large = "x".repeat(MAX_OPEN_BYTES as usize + 1);

        assert!(document.save_live(too_large.clone()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep");

        let new_path = dir.join("new.md");
        assert!(document.save_as(&new_path, too_large).is_err());
        assert!(!new_path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn line_ending_tracks_open_save_reload_and_conversion() {
        let dir = test_dir();
        let path = dir.join("eol.md");
        fs::write(&path, "a\r\nb\r\n").unwrap();
        let mut doc = Document::open(&path).unwrap();
        assert_eq!(doc.line_ending(), LineEnding::CrLf);
        doc.save_live("a\nb\n".into()).unwrap();
        assert_eq!(doc.line_ending(), LineEnding::Lf);
        doc.set_line_ending(LineEnding::CrLf);
        assert_eq!(doc.line_ending(), LineEnding::CrLf);
        fs::write(&path, "a\rb").unwrap();
        doc.reload().unwrap();
        assert_eq!(doc.line_ending(), LineEnding::Mixed);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn disk_change_detects_same_mtime_replacement_and_save_refuses_stale_version() {
        let dir = test_dir();
        let path = dir.join("race.md");
        fs::write(&path, "one\n").unwrap();
        let mtime = file_mtime(&path).unwrap();
        let mut doc = Document::open(&path).unwrap();

        // Replace contents via a new inode while restoring the exact mtime.
        let replacement = dir.join("replacement.tmp");
        fs::write(&replacement, "two\n").unwrap();
        fs::File::open(&replacement)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        fs::rename(&replacement, &path).unwrap();

        assert!(matches!(doc.disk_change(), DiskChange::Modified(_)));
        // Ordinary save refuses to overwrite the unexpected version.
        assert!(doc.save_live("mine\n".into()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "two\n");

        // Reloading adopts the new version, allowing subsequent saves.
        doc.reload().unwrap();
        doc.save_live("mine\n".into()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine\n");
        let _ = fs::remove_dir_all(dir);
    }
}
