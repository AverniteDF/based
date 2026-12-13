//! Streaming shell command execution, ANSI/UTF-8 stream sanitization, and
//! bounded-log head trimming (no GTK).

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use super::process::{
    SandboxBuildError, build_sandboxed_command, child_exited, kill_group, terminate_group,
};
use super::scripts::{CancelHandle, SandboxMode};

/// Events emitted by a running streaming command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    /// Sanitized UTF-8 output (merged stdout and stderr, ANSI stripped, NUL-free).
    Chunk(String),
    /// The process terminated.
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
        stopped: bool,
    },
    /// The command could not be started or polled.
    Error(String),
}

impl StreamEvent {
    /// Human-readable short status label for a finished process.
    pub fn exit_summary(code: Option<i32>, signal: Option<i32>, stopped: bool) -> String {
        if stopped {
            "Stopped".to_string()
        } else if let Some(code) = code {
            format!("Exited ({code})")
        } else if let Some(sig) = signal {
            format!("Killed (signal {sig})")
        } else {
            "Exited".to_string()
        }
    }
}

/// Stateful sanitizer that decodes streaming bytes into valid UTF-8, replaces
/// NUL bytes with U+FFFD, and strips ANSI escape sequences (CSI, OSC, and
/// two-byte escapes) even when split across `read()` boundaries.
#[derive(Default)]
pub struct StreamSanitizer {
    utf8_pending: Vec<u8>,
    ansi_state: AnsiState,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum AnsiState {
    #[default]
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

impl StreamSanitizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw bytes and return the sanitized UTF-8 text ready for display.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.utf8_pending.extend_from_slice(bytes);
        let mut decoded = String::new();
        let mut pos = 0;
        while pos < self.utf8_pending.len() {
            match std::str::from_utf8(&self.utf8_pending[pos..]) {
                Ok(valid) => {
                    decoded.push_str(valid);
                    pos = self.utf8_pending.len();
                }
                Err(err) => {
                    let valid_len = err.valid_up_to();
                    if valid_len > 0 {
                        // SAFETY: `valid_up_to` guarantees valid UTF-8.
                        let valid = unsafe {
                            std::str::from_utf8_unchecked(&self.utf8_pending[pos..pos + valid_len])
                        };
                        decoded.push_str(valid);
                        pos += valid_len;
                    }
                    if let Some(bad_len) = err.error_len() {
                        decoded.push('\u{fffd}');
                        pos += bad_len;
                    } else {
                        // Incomplete multi-byte sequence at the end of the chunk; keep it for next push.
                        break;
                    }
                }
            }
        }
        self.utf8_pending.drain(..pos);
        self.strip_ansi_and_nul(&decoded)
    }

    /// Flush any incomplete trailing UTF-8 sequence at EOF.
    pub fn flush(&mut self) -> String {
        if self.utf8_pending.is_empty() {
            return String::new();
        }
        self.utf8_pending.clear();
        let mut out = String::new();
        if self.ansi_state == AnsiState::Normal {
            out.push('\u{fffd}');
        }
        self.ansi_state = AnsiState::Normal;
        out
    }

    fn strip_ansi_and_nul(&mut self, input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for ch in input.chars() {
            match self.ansi_state {
                AnsiState::Normal => match ch {
                    '\x1b' => self.ansi_state = AnsiState::Esc,
                    '\0' => out.push('\u{fffd}'),
                    other => out.push(other),
                },
                AnsiState::Esc => match ch {
                    '[' => self.ansi_state = AnsiState::Csi,
                    ']' => self.ansi_state = AnsiState::Osc,
                    // Common 2-byte ESC sequences (e.g. ESC ( B, ESC =, ESC >)
                    '(' | ')' | '*' | '+' => self.ansi_state = AnsiState::Csi,
                    _ => self.ansi_state = AnsiState::Normal,
                },
                AnsiState::Csi => {
                    // CSI parameters are 0x30..=0x3F, intermediates 0x20..=0x2F,
                    // final byte is 0x40..=0x7E.
                    if ('@'..='~').contains(&ch) {
                        self.ansi_state = AnsiState::Normal;
                    }
                }
                AnsiState::Osc => match ch {
                    '\x07' => self.ansi_state = AnsiState::Normal,
                    '\x1b' => self.ansi_state = AnsiState::OscEsc,
                    _ => {}
                },
                AnsiState::OscEsc => {
                    if ch == '\\' {
                        self.ansi_state = AnsiState::Normal;
                    } else {
                        self.ansi_state = AnsiState::Osc;
                    }
                }
            }
        }
        out
    }
}

/// If `text.len() > max_bytes`, return the byte offset to delete from the start
/// of `text` so the remaining suffix is at most `max_bytes` bytes, preferring
/// to cut right after a newline so whole lines are dropped cleanly.
pub fn trim_head_to_limit(text: &str, max_bytes: usize) -> Option<usize> {
    if text.len() <= max_bytes {
        return None;
    }
    let min_cut = text.len() - max_bytes;
    // Advance to the next UTF-8 char boundary >= min_cut.
    let mut cut = min_cut;
    while cut < text.len() && !text.is_char_boundary(cut) {
        cut += 1;
    }
    if cut == 0 || text.as_bytes()[cut - 1] == b'\n' {
        return Some(cut);
    }
    // Prefer cutting right after the next newline so we don't leave a half-line.
    if let Some(rel_nl) = text[cut..].find('\n') {
        let after_nl = cut + rel_nl + 1;
        if after_nl <= text.len() {
            return Some(after_nl);
        }
    }
    Some(cut)
}

/// Run a shell command via `sh -c` on the current thread (call from a dedicated
/// worker thread), streaming merged stdout/stderr chunks to `on_event` until
/// the process exits or `cancel` is triggered.
pub fn run_streaming_command(
    command: &str,
    working_dir: Option<&Path>,
    sandbox: &SandboxMode,
    cancel: &CancelHandle,
    mut on_event: impl FnMut(StreamEvent),
) {
    if cancel.is_cancelled() {
        on_event(StreamEvent::Exited {
            code: None,
            signal: None,
            stopped: true,
        });
        return;
    }
    if command.trim().is_empty() {
        on_event(StreamEvent::Error("Command is empty.".into()));
        return;
    }
    if let Some(dir) = working_dir
        && !dir.is_dir()
    {
        on_event(StreamEvent::Error(format!(
            "Working directory does not exist: {}",
            dir.display()
        )));
        return;
    }

    let args = [OsString::from("-c"), OsString::from(command)];
    let mut cmd = match build_sandboxed_command(OsStr::new("sh"), &args, sandbox) {
        Ok(cmd) => cmd,
        Err(SandboxBuildError::MissingSandboxTool) => {
            on_event(StreamEvent::Error(
                "Bubblewrap (bwrap) is not available for sandboxed execution.".into(),
            ));
            return;
        }
        Err(SandboxBuildError::InvalidWritableDir(dir)) => {
            on_event(StreamEvent::Error(format!(
                "Allowed writable folder does not exist: {}",
                dir.display()
            )));
            return;
        }
    };

    if let Some(dir) = working_dir {
        cmd.current_dir(dir);
    }
    // Encourage Python/other tools to flush line-by-line when stdout is a pipe.
    cmd.env("PYTHONUNBUFFERED", "1");

    // Create a single pipe shared by stdout and stderr so both streams arrive
    // in kernel-ordered chronological sequence.
    let (mut reader, write_out, write_err) = match create_merged_pipe() {
        Ok(fds) => fds,
        Err(err) => {
            on_event(StreamEvent::Error(format!(
                "Could not create output pipe: {err}"
            )));
            return;
        }
    };

    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::from(write_out));
    cmd.stderr(Stdio::from(write_err));
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            on_event(StreamEvent::Error(format!(
                "Could not start command: {err}"
            )));
            return;
        }
    };
    // Drop our copy of the write ends (already moved into `cmd` and dropped on spawn).
    drop(cmd);

    let pid = child.id() as libc::pid_t;
    let read_fd = reader.as_raw_fd();
    // SAFETY: `read_fd` is owned by `reader`.
    if unsafe { libc::fcntl(read_fd, libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
        kill_group(pid);
        let _ = child.wait();
        on_event(StreamEvent::Error(format!(
            "Could not configure output pipe: {}",
            io::Error::last_os_error()
        )));
        return;
    }

    let mut sanitizer = StreamSanitizer::new();
    let mut buf = [0u8; 8192];
    let mut pipe_closed = false;
    let mut stopped = false;
    let mut term_sent_at: Option<Instant> = None;
    let mut kill_sent = false;
    let mut drain_deadline: Option<Instant> = None;

    loop {
        if cancel.is_cancelled() && !stopped {
            stopped = true;
            terminate_group(pid);
            term_sent_at = Some(Instant::now());
        }
        if let Some(sent_at) = term_sent_at
            && !kill_sent
            && sent_at.elapsed() >= Duration::from_millis(500)
        {
            kill_group(pid);
            kill_sent = true;
        }

        let mut got_bytes = false;
        if !pipe_closed {
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => {
                        pipe_closed = true;
                        break;
                    }
                    Ok(n) => {
                        got_bytes = true;
                        let text = sanitizer.push(&buf[..n]);
                        if !text.is_empty() {
                            on_event(StreamEvent::Chunk(text));
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        pipe_closed = true;
                        break;
                    }
                }
            }
        }

        let exited = child_exited(pid).unwrap_or(true);
        if exited {
            if pipe_closed {
                break;
            }
            if drain_deadline.is_none() {
                // Leader exited, but a descendant may still hold the pipe open.
                kill_group(pid);
                drain_deadline = Some(Instant::now() + Duration::from_millis(250));
            }
        }
        if let Some(deadline) = drain_deadline
            && (pipe_closed || Instant::now() >= deadline)
        {
            break;
        }

        if !got_bytes {
            let mut pfd = libc::pollfd {
                fd: if pipe_closed { -1 } else { read_fd },
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `pfd` points to a valid pollfd tied to `reader`.
            unsafe { libc::poll(&mut pfd, 1, 20) };
        }
    }

    if !pipe_closed {
        kill_group(pid);
    }
    let status = child.wait().ok();
    let tail = sanitizer.flush();
    if !tail.is_empty() {
        on_event(StreamEvent::Chunk(tail));
    }

    on_event(StreamEvent::Exited {
        code: status.and_then(|s| s.code()),
        signal: status.and_then(|s| s.signal()),
        stopped,
    });
}

fn create_merged_pipe() -> io::Result<(std::fs::File, OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: `fds` is a writable 2-element array for `pipe2`.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `pipe2` succeeded and returned two fresh owned descriptors.
    let read_end = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    let write_out = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    let write_err = write_out.try_clone()?;
    Ok((read_end, write_out, write_err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::thread;

    #[test]
    fn sanitizer_strips_ansi_and_handles_split_utf8() {
        let mut san = StreamSanitizer::new();
        // Split a 4-byte emoji (🚀 = F0 9F 9A 80) and a CSI color code across pushes.
        let mut out = String::new();
        out.push_str(&san.push(b"\x1b[31merr"));
        out.push_str(&san.push(b"\x1b[0m "));
        out.push_str(&san.push(&[0xF0, 0x9F]));
        out.push_str(&san.push(&[0x9A, 0x80, 0x00, b'!']));
        out.push_str(&san.flush());
        assert_eq!(out, "err 🚀\u{fffd}!");
    }

    #[test]
    fn trim_head_respects_line_boundaries() {
        let text = "line1\nline2\nline3\n";
        assert_eq!(trim_head_to_limit(text, 100), None);
        let cut = trim_head_to_limit(text, 12).unwrap();
        assert_eq!(&text[cut..], "line2\nline3\n");
    }

    #[test]
    fn streams_merged_stdout_and_stderr() {
        let cancel = CancelHandle::new();
        let mut chunks = String::new();
        let mut exited = None;
        run_streaming_command(
            "printf 'out1\\n'; printf 'err1\\n' >&2; printf 'out2\\n'",
            None,
            &SandboxMode::None,
            &cancel,
            |ev| match ev {
                StreamEvent::Chunk(s) => chunks.push_str(&s),
                StreamEvent::Exited {
                    code,
                    signal,
                    stopped,
                } => exited = Some((code, signal, stopped)),
                StreamEvent::Error(e) => panic!("unexpected error: {e}"),
            },
        );
        assert!(chunks.contains("out1\n"));
        assert!(chunks.contains("err1\n"));
        assert!(chunks.contains("out2\n"));
        assert_eq!(exited, Some((Some(0), None, false)));
    }

    #[test]
    fn cancels_long_running_command() {
        let cancel = CancelHandle::new();
        let worker_cancel = cancel.clone();
        let seen = Arc::new(Mutex::new(String::new()));
        let seen_worker = seen.clone();
        let exited = Arc::new(Mutex::new(None));
        let exited_worker = exited.clone();

        let handle = thread::spawn(move || {
            run_streaming_command(
                "echo started; sleep 30",
                None,
                &SandboxMode::None,
                &worker_cancel,
                |ev| match ev {
                    StreamEvent::Chunk(s) => seen_worker.lock().unwrap().push_str(&s),
                    StreamEvent::Exited { stopped, .. } => {
                        *exited_worker.lock().unwrap() = Some(stopped);
                    }
                    StreamEvent::Error(e) => panic!("unexpected error: {e}"),
                },
            );
        });

        let start = Instant::now();
        while !seen.lock().unwrap().contains("started") {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "timed out waiting for output"
            );
            thread::sleep(Duration::from_millis(10));
        }
        cancel.cancel();
        handle.join().unwrap();
        assert_eq!(*exited.lock().unwrap(), Some(true));
    }
}
