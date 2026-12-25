//! Supervised locker child. Port of the old lockerSupervised shell script:
//! with ext-session-lock, a lock client that dies WITHOUT unlocking leaves
//! the compositor holding the lock with no surface (solid red, wedged), so a
//! crashed locker is always relaunched — that never reveals an unlocked
//! desktop, unlike NOT relaunching.
//!
//! `posture lock` exit codes: 0 only on a real unlock; 2 when the lock
//! could not be acquired at all (relaunching would spin — bail); 3 when it
//! refused, because no password could unlock (bail too: nothing is locked,
//! and it has said so in a notification); anything
//! else is a crash while locked (relaunch after re-powering outputs so the
//! new lock surface can commit; the lock-idle deadline blanks it later).
//!
//! Readiness: the child prints "LOCKED" on stdout once the compositor
//! confirms the lock; only that emits LockerUp. Time-based settle windows
//! are not a lock — suspend can freeze the cgroup mid-startup.
//!
//! Before a sleep the main loop holds unlocks ([`hold_unlock`]): the child is
//! told on stdin, and answers that it accepts none (LockerHeld) unless one had
//! begun (LockerUnlocking).
//!
//! No flock: idempotency is the main loop's `locker_active` flag — all lock
//! triggers (idle tier, logind Lock signal, before-sleep) land on the same
//! thread.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use posture_base_core::lock_pam;
use posture_base_core::lock_proto::{
    self, EXIT_NO_PAM, EXIT_UNAVAILABLE, EXIT_UNLOCKED, LockCmd, Said,
};

use super::Ev;

/// A locker spawned early, warmed, and parked on stdin waiting to be told to
/// lock.
///
/// The first GTK window a process presents costs ~880 ms, and for a locker
/// spawned at lock time that window is the lock screen (measured;
/// posture docs/LOCK_TRANSITION.md). Paying it while nothing is waiting
/// is the difference between a lock screen that appears in a second and one
/// that appears in a frame.
static ARMED: Mutex<Option<Child>> = Mutex::new(None);

/// The running locker's stdin, and whether unlocks are held. Together under
/// one lock, so a locker that starts while they are held is told too.
struct Line {
    stdin: Option<ChildStdin>,
    hold: bool,
}

static LINE: Mutex<Line> = Mutex::new(Line {
    stdin: None,
    hold: false,
});

impl Line {
    fn tell(&mut self, word: &str) {
        let Some(stdin) = self.stdin.as_mut() else {
            return;
        };
        if let Err(e) = writeln!(stdin, "{word}").and_then(|()| stdin.flush()) {
            // On its way out: its exit says the rest.
            log::info!("lock: locker did not take {word}: {e}");
        }
    }
}

fn line() -> std::sync::MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tell the locker to accept no unlock, or to accept them again. A locker
/// started later is told when it starts.
pub fn hold_unlock(hold: bool) {
    let mut line = line();
    line.hold = hold;
    line.tell(if hold {
        lock_proto::HOLD
    } else {
        lock_proto::FREE
    });
}

/// The program whose `lock` is the locker. The idle manager runs as
/// `posture-idle`, which has no lock screen in it (it does not link GTK):
/// the one beside it does. Run as `posture idle` it is this program.
fn posture_exe() -> std::io::Result<PathBuf> {
    std::env::current_exe().map(beside_idle)
}

/// `exe` itself, or `posture` next to it when `exe` is `posture-idle`
/// (`.posture-idle-wrapped` inside the Nix package's wrapper).
fn beside_idle(exe: PathBuf) -> PathBuf {
    let idle = exe
        .file_name()
        .is_some_and(|n| n.to_string_lossy().contains("posture-idle"));
    if idle {
        exe.with_file_name("posture")
    } else {
        exe
    }
}

/// Spawn the next locker now and let it warm up. Idempotent: an armed child
/// that is still alive is left alone.
pub fn prewarm() {
    let exe = match posture_exe() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("lock: prewarm skipped, no path to posture: {e}");
            return;
        }
    };
    let mut slot = match ARMED.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    if let Some(child) = slot.as_mut()
        && matches!(child.try_wait(), Ok(None))
    {
        return;
    }
    match Command::new(&exe)
        .arg("lock")
        .env(lock_proto::ENV_WAIT, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(child) => {
            log::info!("lock: locker pre-warming (pid {})", child.id());
            *slot = Some(child);
        }
        // Non-fatal in every case: a lock with no armed child spawns one cold,
        // which is exactly the old behaviour.
        Err(e) => log::warn!("lock: prewarm spawn failed: {e}"),
    }
}

/// Take the armed child if there is one and it is still alive.
fn take_armed() -> Option<Child> {
    let mut slot = match ARMED.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    let mut child = slot.take()?;
    match child.try_wait() {
        // Parked and healthy.
        Ok(None) => Some(child),
        // Died while parked. Nothing to salvage; the caller spawns cold.
        Ok(Some(status)) => {
            log::warn!("lock: pre-warmed locker died while parked ({status})");
            None
        }
        Err(e) => {
            log::warn!("lock: could not check pre-warmed locker: {e}");
            None
        }
    }
}

pub fn start(ev: Sender<Ev>, reason: &'static str) {
    std::thread::Builder::new()
        .name("idle-locker".into())
        .spawn(move || supervise(ev, reason))
        .expect("spawn idle-locker thread");
}

fn supervise(ev: Sender<Ev>, reason: &'static str) {
    prewarm_fprintd();

    let exe = match posture_exe() {
        Ok(p) => p,
        Err(e) => {
            log::error!("lock: no path to posture: {e}");
            let _ = ev.send(Ev::LockerGone { rc: -1 });
            return;
        }
    };

    // The armed child is used once. A relaunch after a crash spawns cold: it
    // is the rare path, and warming there would mean holding a spare process
    // for a case that should not happen.
    let mut armed = take_armed();
    // Suppressed on the sleep path (the deferral would be charged straight to
    // the logind inhibitor window) and on every relaunch (the compositor is
    // already holding an abandoned lock, whose backdrop is opaque and pinned,
    // so a ramp would be ignored anyway).
    let mut relaunch = false;

    loop {
        let fade = !relaunch && reason != "sleep";
        let mut child = match armed.take() {
            Some(mut child) => {
                // The reason cannot ride on the environment of a process that
                // was spawned before anybody knew it.
                let cmd = LockCmd {
                    reason: reason.to_string(),
                    fade,
                };
                let sent = child
                    .stdin
                    .as_mut()
                    .ok_or_else(|| std::io::Error::other("no stdin pipe"))
                    .and_then(|stdin| {
                        writeln!(stdin, "{}", cmd.format()).and_then(|()| stdin.flush())
                    });
                match sent {
                    Ok(()) => child,
                    Err(e) => {
                        log::warn!("lock: could not command pre-warmed locker: {e}");
                        let _ = child.kill();
                        let _ = child.wait();
                        continue;
                    }
                }
            }
            None => match cold(&exe, reason, fade, relaunch).spawn() {
                Ok(c) => c,
                Err(e) => {
                    log::error!("lock: failed to spawn locker: {e}");
                    let _ = ev.send(Ev::LockerGone { rc: -1 });
                    return;
                }
            },
        };

        // Readiness handshake: the child prints "LOCKED" on stdout once the
        // compositor confirms the lock (ext-session-lock `locked` event).
        // Only that emits LockerUp — a merely-alive child proves nothing (a
        // suspend freeze can land before its lock request is even sent).
        // Reading to EOF keeps the pipe from ever blocking the child.
        {
            let mut line = line();
            line.stdin = child.stdin.take();
            if line.hold {
                line.tell(lock_proto::HOLD);
            }
        }
        // Where this child's word stops counting: what it printed last must
        // not be taken for the next one's.
        let retired = Arc::new(Mutex::new(false));
        let (read_all, all_read) = std::sync::mpsc::channel::<()>();
        if let Some(out) = child.stdout.take() {
            let ev = ev.clone();
            let retired = retired.clone();
            std::thread::Builder::new()
                .name("idle-locker-ready".into())
                .spawn(move || {
                    // Dropped at the end of the pipe, which is what says so.
                    let _read_all = read_all;
                    for line in std::io::BufReader::new(out).lines() {
                        let Ok(line) = line else { break };
                        let said = match Said::parse(&line) {
                            Some(Said::Locked) => Ev::LockerUp,
                            Some(Said::Unlocking) => Ev::LockerUnlocking,
                            Some(Said::Held) => Ev::LockerHeld,
                            None => continue,
                        };
                        let retired = retired.lock().unwrap_or_else(|e| e.into_inner());
                        if *retired {
                            break;
                        }
                        let _ = ev.send(said);
                    }
                })
                .expect("spawn idle-locker-ready thread");
        }

        let rc = match child.wait() {
            Ok(st) => st.code().unwrap_or(1), // killed by signal = crash
            Err(e) => {
                log::error!("lock: wait failed: {e}");
                1
            }
        };
        line().stdin = None;
        // Its last lines go ahead of its exit. Bounded: something it spawned
        // may still hold the pipe open.
        let _ = all_read.recv_timeout(Duration::from_millis(200));
        *retired.lock().unwrap_or_else(|e| e.into_inner()) = true;
        if is_final(rc) {
            let _ = ev.send(Ev::LockerGone { rc });
            return;
        }
        relaunch = true;
        let _ = ev.send(Ev::LockerCrashed);
        log::warn!("lock: locker died rc={rc} while locked — re-powering, relaunching");
        let _ = Command::new("swaymsg")
            .args(["-q", "output", "*", "power", "on"])
            .status();
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Whether a locker that exited with `rc` left nothing to relaunch for: it
/// unlocked, or it never locked and would not the next time either.
fn is_final(rc: i32) -> bool {
    matches!(rc, EXIT_UNLOCKED | EXIT_UNAVAILABLE | EXIT_NO_PAM)
}

/// A locker that locks at once. `takeover`: it replaces one that died, whose
/// lock the compositor still holds, so it must not refuse.
fn cold(exe: &Path, reason: &str, fade: bool, takeover: bool) -> Command {
    let mut cmd = Command::new(exe);
    cmd.arg("lock")
        .env(lock_proto::ENV_REASON, reason)
        .env(lock_proto::ENV_FADE, if fade { "1" } else { "0" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if takeover {
        cmd.env(lock_proto::ENV_TAKEOVER, "1");
    }
    cmd
}

/// Say when the session starts that it cannot lock, rather than at the first
/// lock, when nobody may be looking. The notification service starts with
/// the session too, so it gets a minute to appear.
pub fn warn_without_pam() {
    if lock_pam::present() {
        return;
    }
    log::error!("lock: {}", lock_pam::missing_text());
    std::thread::spawn(|| {
        for _ in 0..20 {
            if lock_pam::notify_missing(Duration::from_secs(1)) {
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// Pre-warm fprintd so the sensor is bound before the locker asks for it.
/// fprintd is D-Bus activated and exits ~30 s after last use; without this
/// the first fingerprint tap after an idle lock eats a cold-start miss.
fn prewarm_fprintd() {
    let ok = zbus::blocking::Connection::system()
        .and_then(|conn| {
            conn.call_method(
                Some("net.reactivated.Fprint"),
                "/net/reactivated/Fprint/Manager",
                Some("net.reactivated.Fprint.Manager"),
                "GetDefaultDevice",
                &(),
            )
        })
        .is_ok();
    if ok {
        log::info!("lock: fprintd pre-warm OK");
    } else {
        log::warn!("lock: fprintd pre-warm failed (non-fatal)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_locker_that_died_is_started_again() {
        for rc in [EXIT_UNLOCKED, EXIT_UNAVAILABLE, EXIT_NO_PAM] {
            assert!(is_final(rc), "{rc}");
        }
        for rc in [lock_proto::EXIT_ERROR, 101, 134] {
            assert!(!is_final(rc), "{rc}");
        }
    }

    #[test]
    fn a_replacement_is_told_that_the_screen_is_locked_already() {
        let told = |takeover| {
            cold(Path::new("posture"), "idle", true, takeover)
                .get_envs()
                .any(|(k, _)| k == lock_proto::ENV_TAKEOVER)
        };
        assert!(told(true));
        assert!(!told(false));
    }

    #[test]
    fn the_locker_is_the_program_with_the_lock_screen() {
        let of = |exe: &str| beside_idle(PathBuf::from(exe)).display().to_string();
        assert_eq!(of("/s/bin/posture-idle"), "/s/bin/posture");
        assert_eq!(of("/s/bin/.posture-idle-wrapped"), "/s/bin/posture");
        // `posture idle` that could not exec the other binary.
        assert_eq!(of("/s/bin/.posture-wrapped"), "/s/bin/.posture-wrapped");
        assert_eq!(of("/t/debug/posture"), "/t/debug/posture");
    }
}
