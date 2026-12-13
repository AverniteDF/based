//! Streaming shell command execution, ANSI/UTF-8 stream sanitization, and
//! bounded-log head trimming (no GTK).

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::process::{
    SandboxBuildError, build_sandboxed_command, child_exited, kill_group, terminate_group,
};
use super::scripts::{CancelHandle, SandboxMode};

/// Events emitted by a running streaming command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    /// Sanitized UTF-8 output (ANSI stripped, NUL-free), tagged with whether
    /// it arrived on `stderr`.
    Chunk { text: String, is_stderr: bool },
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
    run_streaming_prepared(cmd, cancel, on_event);
}

/// Spawn and stream a pre-built `Command` on the current thread (call from a
/// dedicated worker thread), forwarding sanitized `stdout`/`stderr` chunks to
/// `on_event` until the process exits or `cancel` is triggered.
pub fn run_streaming_prepared(
    mut cmd: Command,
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

    // Encourage Python/other tools to flush line-by-line when stdout is a pipe.
    cmd.env("PYTHONUNBUFFERED", "1");

    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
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

    let pid = child.id() as libc::pid_t;
    let mut stdout = child.stdout.take().expect("stdout piped");
    let mut stderr = child.stderr.take().expect("stderr piped");
    let stdout_fd = stdout.as_raw_fd();
    let stderr_fd = stderr.as_raw_fd();
    for fd in [stdout_fd, stderr_fd] {
        // SAFETY: the descriptors are owned by the live pipe objects above.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
            kill_group(pid);
            let _ = child.wait();
            on_event(StreamEvent::Error(format!(
                "Could not configure output pipe: {}",
                io::Error::last_os_error()
            )));
            return;
        }
    }

    let mut out_sanitizer = StreamSanitizer::new();
    let mut err_sanitizer = StreamSanitizer::new();
    let mut buf = [0u8; 8192];
    let mut out_closed = false;
    let mut err_closed = false;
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
        if !out_closed {
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) => {
                        out_closed = true;
                        break;
                    }
                    Ok(n) => {
                        got_bytes = true;
                        let text = out_sanitizer.push(&buf[..n]);
                        if !text.is_empty() {
                            on_event(StreamEvent::Chunk {
                                text,
                                is_stderr: false,
                            });
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        out_closed = true;
                        break;
                    }
                }
            }
        }
        if !err_closed {
            loop {
                match stderr.read(&mut buf) {
                    Ok(0) => {
                        err_closed = true;
                        break;
                    }
                    Ok(n) => {
                        got_bytes = true;
                        let text = err_sanitizer.push(&buf[..n]);
                        if !text.is_empty() {
                            on_event(StreamEvent::Chunk {
                                text,
                                is_stderr: true,
                            });
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        err_closed = true;
                        break;
                    }
                }
            }
        }

        let both_closed = out_closed && err_closed;
        let exited = child_exited(pid).unwrap_or(true);
        if exited {
            if both_closed {
                break;
            }
            if drain_deadline.is_none() {
                // Leader exited, but a descendant may still hold a pipe open.
                kill_group(pid);
                drain_deadline = Some(Instant::now() + Duration::from_millis(250));
            }
        }
        if let Some(deadline) = drain_deadline
            && (both_closed || Instant::now() >= deadline)
        {
            break;
        }

        if !got_bytes {
            let mut fds = [
                libc::pollfd {
                    fd: if out_closed { -1 } else { stdout_fd },
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: if err_closed { -1 } else { stderr_fd },
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: `fds` points to a valid two-element pollfd array tied to
            // the live pipes.
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 20) };
        }
    }

    if !(out_closed && err_closed) {
        kill_group(pid);
    }
    let status = child.wait().ok();
    let out_tail = out_sanitizer.flush();
    if !out_tail.is_empty() {
        on_event(StreamEvent::Chunk {
            text: out_tail,
            is_stderr: false,
        });
    }
    let err_tail = err_sanitizer.flush();
    if !err_tail.is_empty() {
        on_event(StreamEvent::Chunk {
            text: err_tail,
            is_stderr: true,
        });
    }

    on_event(StreamEvent::Exited {
        code: status.and_then(|s| s.code()),
        signal: status.and_then(|s| s.signal()),
        stopped,
    });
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
    fn streams_tagged_stdout_and_stderr() {
        let cancel = CancelHandle::new();
        let mut out_text = String::new();
        let mut err_text = String::new();
        let mut exited = None;
        run_streaming_command(
            "printf 'out1\\n'; printf 'err1\\n' >&2; printf 'out2\\n'",
            None,
            &SandboxMode::None,
            &cancel,
            |ev| match ev {
                StreamEvent::Chunk { text, is_stderr } => {
                    if is_stderr {
                        err_text.push_str(&text);
                    } else {
                        out_text.push_str(&text);
                    }
                }
                StreamEvent::Exited {
                    code,
                    signal,
                    stopped,
                } => exited = Some((code, signal, stopped)),
                StreamEvent::Error(e) => panic!("unexpected error: {e}"),
            },
        );
        assert!(out_text.contains("out1\n"));
        assert!(out_text.contains("out2\n"));
        assert!(err_text.contains("err1\n"));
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
                    StreamEvent::Chunk { text, .. } => seen_worker.lock().unwrap().push_str(&text),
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
