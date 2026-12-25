//! Quality: problem reports and crashes, kept on this computer.
//!
//! ```text
//!   posture report ──→ card ──→ reports/report-<time>/
//!   OnFailure=posture-crash-report ──→ reports/crash-<signature>/
//!   the memcheck, before a restart ──→ reports/leak-<signature>/
//!                                      the same one again: "seen N times"
//!   Settings → Quality: open, copy the path, delete
//! ```
//!
//! Nothing here talks to a network or starts a program that does. A log line
//! and a screenshot hold whatever was on the machine, so a report leaves it
//! only when the user takes it somewhere. An agent on this machine is
//! given the folder's path.

pub mod body;
pub mod crash;
pub mod report;
pub mod store;

/// The git revision this binary was built from, as a short hash: the
/// flake passes the full one (`posture_base_core::build::rev`, which the System
/// tab reads too); a `cargo build` has none.
pub fn rev() -> &'static str {
    posture_base_core::build::short_rev()
}

/// How many log lines a report or a crash carries.
pub const LOG_LINES: usize = 80;

/// The home directory as `~`, so a line someone copies out of a report does
/// not carry the account's name. The rest of a line is what the log said.
pub fn redact(line: &str, home: &str) -> String {
    if home.len() > 1 {
        line.replace(home, "~")
    } else {
        line.to_string()
    }
}

/// `$HOME`, for [`redact`].
pub fn home() -> String {
    posture_base_core::paths::home()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// FNV-1a, 64 bit: a stable hash for a crash signature. Not for secrets.
pub fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_is_stable_and_spreads() {
        assert_eq!(fnv64(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv64("a"), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(fnv64("panic at a.rs:1"), fnv64("panic at a.rs:2"));
    }

    #[test]
    fn the_home_directory_leaves_a_line() {
        assert_eq!(
            redact("could not read /home/ada/.config/x", "/home/ada"),
            "could not read ~/.config/x"
        );
        // An empty or root home redacts nothing rather than every slash.
        assert_eq!(redact("/etc/x", "/"), "/etc/x");
        assert_eq!(redact("/etc/x", ""), "/etc/x");
    }
}
