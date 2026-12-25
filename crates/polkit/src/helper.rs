//! The two ways to reach `polkit-agent-helper-1`, and the lines it speaks.
//!
//! The helper is a small root program shipped by polkit that performs the
//! actual PAM conversation. It's the trusted boundary that lets an
//! unprivileged agent (us) authenticate the user without ever touching
//! libpam ourselves — fingerprint, password, hardware tokens all flow
//! through whatever PAM stack the host has configured.
//!
//! ## Getting one
//!
//! - **Spawned.** The helper is setuid root: `polkit-agent-helper-1
//!   <username>`, over its stdin and stdout. Used wherever there is such a
//!   helper, because its pid is known, which is what pam_race and faced are
//!   joined to the card by (`lib.rs`).
//! - **The socket.** polkit 127 can install the helper without root rights.
//!   systemd then listens on [`SOCKET`] and starts one, as root, for each
//!   connection (polkit's `polkit-agent-helper.socket`; the client side is
//!   `polkit_agent_session_initiate`). The first line is `<username>\n`, which
//!   stands in for the argument. polkitd checks the caller by the socket's
//!   peer, so this process has to connect itself and stay alive.
//!
//! ## Wire protocol
//!
//! The same both ways from here on. We write `<cookie>\n`, then it streams
//! lines until it exits:
//! - `PAM_PROMPT_ECHO_OFF <prompt>` — expect a hidden response (password)
//! - `PAM_PROMPT_ECHO_ON  <prompt>` — expect a visible response
//! - `PAM_ERROR_MSG       <msg>`    — error to display
//! - `PAM_TEXT_INFO       <msg>`    — info to display ("Place finger on
//!   fingerprint reader" comes through here)
//! - `SUCCESS`                      — auth succeeded; helper has already
//!   called AuthenticationAgentResponse2 on the polkit authority
//! - `FAILURE`                      — auth failed; helper exits
//!
//! The text is escaped with `g_strescape`, so every byte outside ASCII is an
//! octal escape ([`unescape`]). We respond to PROMPT lines by writing
//! `<response>\n`.

use std::io::Write;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

#[derive(Debug, Clone)]
pub enum HelperEvent {
    /// Hidden prompt — typically the password.
    PromptEchoOff(String),
    /// Visible prompt — uncommon but supported (e.g. one-time codes).
    PromptEchoOn(String),
    /// PAM error line, surfaced to the user in red.
    Error(String),
    /// PAM informational line. Fingerprint hints arrive here, e.g.
    /// "Place finger on fingerprint reader".
    Info(String),
    /// Authentication succeeded. The helper has already informed polkit.
    Success,
    /// Authentication failed. The helper is about to exit.
    Failure,
}

/// Locations to look for `polkit-agent-helper-1`. Override with the env
/// var `POSTURE_POLKIT_HELPER` for development.
const HELPER_PATHS: &[&str] = &[
    "/run/wrappers/bin/polkit-agent-helper-1", // NixOS setuid wrapper
    "/usr/lib/polkit-1/polkit-agent-helper-1", // Arch, Debian
    "/usr/libexec/polkit-1/polkit-agent-helper-1", // Fedora, RHEL
    "/usr/lib/polkit-agent/polkit-agent-helper-1", // Older layouts
];

/// Where systemd listens for agents when the helper is not setuid.
const SOCKET: &str = "/run/polkit/agent-helper.socket";

/// Which helper to use.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Spawn(String),
    Socket,
}

/// A helper with root rights first, then the socket. A helper without either
/// is still started: it says what is wrong with it, and the card shows that.
fn route(
    named: Option<String>,
    paths: &[&str],
    exists: impl Fn(&str) -> bool,
    is_setuid: impl Fn(&str) -> bool,
    socket: bool,
) -> Option<Route> {
    if named.is_some() {
        return named.map(Route::Spawn);
    }
    let first = |test: &dyn Fn(&str) -> bool| {
        paths
            .iter()
            .find(|p| test(p))
            .map(|p| Route::Spawn(p.to_string()))
    };
    first(&is_setuid)
        .or(socket.then_some(Route::Socket))
        .or_else(|| first(&exists))
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

/// Whether running `path` gives a root process.
fn is_setuid_root(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o4000 != 0)
}

/// The helper `POSTURE_POLKIT_HELPER` names, if it exists.
fn named_helper() -> Option<String> {
    if let Ok(p) = std::env::var("POSTURE_POLKIT_HELPER") {
        if Path::new(&p).exists() {
            return Some(p);
        }
        log::warn!(
            "POSTURE_POLKIT_HELPER points to non-existent path: {p}; \
             falling back to defaults"
        );
    }
    None
}

/// What the conversation runs over.
enum Conn {
    Child(Child),
    Socket(UnixStream),
}

pub struct Helper {
    conn: Conn,
    stdout_fd: RawFd,
    stdout_buf: Vec<u8>,
}

impl Helper {
    /// Start a helper for `username`, by whichever way this system has.
    pub fn start(username: &str, cookie: &str) -> std::io::Result<Self> {
        let route = route(
            named_helper(),
            HELPER_PATHS,
            exists,
            is_setuid_root,
            exists(SOCKET),
        );
        match route {
            Some(Route::Spawn(path)) => Self::spawn(&path, username, cookie),
            Some(Route::Socket) => Self::connect(Path::new(SOCKET), username, cookie)
                .map_err(|e| std::io::Error::new(e.kind(), format!("{SOCKET}: {e}"))),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "polkit-agent-helper-1 not found in known locations \
                 (set POSTURE_POLKIT_HELPER to override)",
            )),
        }
    }

    /// Have systemd start a helper on the other end of `socket`, and send it
    /// `username` and `cookie`.
    fn connect(socket: &Path, username: &str, cookie: &str) -> std::io::Result<Self> {
        log::debug!("connecting to polkit helper socket for {username}");
        let mut stream = UnixStream::connect(socket)?;
        stream.write_all(format!("{username}\n{cookie}\n").as_bytes())?;
        // Read from the GTK main loop, which must never stall. What is
        // written later is one short line at a time.
        stream.set_nonblocking(true)?;
        Ok(Helper {
            stdout_fd: stream.as_raw_fd(),
            conn: Conn::Socket(stream),
            stdout_buf: Vec::with_capacity(256),
        })
    }

    /// Spawn the helper at `path` for `username` and write `cookie` to its
    /// stdin.
    fn spawn(path: &str, username: &str, cookie: &str) -> std::io::Result<Self> {
        log::debug!("spawning polkit helper: {path} {username}");

        let mut child = Command::new(path)
            .arg(username)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        // The helper expects the cookie as the very first line on stdin.
        if let Some(stdin) = child.stdin.as_mut() {
            stdin.write_all(cookie.as_bytes())?;
            stdin.write_all(b"\n")?;
            stdin.flush()?;
        }

        // Make stdout non-blocking so we can drain it from the GTK main
        // loop without ever stalling.
        let stdout_fd = child
            .stdout
            .as_ref()
            .ok_or_else(|| std::io::Error::other("polkit helper stdout not piped"))?
            .as_raw_fd();
        unsafe {
            let flags = libc::fcntl(stdout_fd, libc::F_GETFL);
            if flags >= 0 {
                libc::fcntl(stdout_fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }

        Ok(Helper {
            conn: Conn::Child(child),
            stdout_fd,
            stdout_buf: Vec::with_capacity(256),
        })
    }

    /// Raw fd of the helper's stdout — used to register a glib watch.
    pub fn stdout_raw_fd(&self) -> RawFd {
        self.stdout_fd
    }

    /// The helper's pid. It is the process pam_race runs in for `pkexec`, so
    /// it is what a `begin` on the agent socket and a faced announce carry,
    /// and the key the orchestrator joins them to this session on. `None`
    /// over the socket, whose peer is systemd: polkit's unit keeps that
    /// helper out of `$XDG_RUNTIME_DIR`, so no pam_race reports from it.
    pub fn pid(&self) -> Option<u32> {
        match &self.conn {
            Conn::Child(child) => Some(child.id()),
            Conn::Socket(_) => None,
        }
    }

    /// Drain stdout into the line buffer and emit complete-line events.
    /// The boolean is `true` when the helper has closed stdout (EOF).
    pub fn read_events(&mut self) -> (Vec<HelperEvent>, bool) {
        let mut events = Vec::new();
        let mut chunk = [0u8; 1024];
        let mut eof = false;

        loop {
            let n =
                unsafe { libc::read(self.stdout_fd, chunk.as_mut_ptr() as *mut _, chunk.len()) };
            if n == 0 {
                eof = true;
                break;
            }
            if n < 0 {
                let err = std::io::Error::last_os_error();
                match err.kind() {
                    std::io::ErrorKind::WouldBlock => break,
                    std::io::ErrorKind::Interrupted => continue,
                    _ => {
                        log::warn!("polkit helper stdout read error: {err}");
                        eof = true;
                        break;
                    }
                }
            }
            self.stdout_buf.extend_from_slice(&chunk[..n as usize]);
        }

        while let Some(pos) = self.stdout_buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.stdout_buf.drain(..=pos).collect();
            let trimmed = String::from_utf8_lossy(&line[..line.len() - 1])
                .trim_end_matches('\r')
                .to_string();
            if let Some(event) = parse_line(&trimmed) {
                log::debug!("polkit helper -> {trimmed}");
                events.push(event);
            } else if !trimmed.is_empty() {
                log::debug!("polkit helper (unparsed) -> {trimmed}");
            }
        }

        (events, eof)
    }

    /// Send a response line back to the helper.
    pub fn send_response(&mut self, response: &str) -> std::io::Result<()> {
        let out: &mut dyn Write = match &mut self.conn {
            Conn::Child(child) => match child.stdin.as_mut() {
                Some(stdin) => stdin,
                None => return Ok(()),
            },
            Conn::Socket(stream) => stream,
        };
        out.write_all(response.as_bytes())?;
        out.write_all(b"\n")?;
        out.flush()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // The socket closes with the stream, which is all polkit's own agent
        // does: the helper is root's and not ours to kill. It leaves at its
        // next read or write.
        let Conn::Child(child) = &mut self.conn else {
            return;
        };
        let _ = child.kill();
        // Don't block the GTK main thread on reaping: the SUID helper can
        // sit in uninterruptible PAM/fingerprint I/O even after SIGKILL.
        // Reap inline only if it's already gone; otherwise hand the zombie
        // to a detached reaper thread.
        match child.try_wait() {
            Ok(Some(_)) => {}
            _ => {
                let pid = child.id() as libc::pid_t;
                std::thread::spawn(move || unsafe {
                    let mut status: libc::c_int = 0;
                    libc::waitpid(pid, &mut status, 0);
                });
            }
        }
    }
}

/// Undo `g_strescape`, the way `g_strcompress` does for polkit's own agent.
fn unescape(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes().peekable();
    while let Some(b) = bytes.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match bytes.next() {
            Some(d @ b'0'..=b'7') => {
                let mut n = u32::from(d - b'0');
                for _ in 0..2 {
                    let Some(d) = bytes.next_if(|d| (b'0'..=b'7').contains(d)) else {
                        break;
                    };
                    n = n * 8 + u32::from(d - b'0');
                }
                out.push(n as u8);
            }
            Some(b'b') => out.push(8),
            Some(b'f') => out.push(12),
            Some(b'n') => out.push(b'\n'),
            Some(b'r') => out.push(b'\r'),
            Some(b't') => out.push(b'\t'),
            Some(b'v') => out.push(11),
            Some(other) => out.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_line(line: &str) -> Option<HelperEvent> {
    if let Some(rest) = line.strip_prefix("PAM_PROMPT_ECHO_OFF ") {
        Some(HelperEvent::PromptEchoOff(unescape(rest)))
    } else if let Some(rest) = line.strip_prefix("PAM_PROMPT_ECHO_ON ") {
        Some(HelperEvent::PromptEchoOn(unescape(rest)))
    } else if let Some(rest) = line.strip_prefix("PAM_ERROR_MSG ") {
        Some(HelperEvent::Error(unescape(rest)))
    } else if let Some(rest) = line.strip_prefix("PAM_TEXT_INFO ") {
        Some(HelperEvent::Info(unescape(rest)))
    } else if line == "SUCCESS" {
        Some(HelperEvent::Success)
    } else if line == "FAILURE" {
        Some(HelperEvent::Failure)
    } else {
        None
    }
}

/// Heuristic: does this PAM info line refer to the fingerprint reader?
///
/// Info lines only. It used to be applied to prompts as well, and pam_race's
/// own prompt ("Password, finger or face for meros: ") matched it, so the one
/// line that asks for the password was being read as a reader hint. A prompt
/// is a prompt; only pam_fprintd's `PAM_TEXT_INFO` chatter needs classifying.
pub fn is_fingerprint_hint(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("finger")
        || lower.contains("swipe")
        || lower.contains("touch the sensor")
        || lower.contains("fprint")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_helper_line_maps_to_its_event() {
        assert!(matches!(
            parse_line("PAM_PROMPT_ECHO_OFF Password: "),
            Some(HelperEvent::PromptEchoOff(p)) if p == "Password: "
        ));
        assert!(matches!(
            parse_line("PAM_PROMPT_ECHO_ON Code:"),
            Some(HelperEvent::PromptEchoOn(p)) if p == "Code:"
        ));
        assert!(matches!(
            parse_line("PAM_ERROR_MSG Account locked"),
            Some(HelperEvent::Error(m)) if m == "Account locked"
        ));
        assert!(matches!(
            parse_line("PAM_TEXT_INFO Place your finger on the reader"),
            Some(HelperEvent::Info(m)) if m == "Place your finger on the reader"
        ));
        assert!(matches!(parse_line("SUCCESS"), Some(HelperEvent::Success)));
        assert!(matches!(parse_line("FAILURE"), Some(HelperEvent::Failure)));
    }

    #[test]
    fn a_line_that_only_looks_like_a_verdict_is_ignored() {
        // The verdicts are whole lines: anything around them is noise, never
        // a success.
        assert!(parse_line("SUCCESS ").is_none());
        assert!(parse_line(" SUCCESS").is_none());
        assert!(parse_line("success").is_none());
        assert!(parse_line("").is_none());
        // A prefix with no separating space is not that prefix.
        assert!(parse_line("PAM_PROMPT_ECHO_OFF").is_none());
    }

    const SUID: &str = "/run/wrappers/bin/polkit-agent-helper-1";
    const PLAIN: &str = "/usr/lib/polkit-1/polkit-agent-helper-1";

    /// The route on a system with these helpers, setuid or not, and maybe the
    /// socket.
    fn on(plain: &[&str], setuid: &[&str], socket: bool) -> Option<Route> {
        route(
            None,
            &[SUID, PLAIN],
            |p| plain.contains(&p) || setuid.contains(&p),
            |p| setuid.contains(&p),
            socket,
        )
    }

    #[test]
    fn a_helper_with_root_rights_is_spawned_with_or_without_a_socket() {
        let suid = Some(Route::Spawn(SUID.into()));
        assert_eq!(on(&[], &[SUID], false), suid);
        assert_eq!(on(&[PLAIN], &[SUID], true), suid);
        // Wherever it is in the list.
        assert_eq!(
            on(&[SUID], &[PLAIN], true),
            Some(Route::Spawn(PLAIN.into()))
        );
    }

    #[test]
    fn without_root_rights_the_socket_is_used() {
        assert_eq!(on(&[PLAIN], &[], true), Some(Route::Socket));
        assert_eq!(on(&[], &[], true), Some(Route::Socket));
        // No socket either: the helper itself says what is wrong.
        assert_eq!(on(&[PLAIN], &[], false), Some(Route::Spawn(PLAIN.into())));
        assert_eq!(on(&[], &[], false), None);
    }

    #[test]
    fn a_named_helper_wins() {
        let named = route(Some("/tmp/h".into()), &[SUID], |_| true, |_| true, true);
        assert_eq!(named, Some(Route::Spawn("/tmp/h".into())));
    }

    #[test]
    fn a_conversation_over_the_socket() {
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixListener;

        let path = std::env::temp_dir().join(format!("pstr-polkit-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        // polkit's helper, as `--socket-activated` runs it.
        let served = std::thread::spawn(move || {
            let (mut out, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(out.try_clone().unwrap()).lines();
            let mut next = || lines.next().unwrap().unwrap();
            let (user, cookie) = (next(), next());
            out.write_all(b"PAM_PROMPT_ECHO_OFF L\\303\\266senord: \n")
                .unwrap();
            let password = next();
            out.write_all(b"SUCCESS\n").unwrap();
            [user, cookie, password]
        });

        let mut helper = Helper::connect(&path, "robin", "1-abc").unwrap();
        assert_eq!(helper.pid(), None);
        let wait = |helper: &mut Helper| {
            let mut fd = libc::pollfd {
                fd: helper.stdout_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            assert_eq!(unsafe { libc::poll(&mut fd, 1, 5000) }, 1);
            helper.read_events()
        };
        let (events, eof) = wait(&mut helper);
        assert!(!eof);
        assert!(
            matches!(&events[..], [HelperEvent::PromptEchoOff(p)] if p == "Lösenord: "),
            "{events:?}"
        );
        helper.send_response("hunter2").unwrap();
        let (mut events, mut eof) = wait(&mut helper);
        while !eof {
            let more = wait(&mut helper);
            events.extend(more.0);
            eof = more.1;
        }
        assert!(matches!(&events[..], [HelperEvent::Success]), "{events:?}");
        assert_eq!(served.join().unwrap(), ["robin", "1-abc", "hunter2"]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn escaped_text_reads_as_it_was_written() {
        assert_eq!(unescape("Password: "), "Password: ");
        assert_eq!(unescape(r"L\303\266senord"), "Lösenord");
        assert_eq!(unescape(r#"a \"b\" \\ c\td"#), "a \"b\" \\ c\td");
        // Three digits at most, and a cut-off escape is dropped.
        assert_eq!(unescape(r"\0601"), "01");
        assert_eq!(unescape("x\\"), "x");
    }

    #[test]
    fn fingerprint_chatter_is_recognised() {
        for line in [
            "Place your finger on the fingerprint reader",
            "Swipe your right index finger across the fingerprint reader",
            "Please touch the sensor again",
            "fprintd: device busy",
        ] {
            assert!(is_fingerprint_hint(line), "{line}");
        }
    }

    #[test]
    fn other_info_lines_are_not_reader_hints() {
        assert!(!is_fingerprint_hint("Your password will expire in 3 days"));
        assert!(!is_fingerprint_hint(""));
    }
}
