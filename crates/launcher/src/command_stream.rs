//! Async streaming shell runner (`CommandStream`) for QuakeCurtain `Ctrl+Enter`.
//!
//! Spawns `<shell> -c <cmd>` inside its own POSIX process group (`setpgid(0, 0)`)
//! with piped stdout and stderr streamed over a bounded `async_channel`.
//!
//! Cancellation invariants:
//! - Calling [`CommandStream::cancel`] or dropping the handle immediately sends
//!   `SIGKILL` to the entire process group (`-pgid`), killing both the shell
//!   and every grandchild process (pipelines, compilers, background subshells)
//!   with zero orphans.
//! - The supervisor thread waits via `waitid(P_PID, pid, WEXITED | WNOWAIT)`
//!   before clearing the kill guard and reaping via `Child::wait()`, ensuring
//!   the OS can never recycle the PID while a kill handle still points to it.
//! - If the consumer drops the receiver without cancelling, the first failed
//!   channel send triggers process-group termination immediately.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use swaypplet_base_core::process;

/// Bounded event channel capacity: prevents a noisy command (`yes`, `cat`) from
/// flooding memory or starving the GTK main loop.
const CHANNEL_CAP: usize = 128;

/// Chunk size read per syscall from stdout/stderr pipes.
const READ_CHUNK: usize = 4096;

/// Hard cap on total bytes streamed per invocation so a runaway producer cannot
/// bloat the terminal buffer indefinitely.
pub const MAX_STREAM_BYTES: usize = 256 * 1024;

/// Which pipe produced an output chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    Stdout,
    Stderr,
}

/// Event emitted by a running [`CommandStream`] over its `async_channel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandEvent {
    /// Clean UTF-8 text chunk (ANSI CSI/OSC escape sequences stripped).
    Output { kind: StreamKind, text: String },
    /// Stream output hit [`MAX_STREAM_BYTES`] and further output was truncated.
    Truncated,
    /// Process exited (either normally, by signal, or after cancellation).
    Exited { code: Option<i32>, cancelled: bool },
    /// Spawning the shell failed before a child existed.
    SpawnError(String),
}

struct KillGuard {
    /// Active child PGID while the child has not yet been reaped.
    pgid: Mutex<Option<u32>>,
    cancelled: AtomicBool,
    running: AtomicBool,
}

impl KillGuard {
    fn new() -> Self {
        Self {
            pgid: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            running: AtomicBool::new(true),
        }
    }

    fn set_pgid(&self, pid: u32) {
        let mut guard = self.pgid.lock().unwrap_or_else(|e| e.into_inner());
        if self.cancelled.load(Ordering::Acquire) {
            process::kill_process_group(pid);
            *guard = None;
        } else {
            *guard = Some(pid);
        }
    }

    fn current_pgid(&self) -> Option<u32> {
        *self.pgid.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let pid = self.pgid.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(pid) = pid {
            process::kill_process_group(pid);
        }
    }

    fn clear_before_reap(&self) {
        let _ = self.pgid.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn mark_finished(&self) {
        self.running.store(false, Ordering::Release);
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }
}

/// Handle to one live streaming shell command (`Ctrl+Enter`).
///
/// Dropping `CommandStream` automatically cancels and kills the entire child
/// process group.
pub struct CommandStream {
    rx: async_channel::Receiver<CommandEvent>,
    guard: Arc<KillGuard>,
    supervisor: Option<JoinHandle<()>>,
}

impl CommandStream {
    /// Spawn `cmd` in `shell` (`<shell> -c <cmd>`) with piped stdout/stderr.
    pub fn spawn(shell: &str, cmd: &str) -> Self {
        let (tx, rx) = async_channel::bounded(CHANNEL_CAP);
        let guard = Arc::new(KillGuard::new());
        let shell = shell.to_string();
        let cmd = cmd.to_string();
        let worker_guard = Arc::clone(&guard);

        let supervisor = std::thread::Builder::new()
            .name("quake-cmd".into())
            .spawn(move || run_supervisor(shell, cmd, tx, worker_guard))
            .ok();

        Self {
            rx,
            guard,
            supervisor,
        }
    }

    /// Spawn `cmd` in the user's configured `$SHELL` (fallback `sh`).
    pub fn spawn_in_user_shell(cmd: &str) -> Self {
        Self::spawn(&crate::user_shell(), cmd)
    }

    /// Receive the next [`CommandEvent`] asynchronously (for `glib::spawn_future_local`).
    pub async fn next(&self) -> Option<CommandEvent> {
        self.rx.recv().await.ok()
    }

    /// Clone the underlying `async_channel::Receiver` so an async consumer task
    /// can drive UI updates while the controller retains ownership of the
    /// [`CommandStream`] handle for cancellation and `Drop`.
    pub fn receiver(&self) -> async_channel::Receiver<CommandEvent> {
        self.rx.clone()
    }

    /// Non-blocking poll for tests or synchronous callers.
    pub fn try_recv(&self) -> Option<CommandEvent> {
        self.rx.try_recv().ok()
    }

    /// Blocking receive for synchronous unit tests.
    pub fn recv_blocking(&self) -> Option<CommandEvent> {
        self.rx.recv_blocking().ok()
    }

    /// The live child PID (which is also its PGID), if spawned and not yet reaped.
    pub fn pid(&self) -> Option<u32> {
        self.guard.current_pgid()
    }

    /// Whether the worker is still running.
    pub fn is_running(&self) -> bool {
        self.guard.is_running()
    }

    /// Non-blocking cancellation: immediately sends `SIGKILL` to the child's
    /// entire process group and closes the channel. Safe to call on the GTK
    /// main thread (Esc, unmap, new query, Drop).
    pub fn cancel(&self) {
        self.guard.cancel();
        self.rx.close();
    }

    /// Cancel and wait for the supervisor thread to finish reaping the child.
    /// Useful in tests to deterministically assert zero surviving processes.
    pub fn cancel_and_wait(&mut self) {
        self.cancel();
        if let Some(handle) = self.supervisor.take() {
            let _ = handle.join();
        }
    }

    /// Wait for the supervisor thread to exit cleanly after a normal run.
    pub fn wait(&mut self) {
        if let Some(handle) = self.supervisor.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CommandStream {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn run_supervisor(
    shell: String,
    cmd: String,
    tx: async_channel::Sender<CommandEvent>,
    guard: Arc<KillGuard>,
) {
    let mut command = Command::new(&shell);
    command
        .arg("-c")
        .arg(&cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // SAFETY: `become_process_group_leader` calls only async-signal-safe
    // `setpgid(0, 0)`.
    unsafe {
        command.pre_exec(process::become_process_group_leader);
    }

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            guard.mark_finished();
            let _ = tx.send_blocking(CommandEvent::SpawnError(e.to_string()));
            return;
        }
    };

    let pid = child.id();
    guard.set_pgid(pid);

    let total_bytes = Arc::new(Mutex::new((0usize, false)));
    let stdout_thread = child.stdout.take().map(|pipe| {
        let tx = tx.clone();
        let guard = Arc::clone(&guard);
        let total = Arc::clone(&total_bytes);
        std::thread::Builder::new()
            .name("quake-stdout".into())
            .spawn(move || pump_pipe(pipe, StreamKind::Stdout, tx, guard, total))
    });
    let stderr_thread = child.stderr.take().map(|pipe| {
        let tx = tx.clone();
        let guard = Arc::clone(&guard);
        let total = Arc::clone(&total_bytes);
        std::thread::Builder::new()
            .name("quake-stderr".into())
            .spawn(move || pump_pipe(pipe, StreamKind::Stderr, tx, guard, total))
    });

    if let Some(Ok(t)) = stdout_thread {
        let _ = t.join();
    }
    if let Some(Ok(t)) = stderr_thread {
        let _ = t.join();
    }

    // Wait for the child to exit while keeping its zombie unreaped so the PID
    // cannot be recycled before we clear `guard.pgid`.
    let _ = process::wait_without_reap(pid);
    guard.clear_before_reap();
    let status = child.wait().ok();
    let cancelled = guard.is_cancelled();
    guard.mark_finished();

    if !cancelled {
        let _ = tx.send_blocking(CommandEvent::Exited {
            code: status.and_then(|s| s.code()),
            cancelled: false,
        });
    }
}

fn pump_pipe(
    mut reader: impl Read,
    kind: StreamKind,
    tx: async_channel::Sender<CommandEvent>,
    guard: Arc<KillGuard>,
    total_bytes: Arc<Mutex<(usize, bool)>>,
) {
    let mut buf = [0u8; READ_CHUNK];
    let mut pending = Vec::new();

    loop {
        if guard.is_cancelled() {
            return;
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if guard.is_cancelled() {
            return;
        }

        pending.extend_from_slice(&buf[..n]);
        let text = take_valid_utf8(&mut pending);
        if text.is_empty() {
            continue;
        }
        let cleaned = strip_ansi(&text);
        if cleaned.is_empty() {
            continue;
        }

        let (emit, send_truncated) = {
            let mut state = total_bytes.lock().unwrap_or_else(|e| e.into_inner());
            if state.1 {
                (None, false)
            } else if state.0 + cleaned.len() > MAX_STREAM_BYTES {
                let remain = MAX_STREAM_BYTES.saturating_sub(state.0);
                state.0 = MAX_STREAM_BYTES;
                state.1 = true;
                let cut = floor_char_boundary(&cleaned, remain);
                let head = (!cleaned[..cut].is_empty()).then(|| cleaned[..cut].to_string());
                (head, true)
            } else {
                state.0 += cleaned.len();
                (Some(cleaned), false)
            }
        };

        if let Some(chunk) = emit
            && tx
                .send_blocking(CommandEvent::Output { kind, text: chunk })
                .is_err()
        {
            // Consumer dropped the receiver: kill the process group immediately.
            guard.cancel();
            return;
        }
        if send_truncated {
            let _ = tx.send_blocking(CommandEvent::Truncated);
            // Stop pumping and kill a runaway stream producer once truncated.
            guard.cancel();
            return;
        }
    }

    if !pending.is_empty() && !guard.is_cancelled() {
        let tail = strip_ansi(&String::from_utf8_lossy(&pending));
        if !tail.is_empty() {
            let _ = tx.send_blocking(CommandEvent::Output { kind, text: tail });
        }
    }
}

/// Consume valid UTF-8 prefix from `pending`, leaving any trailing incomplete
/// multi-byte sequence for the next read.
fn take_valid_utf8(pending: &mut Vec<u8>) -> String {
    match std::str::from_utf8(pending) {
        Ok(s) => {
            let out = s.to_string();
            pending.clear();
            out
        }
        Err(err) => {
            let valid_up_to = err.valid_up_to();
            let mut out = String::new();
            if valid_up_to > 0 {
                out.push_str(std::str::from_utf8(&pending[..valid_up_to]).unwrap_or_default());
            }
            match err.error_len() {
                None => {
                    // Trailing incomplete UTF-8 sequence: keep those 1-3 bytes.
                    pending.drain(..valid_up_to);
                }
                Some(bad) => {
                    out.push('\u{FFFD}');
                    pending.drain(..valid_up_to + bad);
                }
            }
            out
        }
    }
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Strip ANSI CSI (`\x1b[...m`) and OSC (`\x1b]...\x07` / `\x1b\\`) escape
/// sequences and normalize `\r\n` -> `\n` so terminal tool output reads cleanly
/// in a GTK text buffer.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    // CSI: parameter bytes 0x30..=0x3F, intermediate 0x20..=0x2F,
                    // final byte 0x40..=0x7E.
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    // OSC terminated by BEL (\x07) or ST (\x1b\\).
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if c == '\r' {
            if chars.peek() != Some(&'\n') {
                out.push('\n');
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn streams_stdout_stderr_and_exit_code() {
        let mut stream = CommandStream::spawn("sh", "echo hello-out; echo hello-err >&2; exit 7");
        let mut stdout = String::new();
        let mut stderr = String::new();
        let mut exited = None;

        while let Some(ev) = stream.recv_blocking() {
            match ev {
                CommandEvent::Output {
                    kind: StreamKind::Stdout,
                    text,
                } => stdout.push_str(&text),
                CommandEvent::Output {
                    kind: StreamKind::Stderr,
                    text,
                } => stderr.push_str(&text),
                CommandEvent::Exited { code, cancelled } => exited = Some((code, cancelled)),
                CommandEvent::SpawnError(e) => panic!("unexpected spawn error: {e}"),
                CommandEvent::Truncated => {}
            }
        }
        stream.wait();

        assert_eq!(stdout.trim(), "hello-out");
        assert_eq!(stderr.trim(), "hello-err");
        assert_eq!(exited, Some((Some(7), false)));
        assert!(!stream.is_running());
    }

    #[test]
    fn strips_ansi_color_and_osc_sequences() {
        assert_eq!(
            strip_ansi("\x1b[1;32mCompiling\x1b[0m swaypplet\r\n\x1b]0;title\x07done"),
            "Compiling swaypplet\ndone"
        );
    }

    #[test]
    fn cancel_kills_long_running_child_immediately() {
        let mut stream = CommandStream::spawn("sh", "echo ready; sleep 60");
        // Wait until the shell has started and emitted its marker line.
        let first = stream.recv_blocking().expect("initial output");
        assert!(matches!(first, CommandEvent::Output { text, .. } if text.contains("ready")));
        let pid = stream.pid().expect("child pid recorded");
        assert!(process::is_alive(pid));

        let start = Instant::now();
        stream.cancel_and_wait();
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "cancellation should not wait for sleep 60"
        );
        assert!(!stream.is_running());
        assert!(
            !process::is_alive(pid),
            "child pid {pid} must be dead after cancel"
        );
    }

    #[test]
    fn cancel_kills_grandchild_processes_with_zero_orphans() {
        // Spawn a background grandchild (`sleep 60`) inside the shell and print
        // the grandchild PID before waiting on it. Without process-group kill,
        // killing only the shell would leave `sleep 60` alive as an orphan.
        let mut stream = CommandStream::spawn("sh", "sleep 60 & echo $!; wait");
        let mut buf = String::new();
        let grandchild_pid: u32 = loop {
            match stream.recv_blocking() {
                Some(CommandEvent::Output { text, .. }) => {
                    buf.push_str(&text);
                    if let Some(line) = buf.lines().next()
                        && let Ok(p) = line.trim().parse::<u32>()
                    {
                        break p;
                    }
                }
                other => panic!("expected grandchild pid on stdout, got {other:?}"),
            }
        };
        let shell_pid = stream.pid().expect("shell pid");
        assert!(process::is_alive(shell_pid), "shell should be alive");
        assert!(
            process::is_alive(grandchild_pid),
            "grandchild should be alive before cancel"
        );

        stream.cancel_and_wait();

        // Give the kernel a brief moment to settle grandchild exit after SIGKILL.
        let deadline = Instant::now() + Duration::from_secs(2);
        while (process::is_alive(shell_pid) || process::is_alive(grandchild_pid))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            !process::is_alive(shell_pid),
            "shell pid {shell_pid} leaked after cancel"
        );
        assert!(
            !process::is_alive(grandchild_pid),
            "grandchild pid {grandchild_pid} leaked as an orphan after cancel"
        );
    }

    #[test]
    fn dropping_command_stream_kills_child_and_grandchildren() {
        let stream = CommandStream::spawn("sh", "sleep 60 & echo $!; wait");
        let mut buf = String::new();
        let grandchild_pid: u32 = loop {
            match stream.recv_blocking() {
                Some(CommandEvent::Output { text, .. }) => {
                    buf.push_str(&text);
                    if let Some(line) = buf.lines().next()
                        && let Ok(p) = line.trim().parse::<u32>()
                    {
                        break p;
                    }
                }
                other => panic!("expected grandchild pid, got {other:?}"),
            }
        };
        let shell_pid = stream.pid().expect("shell pid");
        drop(stream);

        let deadline = Instant::now() + Duration::from_secs(2);
        while (process::is_alive(shell_pid) || process::is_alive(grandchild_pid))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            !process::is_alive(shell_pid),
            "shell pid {shell_pid} leaked after drop"
        );
        assert!(
            !process::is_alive(grandchild_pid),
            "grandchild pid {grandchild_pid} leaked as an orphan after drop"
        );
    }

    #[test]
    fn spawn_error_reports_cleanly() {
        let mut stream = CommandStream::spawn("/nonexistent/shell-binary-xyz", "echo hi");
        let ev = stream.recv_blocking();
        assert!(matches!(ev, Some(CommandEvent::SpawnError(_))));
        stream.wait();
        assert!(!stream.is_running());
    }
}
