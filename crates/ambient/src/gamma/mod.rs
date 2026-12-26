//! The night light, in the panel process (docs/SETTINGS.md, `night_light`).
//!
//! Replaces gammastep, which computed the sun a second time from the same
//! coordinates the theme reads. Now one sun (`theme::sun`) drives both the
//! automatic mode and the colour temperature, so the screen warms and the
//! theme darkens against the same horizon.
//!
//! # When it wakes
//!
//! Nothing ticks at a steady temperature. With `schedule: sun` a timer asks
//! the sun once a minute; outside twilight the answer does not move and
//! nothing else happens. When the target moves, the shown temperature ramps
//! to it: over a minute for the sun (the next minute's step picks up where
//! this one ends, so twilight is one continuous slide), over a second for a
//! change in the settings, over two at startup. A ramp steps only as often
//! as it moves half a mired, and never faster than 10 Hz, so a twilight
//! minute is a handful of table writes and a slider drag is ten a second.

mod color;
mod wayland;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use posture_model::{
    store,
    store::{NightLight, NightSchedule},
};

/// The ramp for a change made in the settings or the panel.
const MANUAL: Duration = Duration::from_secs(1);
/// The ramp at startup, from the compositor's own tables.
const STARTUP: Duration = Duration::from_secs(2);
/// The sun is asked this often, and each answer ramps over the same time.
const SUN_PERIOD: Duration = Duration::from_secs(60);
/// A ramp writes a table when it has moved this far, in mired.
const STEP_MIRED: f64 = 0.5;
/// And never more often than a 120 Hz screen refreshes: the whole screen
/// changes colour, so a manual change plays at the screen's own pace. A sun
/// minute moves so little that [`STEP_MIRED`] spaces it seconds apart.
const MIN_STEP: Duration = Duration::from_millis(8);

/// Mirror of `night_light.enabled` for the tile's state reader, which runs
/// off the GTK thread where the settings do not live.
static ENABLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Live night-light engine on the GTK thread (set once by [`follow_settings`]).
    static ENGINE: RefCell<Weak<Engine>> = const { RefCell::new(Weak::new()) };
    /// Active live-drag Kelvin preview override (`preview_kelvin`).
    static PREVIEW_OVERRIDE: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Immediately preview a colour temperature in kelvin (bypassing the 1 s
/// `MANUAL` ramp, one step per refresh with trailing-edge coalescing) while
/// scrubbing a Night Warmth slider in the Grading Rail.
///
/// Pass `None` when the drag or grading session ends to release the override
/// and return to the effective settings target.
pub fn preview_kelvin(kelvin: Option<u32>) {
    let clamped = kelvin.map(|k| k.clamp(NightLight::MIN_K, NightLight::DAY_K));
    PREVIEW_OVERRIDE.with(|p| p.set(clamped));
    let engine = ENGINE.with(|e| e.borrow().upgrade());
    let Some(engine) = engine else {
        return;
    };
    match clamped {
        Some(k) => engine.preview_step(f64::from(k)),
        None => {
            engine.preview_timer.cancel();
            engine.pending_preview.set(None);
            if posture_ui::theme::is_preview_instant() {
                engine.preview_step(engine.target());
            } else {
                engine.retarget(MANUAL);
            }
        }
    }
}

/// The active [`preview_kelvin`] override, if any (primarily for diagnostics
/// and unit tests).
pub fn active_preview_kelvin() -> Option<u32> {
    PREVIEW_OVERRIDE.with(Cell::get)
}

/// Whether the compositor gave the night light its tables.
pub fn available() -> bool {
    wayland::available()
}

/// Whether the night light is switched on. Any thread.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Switch it on or off, from any thread: the tile's action runs on a
/// worker, and the settings live on the GTK thread.
pub fn set_enabled(on: bool) {
    glib::MainContext::default().invoke(move || {
        store::edit::<NightLight>(|n| n.enabled = on);
    });
}

struct Ramp {
    from: f64,
    to: f64,
    start: Instant,
    duration: Duration,
}

impl Ramp {
    /// Where the ramp is `elapsed` after its start, in mired, and whether
    /// it has arrived. Eased at both ends, so a change starts and settles
    /// softly.
    fn at(&self, elapsed: Duration) -> (f64, bool) {
        let t = (elapsed.as_secs_f64() / self.duration.as_secs_f64()).min(1.0);
        let e = t * t * (3.0 - 2.0 * t);
        (self.from + (self.to - self.from) * e, t >= 1.0)
    }
}

/// How often a ramp over `mired` in `duration` steps: as often as it moves
/// [`STEP_MIRED`], never faster than [`MIN_STEP`] and never slower than the
/// whole ramp. A slow sun minute ticks every few seconds, a manual change
/// on every refresh.
fn tick_every(mired: f64, duration: Duration) -> Duration {
    let steps = (mired.abs() / STEP_MIRED).max(1.0);
    duration
        .div_f64(steps)
        .clamp(MIN_STEP, duration.max(MIN_STEP))
}

struct Engine {
    gamma: wayland::Gamma,
    /// What is on screen, in kelvin.
    shown: Cell<f64>,
    /// Where the running ramp started and ends, in mired.
    ramp: RefCell<Option<Ramp>>,
    tick: posture_base_core::spawn::Timeout,
    minute: posture_base_core::spawn::Timeout,
    settings: Cell<NightLight>,
    /// When the last preview was written, for [`MIN_STEP`].
    last_preview: Cell<Option<Instant>>,
    /// Trailing-edge timer ensuring the final slider value always lands.
    preview_timer: posture_base_core::spawn::Timeout,
    pending_preview: Cell<Option<f64>>,
}

impl Engine {
    fn target(&self) -> f64 {
        let settings = self.settings.get();
        let elevation = match settings.schedule {
            NightSchedule::Sun => posture_ui::theme::sun::daylight_now(),
            NightSchedule::Always => None,
        };
        color::target_kelvin(settings, elevation)
    }

    /// Ramp from what is shown to the target over `duration`.
    fn retarget(self: &Rc<Self>, duration: Duration) {
        let (from, to) = (color::mired(self.shown.get()), color::mired(self.target()));
        self.tick.cancel();
        if (to - from).abs() < STEP_MIRED / 2.0 {
            *self.ramp.borrow_mut() = None;
            return;
        }
        *self.ramp.borrow_mut() = Some(Ramp {
            from,
            to,
            start: Instant::now(),
            duration,
        });
        let every = tick_every(to - from, duration);
        let this = self.clone();
        self.tick.every(every, move || this.step());
    }

    fn step(&self) -> glib::ControlFlow {
        let (m, done) = {
            let ramp = self.ramp.borrow();
            let Some(r) = ramp.as_ref() else {
                return glib::ControlFlow::Break;
            };
            r.at(r.start.elapsed())
        };
        self.show(1e6 / m);
        if done {
            *self.ramp.borrow_mut() = None;
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    }

    fn show(&self, kelvin: f64) {
        log::debug!("night light: {kelvin:.0} K");
        self.shown.set(kelvin);
        self.gamma.set(kelvin);
    }

    /// Direct immediate preview step, one per refresh at most, bypassing the 1 s smooth
    /// ramp (`MANUAL`) while scrubbing sliders or peeking Compare (Before).
    fn preview_step(self: &Rc<Self>, kelvin: f64) {
        let k = kelvin.clamp(f64::from(NightLight::MIN_K), f64::from(NightLight::DAY_K));
        self.tick.cancel();
        *self.ramp.borrow_mut() = None;
        let now = Instant::now();
        let remaining = self.last_preview.get().and_then(|last| {
            let elapsed = now.saturating_duration_since(last);
            MIN_STEP.checked_sub(elapsed)
        });
        match remaining {
            None => {
                self.preview_timer.cancel();
                self.pending_preview.set(None);
                self.last_preview.set(Some(now));
                self.show(k);
            }
            Some(wait) => {
                self.pending_preview.set(Some(k));
                if !self.preview_timer.is_armed() {
                    let weak = Rc::downgrade(self);
                    self.preview_timer.arm(wait, move || {
                        let Some(this) = weak.upgrade() else { return };
                        if let Some(pending) = this.pending_preview.take() {
                            this.last_preview.set(Some(Instant::now()));
                            this.show(pending);
                        }
                    });
                }
            }
        }
    }

    /// The minute timer runs only while the sun decides.
    fn follow_sun(self: &Rc<Self>) {
        let wanted = {
            let s = self.settings.get();
            s.enabled && s.schedule == NightSchedule::Sun
        };
        if wanted == self.minute.is_armed() {
            return;
        }
        self.minute.cancel();
        if wanted {
            let this = self.clone();
            self.minute.every(SUN_PERIOD, move || {
                this.retarget(SUN_PERIOD);
                glib::ControlFlow::Continue
            });
        }
    }
}

/// Take the gamma tables and follow the settings and the sun for as long as
/// the process lives. The panel calls this; nothing else does, because the
/// compositor gives each output's tables to one client.
pub fn follow_settings() {
    let settings = store::current().night_light();
    ENABLED.store(settings.enabled, Ordering::Relaxed);
    let Some(gamma) = wayland::Gamma::start() else {
        return;
    };
    let engine = Rc::new(Engine {
        gamma,
        shown: Cell::new(f64::from(NightLight::DAY_K)),
        ramp: RefCell::new(None),
        tick: posture_base_core::spawn::Timeout::new(),
        minute: posture_base_core::spawn::Timeout::new(),
        settings: Cell::new(settings),
        last_preview: Cell::new(None),
        preview_timer: posture_base_core::spawn::Timeout::new(),
        pending_preview: Cell::new(None),
    });
    ENGINE.with(|e| *e.borrow_mut() = Rc::downgrade(&engine));
    engine.retarget(STARTUP);
    engine.follow_sun();
    store::observe_section_forever(
        |s| s.night_light(),
        move |now| {
            ENABLED.store(now.enabled, Ordering::Relaxed);
            engine.settings.set(now);
            engine.follow_sun();
            if PREVIEW_OVERRIDE.with(Cell::get).is_some() {
                return;
            }
            if posture_ui::theme::is_preview_instant() {
                engine.preview_step(engine.target());
            } else {
                engine.retarget(MANUAL);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(from: f64, to: f64, secs: u64) -> Ramp {
        Ramp {
            from,
            to,
            start: Instant::now(),
            duration: Duration::from_secs(secs),
        }
    }

    #[test]
    fn a_ramp_eases_from_start_to_end_and_then_holds() {
        let r = ramp(200.0, 300.0, 2);
        assert_eq!(r.at(Duration::ZERO), (200.0, false));
        assert_eq!(r.at(Duration::from_secs(1)), (250.0, false), "halfway");
        assert_eq!(r.at(Duration::from_secs(2)), (300.0, true));
        assert_eq!(r.at(Duration::from_secs(9)), (300.0, true));
        // Eased: the first tenth covers less than a tenth of the way.
        let (early, _) = r.at(Duration::from_millis(200));
        assert!(early > 200.0 && early < 210.0, "{early}");
    }

    #[test]
    fn a_ramp_ticks_once_per_half_mired_within_its_bounds() {
        // A manual change over a second: one step per refresh.
        assert_eq!(tick_every(150.0, MANUAL), MIN_STEP);
        // A slow sun minute moving 6 mired: twelve steps, every 5 s.
        assert_eq!(tick_every(-6.0, SUN_PERIOD), Duration::from_secs(5));
        // Less than a step is one step, over the whole ramp.
        assert_eq!(tick_every(0.1, SUN_PERIOD), SUN_PERIOD);
        // A ramp shorter than the floor still ticks at the floor.
        assert_eq!(tick_every(0.1, Duration::from_millis(20)), MIN_STEP);
    }

    #[test]
    fn preview_kelvin_clamps_to_valid_range_and_clears_cleanly() {
        assert_eq!(active_preview_kelvin(), None);
        preview_kelvin(Some(500));
        assert_eq!(active_preview_kelvin(), Some(NightLight::MIN_K));
        preview_kelvin(Some(9000));
        assert_eq!(active_preview_kelvin(), Some(NightLight::DAY_K));
        preview_kelvin(Some(3200));
        assert_eq!(active_preview_kelvin(), Some(3200));
        preview_kelvin(None);
        assert_eq!(active_preview_kelvin(), None);
    }
}
