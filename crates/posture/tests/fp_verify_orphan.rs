//! `posture fp-verify` against the pipe pam_race gives it.
//!
//! The real binary, with a scripted system bus: a socket that accepts the
//! connection and never answers, so the process waits as it does on a reader
//! nobody touches. No fprintd and no real bus is involved.

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Ends the child when a test fails, so the test leaks no process itself.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills two descriptors, owned here from then on.
    unsafe {
        assert_eq!(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC), 0);
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    }
}

fn start(name: &str, write: OwnedFd) -> (Reaped, UnixListener) {
    let sock = std::env::temp_dir().join(format!("pstr-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let bus = UnixListener::bind(&sock).expect("bind the scripted bus");
    let fd = write.as_raw_fd();
    let mut cmd =
        Command::new(std::env::var_os("CARGO_BIN_EXE_posture").expect("run through cargo"));
    // Leaves the home of whoever runs the tests alone (paths::adopt_former_name).
    cmd.env("PSTR_SESSION", "test");
    cmd.args(["fp-verify", "nobody"])
        .env(
            "DBUS_SYSTEM_BUS_ADDRESS",
            format!("unix:path={}", sock.display()),
        )
        .env("PAM_RACE_FP_FD", fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: fcntl is async-signal-safe. As pam_race does: only the write
    // end rides through exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = Reaped(cmd.spawn().expect("start fp-verify"));
    // Connected: it is past its start and waiting on the bus.
    bus.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match bus.accept() {
            Ok((conn, _)) => {
                // Held open for the life of the test process.
                std::mem::forget(conn);
                break;
            }
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => panic!("fp-verify never reached the bus: {e}"),
        }
    }
    let _ = std::fs::remove_file(&sock);
    (child, bus)
}

/// polkit's helper is SIGKILLed on cancel, so pam_race cleans nothing up, and
/// the kernel drops the parent-death signal when a setuid program execs. The
/// closed pipe is all that is left to say the prompt is gone.
#[test]
fn it_ends_when_the_prompt_dies() {
    let (read, write) = pipe();
    let (mut child, _bus) = start("fp-orphan", write);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "it must keep waiting while the prompt is up"
    );

    drop(read);

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(!status.success(), "a dead prompt is never a match");
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("fp-verify outlived the prompt that started it");
}

/// The other direction: pam_race reads the pipe's end of file as the exit.
#[test]
fn the_pipe_reaches_end_of_file_when_it_exits() {
    let (read, write) = pipe();
    let (mut child, _bus) = start("fp-eof", write);
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let mut rest = Vec::new();
    std::fs::File::from(read).read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty(), "nothing armed, so no ready byte");
}
