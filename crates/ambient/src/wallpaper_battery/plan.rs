//! From the player as it is to the state wanted: the steps, their curves and their
//! times. No socket and no clock, so all of it is tested.

use std::time::Duration;

use posture_model::store::OnBattery;

/// mpv's lowest speed: it refuses anything under it.
pub(super) const FLOOR: f64 = 0.01;

/// Slowing to a stop, and starting up again, from the base speed.
pub(super) const SPEED_SPAN: Duration = Duration::from_millis(2500);

/// The curtain's fade to black and back, the whole way; the speed falls
/// under it over the same span.
pub(super) const FADE_SPAN: Duration = Duration::from_millis(1500);

/// Between two speed writes: one per refresh of a 60 Hz output.
const STEP: Duration = Duration::from_micros(16_667);

/// Below this, two values are the same one.
pub(super) const EPS: f64 = 1e-3;

/// What the wallpaper should be doing now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Play,
    Pause,
    Black,
}

/// The setting, on battery; playing otherwise. "On battery" is no charger
/// connected (`BatteryState::on_battery`), not the battery's charge state,
/// which flips at a charge threshold while plugged in.
pub(super) fn wanted(setting: OnBattery, on_battery: Option<bool>) -> Target {
    if on_battery != Some(true) {
        return Target::Play;
    }
    match setting {
        OnBattery::Keep => Target::Play,
        OnBattery::Pause => Target::Pause,
        OnBattery::Black => Target::Black,
    }
}

/// The player as read off its socket.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Player {
    /// The speed it plays at when left alone.
    pub(super) base: f64,
    pub(super) speed: f64,
    pub(super) paused: bool,
    /// The pause on it is this service's.
    pub(super) held: bool,
    /// A video track is selected (`vid` is not `no`).
    pub(super) video: bool,
}

/// A discrete step around the eased part of a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cmd {
    /// Put the person's wallpaper back on sway's background.
    Restore,
    /// Sway's background to solid black.
    Blackout,
    /// Select the video track again; or none, with mpv drawing black.
    Video(bool),
    /// Pause, or undo this service's pause.
    Pause(bool),
    /// Wait until mpv shows a frame of video (`true`), or has stopped
    /// showing one and drawn black (`false`).
    Frame(bool),
    /// Start the curtain's fade in.
    FadeIn,
    /// Wait until the curtain is up.
    Covered,
    /// The curtain opaque at once, over a picture that is black, and wait
    /// until it is on screen.
    Cover,
    /// Start the curtain's fade away, and let the shell's mode go. Sent on
    /// every transition to a target that is not black, whether a curtain is
    /// up or not: the mode was set dark by the GTK thread when black was
    /// wanted, and this is the one moment it goes back.
    FadeOut,
    /// Take the curtain away at once: the picture under it is black.
    Lift,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Curve {
    /// Fast at first, settling: slowing to a halt.
    Out,
    /// Slow at first, gathering: starting up.
    In,
}

pub(super) fn ease(curve: Curve, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    match curve {
        Curve::Out => 1.0 - (1.0 - t).powi(3),
        Curve::In => t.powi(3),
    }
}

/// The speed eased from where it is to where it is going.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Leg {
    pub(super) from: f64,
    pub(super) to: f64,
    pub(super) span: Duration,
    pub(super) curve: Curve,
}

impl Leg {
    /// `full` is the span over the whole `range`; a shorter distance, as a
    /// transition turned around midway has, takes its share of it.
    pub(super) fn new(from: f64, to: f64, full: Duration, range: f64, curve: Curve) -> Leg {
        let share = ((to - from).abs() / range.max(EPS)).min(1.0);
        Leg {
            from,
            to,
            span: full.mul_f64(share),
            curve,
        }
    }

    pub(super) fn moves(&self) -> bool {
        (self.to - self.from).abs() > EPS
    }

    pub(super) fn at(&self, t: Duration) -> f64 {
        if self.span.is_zero() || t >= self.span {
            return self.to;
        }
        let p = t.as_secs_f64() / self.span.as_secs_f64();
        self.from + (self.to - self.from) * ease(self.curve, p)
    }
}

/// A transition: the discrete steps before, the eased speed, the steps
/// after.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    pub(super) before: Vec<Cmd>,
    pub(super) speed: Leg,
    pub(super) after: Vec<Cmd>,
}

impl Plan {
    /// Nothing to do but say so: a [`Cmd::FadeOut`] alone is that.
    pub(super) fn is_empty(&self) -> bool {
        let idle = |cmds: &[Cmd]| cmds.iter().all(|c| *c == Cmd::FadeOut);
        idle(&self.before) && idle(&self.after) && !self.speed.moves()
    }
}

/// From the player as it is, sway's background (black or not) and the
/// curtain (up or not, as last told) to `target`.
pub(super) fn plan(p: &Player, bg_black: bool, curtain: bool, target: Target) -> Plan {
    // Only "pause" slows the video to a stop and back. Going black, it plays
    // on at its own speed under the curtain and stops once covered; coming
    // back, it plays at its base speed as the curtain lifts.
    let speed_to = match target {
        Target::Play => p.base,
        Target::Pause => FLOOR,
        Target::Black => p.speed,
    };
    let mut before = Vec::new();
    let mut after = Vec::new();
    if target == Target::Black {
        if p.video {
            before.push(Cmd::FadeIn);
            after.push(Cmd::Covered);
        }
        if !p.paused {
            after.push(Cmd::Pause(true));
        }
        if p.video {
            after.push(Cmd::Video(false));
            after.push(Cmd::Frame(false));
        }
        if !bg_black {
            after.push(Cmd::Blackout);
        }
        if p.video || curtain {
            after.push(Cmd::Lift);
        }
    } else {
        // No video means mpv draws black: the curtain goes up over it at
        // once, and everything comes back under it.
        let hidden = !p.video;
        if hidden {
            before.push(Cmd::Cover);
        }
        if bg_black || hidden {
            before.push(Cmd::Restore);
        }
        if hidden {
            before.push(Cmd::Video(true));
            // Still paused: see [`FRAME_WAIT`].
            before.push(Cmd::Frame(true));
        }
        if target == Target::Play && p.paused && p.held {
            before.push(Cmd::Pause(false));
        }
        before.push(Cmd::FadeOut);
        if target == Target::Pause && !p.paused {
            after.push(Cmd::Pause(true));
        }
    }
    let curve = if speed_to > p.speed {
        Curve::In
    } else {
        Curve::Out
    };
    // Back from black, the base speed is set at once, before the curtain
    // lifts; easing it there would be the slow start this mode leaves out.
    let from_black = target == Target::Play && (!p.video || bg_black);
    let full = if from_black {
        Duration::ZERO
    } else {
        SPEED_SPAN
    };
    let speed = Leg::new(p.speed, speed_to, full, p.base - FLOOR, curve);
    Plan {
        before,
        speed,
        after,
    }
}

/// One speed write: when, and the value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Step {
    pub(super) at: Duration,
    pub(super) speed: f64,
}

/// The eased speed as writes about [`STEP`] apart, its exact end value
/// last.
pub(super) fn schedule(leg: &Leg) -> Vec<Step> {
    if !leg.moves() {
        return Vec::new();
    }
    let n = ((leg.span.as_secs_f64() / STEP.as_secs_f64()).round() as u32).max(1);
    (1..=n)
        .map(|i| {
            let at = leg.span.mul_f64(f64::from(i) / f64::from(n));
            Step {
                at,
                speed: leg.at(at),
            }
        })
        .collect()
}

/// Whether a player wanted at `target` plays at its base speed, so a new
/// base is its speed now. Slowed to a stop or black, it is held at what
/// this service set, and the new base waits for the way back.
pub(super) fn plays_at_base(target: Target) -> bool {
    target == Target::Play
}
