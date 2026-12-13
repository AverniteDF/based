//! Shared subprocess helpers: bubblewrap sandboxing, process-group status and
//! termination (no GTK).

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::scripts::SandboxMode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxBuildError {
    MissingSandboxTool,
    InvalidWritableDir(PathBuf),
}

/// Build a `Command` executing `program` with `args`, wrapped in `bwrap` when
/// `sandbox` is `ReadOnly` or `WritableDir`.
pub fn build_sandboxed_command(
    program: &OsStr,
    args: &[OsString],
    sandbox: &SandboxMode,
) -> Result<Command, SandboxBuildError> {
    let cmd = match sandbox {
        SandboxMode::None => {
            let mut cmd = Command::new(program);
            cmd.args(args);
            cmd
        }
        SandboxMode::ReadOnly => {
            let bwrap = find_in_path("bwrap").ok_or(SandboxBuildError::MissingSandboxTool)?;
            let mut cmd = Command::new(bwrap);
            cmd.args([
                "--die-with-parent",
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--",
            ]);
            cmd.arg(program);
            cmd.args(args);
            cmd
        }
        SandboxMode::WritableDir(dir) => {
            let bwrap = find_in_path("bwrap").ok_or(SandboxBuildError::MissingSandboxTool)?;
            if !dir.is_dir() {
                return Err(SandboxBuildError::InvalidWritableDir(dir.clone()));
            }
            let mut cmd = Command::new(bwrap);
            cmd.args([
                "--die-with-parent",
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--bind",
            ]);
            cmd.arg(dir);
            cmd.arg(dir);
            cmd.arg("--");
            cmd.arg(program);
            cmd.args(args);
            cmd
        }
    };
    Ok(cmd)
}

pub fn find_in_path(binary: &str) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    for dir in env::split_paths(&paths) {
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// Non-blocking check whether child `pid` has exited, keeping its PID reserved
/// (`WNOWAIT`) until process-group cleanup finishes.
pub fn child_exited(pid: libc::pid_t) -> io::Result<bool> {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: info is writable storage for waitid, and pid is our child.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            info.as_mut_ptr(),
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result == 0 {
        // SAFETY: on success waitid populates the child status (PID zero when
        // no child has exited); the storage was zero initialized.
        Ok(unsafe { info.assume_init().si_pid() } != 0)
    } else {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(err)
        }
    }
}

/// Send `SIGTERM` to the entire process group led by `pid`.
pub fn terminate_group(pid: libc::pid_t) {
    if pid > 0 {
        // SAFETY: a positive PID from spawn was made its own process-group ID.
        unsafe { libc::kill(-pid, libc::SIGTERM) };
    }
}

/// Send `SIGKILL` to the entire process group led by `pid`.
pub fn kill_group(pid: libc::pid_t) {
    if pid > 0 {
        // SAFETY: a positive PID from spawn was made its own process-group ID.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
}
