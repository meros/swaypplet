//! Which workspace a process shows its window on, and which task that is.
//!
//! The notification a Claude session sends names the session's process, but
//! the window belongs to the terminal above it: the walk goes up the /proc
//! parent chain to the first process that owns a sway view.

use std::collections::HashMap;
use std::fs;

pub fn parent_pid(pid: i32) -> Option<i32> {
    parent_pid_from_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// pid → owning workspace through the live /proc parent chain
/// (stop-notification attribution, vision O2).
pub fn workspace_of_pid(pid: i32, pid_workspaces: &HashMap<i32, String>) -> Option<String> {
    window_workspace(pid, pid_workspaces, parent_pid)
}

/// Walk `pid` and its ancestors until one owns a sway view. Claude sits a
/// few levels below the terminal that owns the window (shell, wrappers).
fn window_workspace(
    pid: i32,
    pid_workspaces: &HashMap<i32, String>,
    parent: impl Fn(i32) -> Option<i32>,
) -> Option<String> {
    let mut p = pid;
    while p > 1 {
        if let Some(ws) = pid_workspaces.get(&p) {
            return Some(ws.clone());
        }
        p = parent(p)?;
    }
    None
}

/// The ":tN" infix is the one piece coupled to the workspace naming scheme
/// ("N:tXY", workspace-config.nix in the nixos repo) — the same coupling
/// the shell scripts documented.
pub fn task_of_name(name: &str) -> Option<u8> {
    let rest = &name[name.find(":t")? + 2..];
    let digit = rest.chars().next()?.to_digit(10)?;
    (1..=4).contains(&digit).then_some(digit as u8)
}

/// comm in /proc/<pid>/stat may itself contain ')' — the numeric fields
/// start after the LAST one, and ppid is the second of them.
fn parent_pid_from_stat(stat: &str) -> Option<i32> {
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_parses_from_the_workspace_infix() {
        assert_eq!(task_of_name("1:t1a"), Some(1));
        assert_eq!(task_of_name("5:t2a"), Some(2));
        assert_eq!(task_of_name("16:t4d"), Some(4));
    }

    #[test]
    fn non_task_workspaces_have_no_task() {
        assert_eq!(task_of_name("19:wb"), None);
        assert_eq!(task_of_name("mail"), None);
        // Digit outside the 4-task scheme.
        assert_eq!(task_of_name("40:t9a"), None);
        assert_eq!(task_of_name("trailing:t"), None);
    }

    #[test]
    fn ppid_survives_parens_in_comm() {
        assert_eq!(parent_pid_from_stat("1234 (kitty) S 42 1234 1"), Some(42));
        // comm containing the delimiter itself.
        assert_eq!(parent_pid_from_stat("999 (a) b) R 7 999 1"), Some(7));
        assert_eq!(parent_pid_from_stat("garbage"), None);
    }

    #[test]
    fn workspace_walk_climbs_the_parent_chain() {
        let map = HashMap::from([(100, "5:t2a".to_string())]);
        let parent = |p: i32| match p {
            300 => Some(200),
            200 => Some(100),
            _ => None,
        };
        // Claude (300) → shell (200) → terminal (100) owns the view.
        assert_eq!(window_workspace(300, &map, parent), Some("5:t2a".into()));
        // Direct hit needs no walk.
        assert_eq!(window_workspace(100, &map, |_| None), Some("5:t2a".into()));
        // Chain ends without a window.
        assert_eq!(window_workspace(400, &map, |_| Some(1)), None);
        assert_eq!(window_workspace(400, &map, |_| None), None);
    }
}
