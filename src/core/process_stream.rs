//! Streaming process execution, ANSI/UTF-8 stream sanitization, and
//! bounded-log head trimming (no GTK).

use std::collections::VecDeque;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::process::{child_exited, kill_group, terminate_group};
use super::scripts::CancelHandle;

/// Bounded, head-trimming queue for streaming script events.
///
/// Coalesces consecutive chunks from the same stream and drops oldest bytes
/// (preferring newline boundaries) per stream when that stream's pending bytes
/// exceed `max_bytes` so a fast-writing process cannot grow memory without
/// bound while waiting for the UI timer, and a noisy `stdout` burst cannot
/// evict queued `stderr` warnings. Terminal events (`Exited` / `Error`) are
/// never dropped.
#[derive(Clone)]
pub struct BoundedStreamQueue {
    inner: Arc<Mutex<BoundedQueueState>>,
}

struct BoundedQueueState {
    chunks: VecDeque<(bool, String)>,
    stdout_bytes: usize,
    stderr_bytes: usize,
    max_bytes: usize,
    terminal: Option<StreamEvent>,
    disconnected: bool,
}

/// Snapshot returned by [`BoundedStreamQueue::drain`].
pub struct DrainedStreamEvents {
    pub chunks: Vec<(bool, String)>,
    pub terminal: Option<StreamEvent>,
    pub disconnected: bool,
}

impl BoundedStreamQueue {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(BoundedQueueState {
                chunks: VecDeque::new(),
                stdout_bytes: 0,
                stderr_bytes: 0,
                max_bytes,
                terminal: None,
                disconnected: false,
            })),
        }
    }

    pub fn push(&self, event: StreamEvent) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            StreamEvent::Chunk { text, is_stderr } => {
                if text.is_empty() {
                    return;
                }
                if is_stderr {
                    state.stderr_bytes += text.len();
                } else {
                    state.stdout_bytes += text.len();
                }
                if let Some((last_is_stderr, last_text)) = state.chunks.back_mut()
                    && *last_is_stderr == is_stderr
                {
                    last_text.push_str(&text);
                } else {
                    state.chunks.push_back((is_stderr, text));
                }
                let limit = state.max_bytes;
                let state = &mut *state;
                let chunks = &mut state.chunks;
                let stream_bytes = if is_stderr {
                    &mut state.stderr_bytes
                } else {
                    &mut state.stdout_bytes
                };
                let mut idx = 0;
                while *stream_bytes > limit && idx < chunks.len() {
                    if chunks[idx].0 != is_stderr {
                        idx += 1;
                        continue;
                    }
                    let excess = *stream_bytes - limit;
                    let chunk_len = chunks[idx].1.len();
                    if chunk_len <= excess {
                        *stream_bytes -= chunk_len;
                        chunks.remove(idx);
                    } else if let Some(cut) = trim_head_to_limit(&chunks[idx].1, chunk_len - excess)
                    {
                        chunks[idx].1.drain(..cut);
                        *stream_bytes -= cut;
                        break;
                    } else {
                        break;
                    }
                }
            }
            terminal @ (StreamEvent::Exited { .. } | StreamEvent::Error(_)) => {
                if state.terminal.is_none() {
                    state.terminal = Some(terminal);
                }
            }
        }
    }

    pub fn close(&self) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.disconnected = true;
    }

    pub fn drain(&self) -> DrainedStreamEvents {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let chunks = state.chunks.drain(..).collect();
        state.stdout_bytes = 0;
        state.stderr_bytes = 0;
        DrainedStreamEvents {
            chunks,
            terminal: state.terminal.take(),
            disconnected: state.disconnected,
        }
    }

    #[cfg(test)]
    pub fn pending_bytes(&self) -> usize {
        let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.stdout_bytes + state.stderr_bytes
    }

    #[cfg(test)]
    pub fn pending_stream_bytes(&self, is_stderr: bool) -> usize {
        let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if is_stderr {
            state.stderr_bytes
        } else {
            state.stdout_bytes
        }
    }
}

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

/// A classified chunk of `stderr` output produced by [`StderrLineClassifier`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StderrLine {
    /// Sanitized text ready for display (with any leading `[log]` prefix and
    /// one optional following space already stripped when `is_log` is `true`).
    pub text: String,
    /// `true` when the line began with `[log]` at column 0 (informational log
    /// line rather than a warning/error diagnostic).
    pub is_log: bool,
}

const LOG_PREFIX: &str = "[log]";
const MAX_PENDING_LINE_BYTES: usize = 64 * 1024;

/// Stateful line-based classifier for `stderr` streams.
///
/// Buffers incomplete lines across arbitrary read chunk boundaries so a
/// `[log]` prefix split across chunks is still recognized. Lines starting with
/// `[log]` at column 0 are emitted with `is_log = true` and the `[log]` prefix
/// (plus one optional following space) stripped; all other lines are emitted
/// verbatim with `is_log = false`.
#[derive(Default)]
pub struct StderrLineClassifier {
    pending: String,
    /// When a very long line exceeds `MAX_PENDING_LINE_BYTES` without a
    /// newline, we flush what we have and remember its classification for the
    /// remainder of that line until `\n`.
    continued_is_log: Option<bool>,
}

impl StderrLineClassifier {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a sanitized `stderr` chunk and return any complete classified lines.
    pub fn push(&mut self, chunk: &str) -> Vec<StderrLine> {
        let mut out = Vec::new();
        if chunk.is_empty() {
            return out;
        }
        self.pending.push_str(chunk);

        while let Some(nl) = self.pending.find('\n') {
            let line = self.pending.drain(..=nl).collect::<String>();
            if let Some(is_log) = self.continued_is_log.take() {
                out.push(StderrLine { text: line, is_log });
            } else {
                out.push(classify_line(line));
            }
        }

        if self.pending.len() >= MAX_PENDING_LINE_BYTES {
            let chunk = std::mem::take(&mut self.pending);
            if let Some(is_log) = self.continued_is_log {
                out.push(StderrLine {
                    text: chunk,
                    is_log,
                });
            } else {
                let classified = classify_line(chunk);
                self.continued_is_log = Some(classified.is_log);
                out.push(classified);
            }
        }

        out
    }

    /// Flush any trailing unterminated line at EOF.
    pub fn flush(&mut self) -> Option<StderrLine> {
        if self.pending.is_empty() {
            self.continued_is_log = None;
            return None;
        }
        let line = std::mem::take(&mut self.pending);
        if let Some(is_log) = self.continued_is_log.take() {
            Some(StderrLine { text: line, is_log })
        } else {
            Some(classify_line(line))
        }
    }
}

fn classify_line(line: String) -> StderrLine {
    if let Some(rest) = line.strip_prefix(LOG_PREFIX) {
        let stripped = rest.strip_prefix(' ').unwrap_or(rest);
        StderrLine {
            text: stripped.to_string(),
            is_log: true,
        }
    } else {
        StderrLine {
            text: line,
            is_log: false,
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
        const MAX_READS_PER_TURN: usize = 4;
        if !out_closed {
            let mut reads = 0;
            while reads < MAX_READS_PER_TURN {
                if cancel.is_cancelled() && !stopped {
                    break;
                }
                match stdout.read(&mut buf) {
                    Ok(0) => {
                        out_closed = true;
                        break;
                    }
                    Ok(n) => {
                        got_bytes = true;
                        reads += 1;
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
            let mut reads = 0;
            while reads < MAX_READS_PER_TURN {
                if cancel.is_cancelled() && !stopped {
                    break;
                }
                match stderr.read(&mut buf) {
                    Ok(0) => {
                        err_closed = true;
                        break;
                    }
                    Ok(n) => {
                        got_bytes = true;
                        reads += 1;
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
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("printf 'out1\\n'; printf 'err1\\n' >&2; printf 'out2\\n'");
        run_streaming_prepared(cmd, &cancel, |ev| match ev {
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
        });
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
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg("echo started; sleep 30");
            run_streaming_prepared(cmd, &worker_cancel, |ev| match ev {
                StreamEvent::Chunk { text, .. } => seen_worker.lock().unwrap().push_str(&text),
                StreamEvent::Exited { stopped, .. } => {
                    *exited_worker.lock().unwrap() = Some(stopped);
                }
                StreamEvent::Error(e) => panic!("unexpected error: {e}"),
            });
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

    #[test]
    fn classifier_recognizes_log_prefix_across_chunks_and_preserves_indentation() {
        let mut clf = StderrLineClassifier::new();
        assert!(clf.push("[lo").is_empty());
        let lines = clf.push("g] Processed 78 attachments\n[log]   - indented\n[log]no-space\n[log]\nWarning: big\n[LOG] uppercase\n [log] leading space");
        assert_eq!(
            lines,
            vec![
                StderrLine {
                    text: "Processed 78 attachments\n".into(),
                    is_log: true,
                },
                StderrLine {
                    text: "  - indented\n".into(),
                    is_log: true,
                },
                StderrLine {
                    text: "no-space\n".into(),
                    is_log: true,
                },
                StderrLine {
                    text: "\n".into(),
                    is_log: true,
                },
                StderrLine {
                    text: "Warning: big\n".into(),
                    is_log: false,
                },
                StderrLine {
                    text: "[LOG] uppercase\n".into(),
                    is_log: false,
                },
            ]
        );
        assert_eq!(
            clf.flush(),
            Some(StderrLine {
                text: " [log] leading space".into(),
                is_log: false,
            })
        );
        assert_eq!(clf.flush(), None);
    }

    #[test]
    fn classifier_flushes_trailing_log_line_without_newline() {
        let mut clf = StderrLineClassifier::new();
        assert!(clf.push("[log] done").is_empty());
        assert_eq!(
            clf.flush(),
            Some(StderrLine {
                text: "done".into(),
                is_log: true,
            })
        );
    }

    #[test]
    fn bounded_queue_coalesces_trims_head_and_preserves_terminal() {
        let queue = BoundedStreamQueue::new(10);
        queue.push(StreamEvent::Chunk {
            text: "1111\n".into(),
            is_stderr: false,
        });
        queue.push(StreamEvent::Chunk {
            text: "2222\n".into(),
            is_stderr: false,
        });
        assert_eq!(queue.pending_stream_bytes(false), 10);

        queue.push(StreamEvent::Chunk {
            text: "3333\n".into(),
            is_stderr: false,
        });
        assert!(queue.pending_stream_bytes(false) <= 10);

        queue.push(StreamEvent::Chunk {
            text: "err\n".into(),
            is_stderr: true,
        });
        assert_eq!(queue.pending_stream_bytes(true), 4);

        // Flooding stdout past its budget must not evict queued stderr.
        queue.push(StreamEvent::Chunk {
            text: "4444\n5555\n".into(),
            is_stderr: false,
        });
        assert!(queue.pending_stream_bytes(false) <= 10);
        assert_eq!(queue.pending_stream_bytes(true), 4);

        queue.push(StreamEvent::Exited {
            code: Some(0),
            signal: None,
            stopped: false,
        });
        queue.close();

        let drained = queue.drain();
        assert_eq!(queue.pending_bytes(), 0);
        assert_eq!(
            drained.chunks,
            vec![(true, "err\n".into()), (false, "4444\n5555\n".into())]
        );
        assert_eq!(
            drained.terminal,
            Some(StreamEvent::Exited {
                code: Some(0),
                signal: None,
                stopped: false,
            })
        );
        assert!(drained.disconnected);
    }

    #[test]
    fn run_streaming_prepared_cancels_under_continuous_output() {
        let cancel = CancelHandle::new();
        let worker_cancel = cancel.clone();
        let events = Arc::new(Mutex::new(Vec::new()));
        let worker_events = Arc::clone(&events);
        let saw_output = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_saw_output = Arc::clone(&saw_output);

        let handle = thread::spawn(move || {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg("while :; do echo noisy; done");
            run_streaming_prepared(cmd, &worker_cancel, |ev| {
                if matches!(ev, StreamEvent::Chunk { .. }) {
                    worker_saw_output.store(true, std::sync::atomic::Ordering::Relaxed);
                } else {
                    worker_events.lock().unwrap().push(ev);
                }
            });
        });

        let start = Instant::now();
        while !saw_output.load(std::sync::atomic::Ordering::Relaxed)
            && start.elapsed() < Duration::from_secs(2)
        {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(saw_output.load(std::sync::atomic::Ordering::Relaxed));
        cancel.cancel();

        let cancel_start = Instant::now();
        handle.join().expect("worker thread panicked");
        assert!(cancel_start.elapsed() < Duration::from_secs(2));

        let final_events = events.lock().unwrap();
        assert!(matches!(
            final_events.last(),
            Some(StreamEvent::Exited { stopped: true, .. })
        ));
    }
}
