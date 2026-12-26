//! The session rail's actions: lock, suspend, log out, restart, shut down.
//! The power menu and the Helm's typed rows (`panel`) both run these, one
//! command each, whichever door it came through.

/// What the session rail does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    Lock,
    Suspend,
    Logout,
    Reboot,
    Poweroff,
}

impl Session {
    /// The command and its arguments; `None` for the compositor's own `exit`.
    fn argv(self) -> Option<[&'static str; 2]> {
        match self {
            Session::Lock => Some(["loginctl", "lock-session"]),
            Session::Suspend => Some(["systemctl", "suspend"]),
            Session::Logout => None,
            Session::Reboot => Some(["systemctl", "reboot"]),
            Session::Poweroff => Some(["systemctl", "poweroff"]),
        }
    }

    /// Start it and return; nothing waits on it.
    pub fn run(self) {
        // The render harness (dev/render.sh) runs the real binary as the
        // real user, and a typed "restart" there must not restart the
        // machine it runs on.
        if crate::systemd::dry_session() {
            log::info!("session: {self:?} (dry run)");
            return;
        }
        let Some([cmd, arg]) = self.argv() else {
            posture_base_core::sway::ipc::run_command("exit");
            return;
        };
        if let Err(e) = std::process::Command::new(cmd).arg(arg).spawn() {
            log::error!("Failed to spawn {cmd} {arg}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_action_runs_its_own_command() {
        assert_eq!(Session::Lock.argv(), Some(["loginctl", "lock-session"]));
        assert_eq!(Session::Suspend.argv(), Some(["systemctl", "suspend"]));
        assert_eq!(Session::Logout.argv(), None);
        assert_eq!(Session::Reboot.argv(), Some(["systemctl", "reboot"]));
        assert_eq!(Session::Poweroff.argv(), Some(["systemctl", "poweroff"]));
    }
}
