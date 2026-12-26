//! The Fyr daemon's unit, `fyr.service`, as the bar's segment reads it.

use posture_system::systemd::{Unit, Verb};

pub const UNIT: &str = "fyr.service";

/// What is known about the unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The host has no such unit.
    Absent,
    Up,
    Down,
    /// The unit exited with an error; a click starts it again.
    Failed,
    /// `systemctl` could not be asked.
    Unknown,
}

impl State {
    /// From `LoadState` and `ActiveState` as `systemctl show` prints them.
    /// A unit on its way up or down counts as up: a click then stops it,
    /// which is what someone watching a start that hangs wants.
    fn parse(load: &str, active: &str) -> State {
        if load == "not-found" {
            return State::Absent;
        }
        match active {
            "active" | "activating" | "reloading" => State::Up,
            "failed" => State::Failed,
            "inactive" | "deactivating" => State::Down,
            _ => State::Unknown,
        }
    }

    /// What a click does from this state.
    pub fn click(self) -> Option<Verb> {
        match self {
            State::Up => Some(Verb::Stop),
            State::Down | State::Failed => Some(Verb::Start),
            State::Absent | State::Unknown => None,
        }
    }
}

/// The unit as it stands: one `systemctl`, so call it on a worker.
pub fn read() -> State {
    match Unit::system(UNIT).show(&["LoadState", "ActiveState"]) {
        Ok(p) => State::parse(p.get("LoadState"), p.get("ActiveState")),
        Err(e) => {
            log::warn!("fyr: {e}");
            State::Unknown
        }
    }
}

/// Start or stop it, waiting for the job; call it on a worker.
pub fn run(verb: Verb) -> Result<(), String> {
    Unit::system(UNIT).run(verb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_without_the_unit_shows_nothing() {
        assert_eq!(State::parse("not-found", "inactive"), State::Absent);
        assert_eq!(State::Absent.click(), None);
    }

    #[test]
    fn a_unit_on_its_way_counts_by_its_direction() {
        assert_eq!(State::parse("loaded", "active"), State::Up);
        assert_eq!(State::parse("loaded", "activating"), State::Up);
        assert_eq!(State::parse("loaded", "deactivating"), State::Down);
        assert_eq!(State::parse("loaded", "inactive"), State::Down);
        assert_eq!(State::parse("loaded", "failed"), State::Failed);
        assert_eq!(State::parse("loaded", ""), State::Unknown);
    }

    #[test]
    fn a_click_reverses_the_state_and_a_failed_unit_starts() {
        assert_eq!(State::Up.click(), Some(Verb::Stop));
        assert_eq!(State::Down.click(), Some(Verb::Start));
        assert_eq!(State::Failed.click(), Some(Verb::Start));
        assert_eq!(State::Unknown.click(), None);
    }
}
