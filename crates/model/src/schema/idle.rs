//! When the screen dims, locks and sleeps, and what may stand in for the password.

use serde::{Deserialize, Serialize};

use super::yes;

/// The idle manager's timers, in seconds. Zero is "never" for every tier.
///
/// The defaults are the numbers the old swayidle config carried and
/// `crates/idle/src/lib.rs` documents the incident history behind; a field missing
/// from a hand-edited file lands on them too.
///
/// The `night_*` fields are a second, shorter set of three tiers for a
/// time window. They are inert until `night` is on, and [`Idle::resolve`]
/// is the only thing that reads them: it hands back the tiers in force at
/// a given minute, so nothing downstream knows the window exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Idle {
    /// Fade the backlight after this much idle time.
    #[serde(default = "Idle::default_dim_after")]
    pub dim_after_s: u32,
    /// What the fade goes to, as a backlight percentage.
    #[serde(default = "Idle::default_dim_level")]
    pub dim_level: u8,
    /// Lock the session after this much idle time. Locking leaves the
    /// screen lit; see `lock_dim_after_s` and `blank_after_s`.
    #[serde(default = "Idle::default_lock_after")]
    pub lock_after_s: u32,
    /// Fade the backlight to `dim_level` after this much idle time *while
    /// locked*. Keeps the lock screen and face unlock visible while cutting
    /// panel burn-in before `blank_after_s` powers the outputs off.
    #[serde(default = "Idle::default_lock_dim_after")]
    pub lock_dim_after_s: u32,
    /// Power the outputs off after this much idle time *while locked*.
    #[serde(default = "Idle::default_blank_after")]
    pub blank_after_s: u32,
    /// A shorter screen-off while running on battery. It can only shorten:
    /// the effective tier is the smaller of this and the one in force
    /// (night window included), see [`Idle::blank_after_on`]. Zero is no
    /// battery override, not "never".
    #[serde(default = "Idle::default_battery_blank_after")]
    pub battery_blank_after_s: u32,
    /// Suspend after this much idle time, on battery only.
    #[serde(default = "Idle::default_suspend_after")]
    pub suspend_after_s: u32,
    /// Lock when the presence sensor sees you leave. Off, walking away is
    /// no different from sitting still, and the idle tiers do the locking.
    /// Off by default: many laptops have the sensor, and a lock that comes
    /// from walking away has to be asked for.
    #[serde(default)]
    pub walk_away_lock: bool,
    /// Try the camera while the lock screen is up. Off, the password and
    /// the fingerprint remain; nothing here can make unlocking easier.
    #[serde(default = "yes")]
    pub face_unlock: bool,
    /// Run the night window below. Off, the timers above hold all day and
    /// every `night_*` field is inert.
    #[serde(default)]
    pub night: bool,
    /// When the window opens, local time. The window is half-open,
    /// `[from, to)`, and wraps past midnight when the end is at or before
    /// the start.
    #[serde(default = "Idle::default_night_from_h")]
    pub night_from_h: u8,
    #[serde(default)]
    pub night_from_m: u8,
    /// When the window closes.
    #[serde(default = "Idle::default_night_to_h")]
    pub night_to_h: u8,
    #[serde(default)]
    pub night_to_m: u8,
    /// What `dim_after_s` becomes inside the window.
    #[serde(default = "Idle::default_night_dim_after")]
    pub night_dim_after_s: u32,
    /// What `lock_after_s` becomes inside the window.
    #[serde(default = "Idle::default_night_lock_after")]
    pub night_lock_after_s: u32,
    /// What `blank_after_s` becomes inside the window.
    #[serde(default = "Idle::default_night_blank_after")]
    pub night_blank_after_s: u32,
}

/// Minutes since local midnight, 0–1439. Noon on a clock the platform
/// cannot read, which is outside the shipped window and so is the tier set
/// a user is least surprised by.
pub fn local_minute_of_day() -> u16 {
    posture_base_core::time::local()
        .map(|t| u16::from(t.hour) * 60 + u16::from(t.minute))
        .unwrap_or(12 * 60)
}

impl Idle {
    fn default_dim_after() -> u32 {
        240
    }
    fn default_dim_level() -> u8 {
        10
    }
    fn default_lock_after() -> u32 {
        300
    }
    fn default_lock_dim_after() -> u32 {
        30
    }
    fn default_blank_after() -> u32 {
        15 * 60
    }
    fn default_battery_blank_after() -> u32 {
        300
    }
    fn default_suspend_after() -> u32 {
        1200
    }
    fn default_night_from_h() -> u8 {
        21
    }
    fn default_night_to_h() -> u8 {
        7
    }
    fn default_night_dim_after() -> u32 {
        60
    }
    fn default_night_lock_after() -> u32 {
        300
    }
    fn default_night_blank_after() -> u32 {
        120
    }
}

impl Idle {
    /// The file is hand-editable, and a dim level of 0 is a screen that
    /// goes black on the first idle tick and stays that way for anyone who
    /// does not know why. Bound it; `blank_after_s` and the timers already
    /// mean "never" at zero, which is a valid ask.
    ///
    /// The window bounds are clamped rather than rejected, for the same
    /// reason `Alerts` clamps its quiet hours: an hour of 40 is a typo, and
    /// a typo should cost the user a wrong window, not the whole section.
    pub(super) fn sanitized(self) -> Idle {
        Idle {
            dim_level: self.dim_level.clamp(1, 100),
            night_from_h: self.night_from_h.min(23),
            night_from_m: self.night_from_m.min(59),
            night_to_h: self.night_to_h.min(23),
            night_to_m: self.night_to_m.min(59),
            ..self
        }
    }

    /// The window's bounds as minutes since midnight.
    pub(super) fn night_bounds(&self) -> (u16, u16) {
        (
            u16::from(self.night_from_h) * 60 + u16::from(self.night_from_m),
            u16::from(self.night_to_h) * 60 + u16::from(self.night_to_m),
        )
    }

    /// Whether `minute_of_day` (0–1439, local) is inside the night window.
    /// False whenever the window is off, so no caller has to check both.
    ///
    /// Half-open, `[from, to)`, wrapping past midnight when `to <= from`.
    /// `from == to` is the whole day, which follows `in_quiet_hours`: a
    /// switch that is on and does nothing is worse than one that does what
    /// it says.
    pub fn in_night(&self, minute_of_day: u16) -> bool {
        if !self.night {
            return false;
        }
        let (from, to) = self.night_bounds();
        if from < to {
            (from..to).contains(&minute_of_day)
        } else {
            minute_of_day >= from || minute_of_day < to
        }
    }

    /// The timers in force at `minute_of_day`: this set outside the window,
    /// and this set with the three night tiers substituted inside it.
    ///
    /// Returning an `Idle` rather than three numbers is what keeps the
    /// night window out of every consumer — `wayland::Timeouts::from`, the
    /// blank deadline and the log line all take the resolved struct and
    /// never learn that a window exists. Suspend is deliberately not
    /// substituted: it is battery-only, and a shorter night suspend would
    /// stop an overnight job on a machine the user left running on purpose.
    ///
    /// Idempotent, so a resolved struct may be resolved again.
    pub fn resolve(&self, minute_of_day: u16) -> Idle {
        if !self.in_night(minute_of_day) {
            return *self;
        }
        Idle {
            dim_after_s: self.night_dim_after_s,
            lock_after_s: self.night_lock_after_s,
            blank_after_s: self.night_blank_after_s,
            ..*self
        }
    }

    /// The screen-off tier in seconds for a resolved struct, given the power
    /// source; zero is "never", as for `blank_after_s`.
    ///
    /// On battery the battery tier wins only when it is the shorter of the
    /// two, and a zero on either side drops out rather than winning the
    /// comparison: a "never" blank on battery still goes off after the
    /// battery tier, since a lit lock screen draining the battery is what
    /// the setting exists to stop, and a zero battery tier is the user
    /// turning the override off. On AC nothing changes.
    pub fn blank_after_on(&self, on_battery: bool) -> u32 {
        let battery = self.battery_blank_after_s;
        if !on_battery || battery == 0 {
            return self.blank_after_s;
        }
        match self.blank_after_s {
            0 => battery,
            tier => tier.min(battery),
        }
    }
}

impl Default for Idle {
    fn default() -> Self {
        Idle {
            dim_after_s: Self::default_dim_after(),
            dim_level: Self::default_dim_level(),
            lock_after_s: Self::default_lock_after(),
            lock_dim_after_s: Self::default_lock_dim_after(),
            blank_after_s: Self::default_blank_after(),
            battery_blank_after_s: Self::default_battery_blank_after(),
            suspend_after_s: Self::default_suspend_after(),
            walk_away_lock: false,
            face_unlock: true,
            night: false,
            night_from_h: Self::default_night_from_h(),
            night_from_m: 0,
            night_to_h: Self::default_night_to_h(),
            night_to_m: 0,
            night_dim_after_s: Self::default_night_dim_after(),
            night_lock_after_s: Self::default_night_lock_after(),
            night_blank_after_s: Self::default_night_blank_after(),
        }
    }
}

/// Administrator access: what `sudo` and `pkexec` may ask for besides the
/// password, and where they may ask it.
///
/// Read by the polkit agent, which is the process that draws the card for
/// both and answers pam_race's `begin` (`polkit/race.rs`). Every switch here
/// removes a way in or a surface; none can make elevation easier than the
/// password alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Elevate {
    /// Ask the camera. Off, `sudo` and `pkexec` never open the shutter; the
    /// reader and the password remain.
    #[serde(default = "yes")]
    pub face: bool,
    /// Draw the card for a `sudo` typed in a terminal. Off, the terminal
    /// keeps the prompt to itself, and the camera is not asked for it: the
    /// Allow press lives on the card.
    #[serde(default = "yes")]
    pub terminal_card: bool,
    /// The pill under the lens while the camera runs. Off, the card's
    /// caption reports the check instead.
    #[serde(default = "yes")]
    pub cue: bool,
    /// The first keystroke in the password field ends a face check that is
    /// still looking. Off, the camera runs out its window alongside the
    /// typing.
    #[serde(default = "yes")]
    pub typing_abandons_face: bool,
}

impl Default for Elevate {
    fn default() -> Self {
        Elevate {
            face: true,
            terminal_card: true,
            cue: true,
            typing_abandons_face: true,
        }
    }
}
