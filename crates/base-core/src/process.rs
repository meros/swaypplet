//! POSIX process-group helpers for cancellable child processes.
//!
//! Spawning a shell command (`sh -c ...`) often creates grandchild processes
//! (pipelines, compilers, background subshells). Putting the child into its own
//! process group via [`become_process_group_leader`] inside `pre_exec` lets
//! [`kill_process_group`] terminate the entire process tree atomically without
//! leaving orphans behind, while [`wait_without_reap`] waits for exit without
//! releasing the PID back to the OS until the kill guard has been cleared.

use std::io;

/// Place the current process into a new process group whose PGID equals its
/// own PID (`setpgid(0, 0)`). Safe to call inside `CommandExt::pre_exec`
/// because `setpgid` is async-signal-safe.
pub fn become_process_group_leader() -> io::Result<()> {
    // SAFETY: `setpgid(0, 0)` is async-signal-safe per POSIX.1-2008 and has no
    // memory preconditions.
    let rc = unsafe { libc::setpgid(0, 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Send `SIGKILL` to every process in the process group `pgid`.
///
/// Silently ignores `ESRCH` (process group already gone).
pub fn kill_process_group(pgid: u32) {
    let Ok(pid) = i32::try_from(pgid) else {
        return;
    };
    if pid <= 0 {
        return;
    }
    // SAFETY: `kill(-pid, SIGKILL)` targets process group `pid` (always > 0, so
    // `-pid` is never -1 or 0).
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
}

/// Block until child `pid` has exited, **without** reaping its zombie entry
/// (`waitid(P_PID, pid, ..., WEXITED | WNOWAIT)`).
///
/// Leaving the zombie unreaped guarantees the kernel cannot recycle `pid`
/// while callers still hold a kill handle to its process group. Call
/// `Child::wait()` afterward to reap.
pub fn wait_without_reap(pid: u32) -> io::Result<()> {
    if pid == 0 {
        return Ok(());
    }
    loop {
        // SAFETY: zero-initialized `siginfo_t` is valid as an out-parameter for
        // `waitid`.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: `info` points to valid stack storage for `siginfo_t`.
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Err(err);
    }
}

/// Whether process `pid` still exists and is not a zombie (used in tests to
/// verify zero orphan or surviving child processes after cancellation).
pub fn is_alive(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    if raw <= 0 {
        return false;
    }
    // Check `/proc/<pid>/stat` when available so zombies don't look alive.
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        && let Some(after_comm) = stat.rfind(") ")
    {
        let state = stat[after_comm + 2..].chars().next();
        if matches!(state, Some('Z' | 'X')) {
            return false;
        }
    }
    // SAFETY: signal 0 tests process existence without delivering a signal.
    unsafe { libc::kill(raw, 0) == 0 }
}
