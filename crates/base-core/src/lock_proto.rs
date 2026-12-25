//! The protocol between the idle supervisor (`idle::locker`) and the locker
//! it runs (`posture lock`): a few lines each way, a handful of environment
//! variables and four exit codes. Both ends read them from here, so neither
//! can drift from the other.
//!
//! A pre-warmed locker is spawned with [`ENV_WAIT`], prints [`READY`] once
//! its first window has been paid for, and parks on stdin until the
//! supervisor writes a [`LockCmd`]. A locker spawned cold gets the same
//! facts from [`ENV_REASON`] and [`ENV_FADE`] instead. Either way it prints
//! [`LOCKED`] once the compositor has confirmed the lock, and exits with one
//! of the codes below.
//!
//! Before the machine sleeps the supervisor writes [`HOLD`], and the locker
//! answers [`HELD`]: no unlock has begun, and none will until [`FREE`]. A
//! locker whose unlock had already begun has said [`UNLOCKING`] instead, and
//! never says `HELD`. One of the two always answers, from the one thread that
//! decides, so the machine cannot sleep on a lock that is on its way out.

/// Set on a pre-warmed locker: warm up, then wait for a [`LockCmd`] on stdin.
pub const ENV_WAIT: &str = "POSTURE_LOCK_WAIT";
/// Why a cold-spawned locker is locking: `idle`, `manual`, `sleep`, ...
pub const ENV_REASON: &str = "POSTURE_LOCK_REASON";
/// `0` suppresses a cold-spawned locker's cross-fade; anything else keeps it.
pub const ENV_FADE: &str = "POSTURE_LOCK_FADE";
/// Set on a locker that replaces one that died: the compositor still holds
/// that one's lock, so the screen is locked whatever this one does.
pub const ENV_TAKEOVER: &str = "POSTURE_LOCK_TAKEOVER";
/// The reason that says the same of a lock from before the idle manager
/// started.
pub const RECOVER_REASON: &str = "recover";

/// The pre-warmed locker has paid for its first window.
pub const READY: &str = "READY";
/// The compositor confirmed the lock. Only this counts as locked.
pub const LOCKED: &str = "LOCKED";
/// An unlock was accepted: the lock is on its way out.
pub const UNLOCKING: &str = "UNLOCKING";
/// The answer to [`HOLD`]: nothing unlocks this lock until [`FREE`].
pub const HELD: &str = "HELD";

/// Supervisor to a running locker: accept no unlock, the machine is about to
/// sleep.
pub const HOLD: &str = "HOLD";
/// Supervisor to a running locker: the machine is awake, unlocks count again.
pub const FREE: &str = "FREE";

/// Clean unlock: successful auth, or the compositor ended the lock.
pub const EXIT_UNLOCKED: i32 = 0;
/// Anything else, crash-ish. The supervisor relaunches.
pub const EXIT_ERROR: i32 = 1;
/// Lock unavailable: protocol unsupported, or another client holds it.
/// Relaunching would spin.
pub const EXIT_UNAVAILABLE: i32 = 2;
/// Refused: the PAM service is missing (`lock_pam`), so no password could
/// have ended the lock. The session is not locked, and relaunching would spin.
pub const EXIT_NO_PAM: i32 = 3;

/// Reason given when the command or the environment named none.
pub const UNKNOWN_REASON: &str = "unknown";

/// The `LOCK <reason> [nofade]` line the supervisor writes to a pre-warmed
/// locker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockCmd {
    pub reason: String,
    pub fade: bool,
}

impl LockCmd {
    /// The line, without its newline.
    pub fn format(&self) -> String {
        let suffix = if self.fade { "" } else { " nofade" };
        format!("LOCK {}{suffix}", self.reason)
    }

    /// Read a line the supervisor wrote. Lenient on purpose: whatever
    /// arrives, the locker locks, because a lock screen that refused a
    /// malformed command would leave the session open. The first word is
    /// skipped unread, a missing reason is [`UNKNOWN_REASON`], and `nofade`
    /// counts anywhere after the reason.
    pub fn parse(line: &str) -> Self {
        let mut words = line.split_whitespace();
        let _ = words.next(); // "LOCK"
        let reason = words.next().unwrap_or("");
        let fade = !words.any(|w| w == "nofade");
        Self {
            reason: if reason.is_empty() {
                UNKNOWN_REASON.into()
            } else {
                reason.into()
            },
            fade,
        }
    }
}

/// What a running locker tells its supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    Locked,
    Unlocking,
    Held,
}

impl Said {
    /// Read a line the locker printed. `None` for [`READY`] and for anything
    /// else that ends up on its stdout.
    pub fn parse(line: &str) -> Option<Self> {
        match line.trim() {
            LOCKED => Some(Self::Locked),
            UNLOCKING => Some(Self::Unlocking),
            HELD => Some(Self::Held),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_survives_the_pipe() {
        for cmd in [
            LockCmd {
                reason: "idle".into(),
                fade: true,
            },
            LockCmd {
                reason: "sleep".into(),
                fade: false,
            },
        ] {
            assert_eq!(LockCmd::parse(&format!("{}\n", cmd.format())), cmd);
        }
    }

    #[test]
    fn the_wire_format_is_what_older_lockers_read() {
        let cmd = LockCmd {
            reason: "switch".into(),
            fade: false,
        };
        assert_eq!(cmd.format(), "LOCK switch nofade");
    }

    #[test]
    fn a_bare_command_still_locks() {
        assert_eq!(
            LockCmd::parse("LOCK\n"),
            LockCmd {
                reason: UNKNOWN_REASON.into(),
                fade: true
            }
        );
        assert_eq!(LockCmd::parse("").reason, UNKNOWN_REASON);
    }

    #[test]
    fn only_the_locked_line_confirms_the_lock() {
        assert_eq!(Said::parse("LOCKED"), Some(Said::Locked));
        assert_eq!(Said::parse("  LOCKED \n"), Some(Said::Locked));
        assert_eq!(Said::parse(UNLOCKING), Some(Said::Unlocking));
        assert_eq!(Said::parse(HELD), Some(Said::Held));
        assert_eq!(Said::parse(READY), None);
        assert_eq!(Said::parse("NOT LOCKED"), None);
    }
}
