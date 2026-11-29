//! Bounded append-only edit records tied to a plaintext checkpoint.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use sha2::{Digest as _, Sha256};

use super::MAX_OPEN_BYTES;

type Hash = [u8; 32];
const MAGIC: &[u8] = b"BASEDSP1";
pub(super) const HEADER_SIZE: usize = MAGIC.len() + 32;
const FRAME_HEADER_SIZE: usize = 8 + 32; // length, complemented length, SHA-256
const EDIT_HEADER_SIZE: usize = 1 + 8; // kind, start offset, end offset
pub(super) const MAX_JOURNAL_BYTES: usize = 256 * 1024;
pub(super) const MAX_EDITS: usize = 64;
const MAX_STORED_BYTES: usize = MAX_JOURNAL_BYTES + FRAME_HEADER_SIZE + 33;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum State {
    Absent,
    Active {
        base: Hash,
        append_at: usize,
        edits: usize,
    },
    Compacted,
}

pub(super) fn hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

fn corrupt() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The scratchpad journal is damaged.",
    )
}

pub(super) fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = match open(path, false) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STORED_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_STORED_BYTES {
        return Err(corrupt());
    }
    Ok(Some(bytes))
}

fn open(path: &Path, append: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .append(append)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(corrupt());
    }
    Ok(file)
}

pub(super) fn sync(path: &Path) -> io::Result<()> {
    open(path, true)?.sync_all()
}

pub(super) fn append(path: &Path, at: usize, frame: &[u8]) -> io::Result<()> {
    let mut file = open(path, true)?;
    let at = at as u64;
    let len = file.metadata()?.len();
    if len < at {
        return Err(corrupt());
    }
    if len > at {
        file.set_len(at)?;
    }
    let result = file.write_all(frame).and_then(|()| file.sync_all());
    if result.is_err() {
        let _ = file.set_len(at).and_then(|()| file.sync_all());
    }
    result
}

pub(super) fn start(base: Hash, frame: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER_SIZE + frame.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&base);
    bytes.extend_from_slice(frame);
    bytes
}

pub(super) fn checkpoint_frame(target: Hash) -> Vec<u8> {
    let mut payload = [1; 33];
    payload[1..].copy_from_slice(&target);
    frame(&payload)
}

fn frame(payload: &[u8]) -> Vec<u8> {
    let len = payload.len() as u32;
    let mut out = Vec::with_capacity(FRAME_HEADER_SIZE + payload.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(!len).to_le_bytes());
    out.extend_from_slice(&hash(payload));
    out.extend_from_slice(payload);
    out
}

pub(super) struct Edit<'a> {
    range: Range<usize>,
    inserted: &'a str,
}

impl<'a> Edit<'a> {
    pub(super) fn between(previous: &str, text: &'a str) -> Self {
        let mut start = previous
            .bytes()
            .zip(text.bytes())
            .take_while(|(left, right)| left == right)
            .count();
        while !previous.is_char_boundary(start) || !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut suffix = previous.as_bytes()[start..]
            .iter()
            .rev()
            .zip(text.as_bytes()[start..].iter().rev())
            .take_while(|(left, right)| left == right)
            .count();
        while !previous.is_char_boundary(previous.len() - suffix)
            || !text.is_char_boundary(text.len() - suffix)
        {
            suffix -= 1;
        }
        Self {
            range: start..previous.len() - suffix,
            inserted: &text[start..text.len() - suffix],
        }
    }

    pub(super) fn frame_size(&self) -> usize {
        FRAME_HEADER_SIZE + EDIT_HEADER_SIZE + self.inserted.len()
    }

    pub(super) fn frame(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(EDIT_HEADER_SIZE + self.inserted.len());
        payload.push(0);
        payload.extend_from_slice(&(self.range.start as u32).to_le_bytes());
        payload.extend_from_slice(&(self.range.end as u32).to_le_bytes());
        payload.extend_from_slice(self.inserted.as_bytes());
        frame(&payload)
    }

    fn apply(payload: &[u8], text: &mut String) -> io::Result<()> {
        let start = read_u32(&payload[1..5]) as usize;
        let end = read_u32(&payload[5..9]) as usize;
        let inserted = std::str::from_utf8(&payload[9..]).map_err(|_| corrupt())?;
        if start > end
            || !text.is_char_boundary(start)
            || !text.is_char_boundary(end)
            || inserted.as_bytes().contains(&0)
            || text.len() - (end - start) + inserted.len() > MAX_OPEN_BYTES as usize
        {
            return Err(corrupt());
        }
        text.replace_range(start..end, inserted);
        Ok(())
    }
}

pub(super) fn replay(bytes: &[u8], text: &mut String) -> io::Result<State> {
    let base: Hash = bytes
        .strip_prefix(MAGIC)
        .and_then(|after_magic| after_magic.first_chunk::<32>())
        .copied()
        .ok_or_else(corrupt)?;
    let checkpoint = hash(text.as_bytes());
    let matches_base = checkpoint == base;
    let mut offset = HEADER_SIZE;
    let mut edits = 0;
    while let Some((payload, end)) = read_frame(bytes, offset)? {
        match payload {
            [0, changes @ ..] if changes.len() >= 8 => {
                edits += 1;
                if edits > MAX_EDITS {
                    return Err(corrupt());
                }
                if matches_base {
                    Edit::apply(payload, text)?;
                }
            }
            [1, target @ ..] if target.len() == 32 && end == bytes.len() => {
                if !matches_base && target == checkpoint {
                    return Ok(State::Compacted);
                }
                break;
            }
            _ => return Err(corrupt()),
        }
        offset = end;
    }
    if !matches_base {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The scratchpad checkpoint changed on disk and does not match its journal.",
        ));
    }
    Ok(State::Active {
        base,
        append_at: offset,
        edits,
    })
}

fn read_frame(bytes: &[u8], at: usize) -> io::Result<Option<(&[u8], usize)>> {
    let remaining = &bytes[at..];
    if remaining.len() < FRAME_HEADER_SIZE {
        return Ok(None);
    }
    let len = read_u32(&remaining[..4]);
    if read_u32(&remaining[4..8]) != !len || len as usize > MAX_JOURNAL_BYTES {
        return Err(corrupt());
    }
    let payload_end = FRAME_HEADER_SIZE + len as usize;
    let Some(payload) = remaining.get(FRAME_HEADER_SIZE..payload_end) else {
        return Ok(None);
    };
    if remaining[8..FRAME_HEADER_SIZE] != hash(payload) {
        return if payload_end == remaining.len() {
            Ok(None)
        } else {
            Err(corrupt())
        };
    }
    Ok(Some((payload, at + payload_end)))
}

fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("four-byte field"))
}
