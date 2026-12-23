//! Atmospheric backdrop veil (`Layer::Top`) sitting directly beneath Helm's
//! `Layer::Overlay` Liquid Glass slabs.
//!
//! Separating foreground glass from busy desktop windows via a dedicated
//! non-glass layer surface (`Namespace::HelmVeil`, `glass() -> None`) gives
//! Helm calm, optical Z-depth without shrinking or shifting desktop windows
//! while typing:
//! - Desktop windows stay geometrically still (`1 1 0 0`) and solid (no milky
//!   wallpaper bleed through terminal or browser text).
//! - Helm's `Layer::Overlay` Liquid Glass cards refract the gently dimmed
//!   desktop naturally without corrupting `SURFACE_KEY` or tripping fallback
//!   glass masks.
//! - The veil is click-through (empty input region), pinned to Helm's monitor,
//!   one pixel stretched by the compositor (`shell::FlatSheet`; as a GTK
//!   window it held four buffers the size of the screen), animated on the
//!   shared motion scale (`--motion-enter` decelerate / `--motion-exit`
//!   accelerate), and gone whenever at `0.0` so `GradingRail`,
//!   `QuakeCurtain`, and closed states pay zero frame or compositor cost.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gdk, glib};

use swaypplet_base_core::spawn::Timeout;
use swaypplet_ui::anim;
use swaypplet_ui::shell::{FlatSheet, Namespace};

use crate::phase::Phase;

/// Reference delta for proportional mid-flight duration scaling (`Search`
/// dark veil density). Smaller partial reversals (e.g. `0.08 -> 0.0` on a quick
/// Backspace or `GradingRail` latch) finish proportionally snappier down to
/// `MIN_PROPORTIONAL_SCALE` of the token duration.
const REF_DELTA: f64 = 0.16;
const MIN_PROPORTIONAL_SCALE: f64 = 0.35;

/// One animated leg of the veil's opacity on GTK's monotonic clock (µs).
#[derive(Debug, Clone, Copy, PartialEq)]
struct VeilRun {
    from: f64,
    to: f64,
    t0_us: i64,
    span_us: i64,
    entering: bool,
}

impl VeilRun {
    const CLEAR: Self = Self {
        from: 0.0,
        to: 0.0,
        t0_us: 0,
        span_us: 0,
        entering: false,
    };

    /// Build a transition from the current interpolated opacity at `now_us` to
    /// `to`, using `enter_ms` when deepening and `exit_ms` when lifting.
    fn toward(&self, now_us: i64, to: f64, enter_ms: f64, exit_ms: f64, animate: bool) -> Self {
        let to = to.clamp(0.0, 1.0);
        let from = self.at(now_us);
        let delta = (to - from).abs();
        if !animate || delta < 1e-4 {
            return Self {
                from: to,
                to,
                t0_us: now_us,
                span_us: 0,
                entering: to > from,
            };
        }
        let entering = to > from;
        let base_ms = if entering { enter_ms } else { exit_ms };
        let prop = (delta / REF_DELTA).clamp(MIN_PROPORTIONAL_SCALE, 1.0);
        let span_us = (base_ms * prop * 1000.0).round() as i64;
        Self {
            from,
            to,
            t0_us: now_us,
            span_us: span_us.max(0),
            entering,
        }
    }

    fn at(&self, now_us: i64) -> f64 {
        if self.ended(now_us) {
            return self.to;
        }
        let t = ((now_us - self.t0_us) as f64 / self.span_us as f64).clamp(0.0, 1.0);
        let e = if self.entering {
            anim::decelerate(t)
        } else {
            anim::accelerate(t)
        };
        self.from + (self.to - self.from) * e
    }

    fn ended(&self, now_us: i64) -> bool {
        self.span_us <= 0 || now_us >= self.t0_us + self.span_us
    }
}

/// Controller for Helm's `Layer::Top` atmospheric backdrop veil.
#[derive(Clone)]
pub struct StageVeil {
    inner: Rc<Inner>,
}

struct Inner {
    /// Helm's own window, whose frame clock the veil fades on.
    clock: glib::WeakRef<gtk4::Window>,
    monitor: glib::WeakRef<gdk::Monitor>,
    /// Up while the veil shows or is on its way; `None` at rest.
    sheet: RefCell<Option<FlatSheet>>,
    run: Cell<VeilRun>,
    phase: Cell<Phase>,
    active: Cell<bool>,
    tick: RefCell<Option<gtk4::TickCallbackId>>,
    guard: Timeout,
}

impl StageVeil {
    /// A veil for Helm's `window`, with nothing on screen yet.
    pub fn new(window: &gtk4::Window) -> Self {
        let inner = Rc::new(Inner {
            clock: window.downgrade(),
            monitor: glib::WeakRef::new(),
            sheet: RefCell::new(None),
            run: Cell::new(VeilRun::CLEAR),
            phase: Cell::new(Phase::Rest),
            active: Cell::new(false),
            tick: RefCell::new(None),
            guard: Timeout::new(),
        });
        // The output changed its mode or scale under an open Helm: both
        // surfaces hear of it at once, and the veil has nothing else that
        // would make it look.
        window.connect_realize({
            let weak = Rc::downgrade(&inner);
            move |w| {
                let Some(surface) = w.surface() else { return };
                let weak = weak.clone();
                surface.connect_layout(move |_, _, _| {
                    let Some(inner) = weak.upgrade() else { return };
                    // A fade under way asks on every frame. At rest, once,
                    // when the veil's own configure has had time to come.
                    if inner.sheet.borrow().is_none() || inner.tick.borrow().is_some() {
                        return;
                    }
                    let weak = weak.clone();
                    inner.guard.arm(Duration::from_millis(100), move || {
                        if let Some(inner) = weak.upgrade() {
                            inner.step(i64::MAX);
                        }
                    });
                });
            }
        });
        Self { inner }
    }

    /// Pin the veil to the same monitor Helm opened on.
    pub fn set_monitor(&self, monitor: Option<&gdk::Monitor>) {
        let inner = &self.inner;
        if inner.monitor.upgrade().as_ref() == monitor {
            return;
        }
        inner.monitor.set(monitor);
        // One that is up sits on the old output; the next step puts a new
        // one on this.
        let was_up = inner.sheet.take().is_some();
        if was_up {
            inner.follow();
        }
    }

    /// Drive the veil toward `phase`'s atmospheric density (when `shown` is
    /// true) or clear to `0.0` (when `shown` is false).
    pub fn set_phase(&self, phase: Phase, shown: bool, animate: bool) {
        let inner = &self.inner;
        inner.phase.set(phase);
        inner.active.set(shown);
        let target = if shown {
            phase.veil_alpha(swaypplet_ui::theme::shown().mode)
        } else {
            0.0
        };
        inner.drive_to(target, animate);
    }

    /// Refresh the veil density after a live Dark/Light theme change while
    /// Helm is open.
    pub fn refresh_theme(&self) {
        let inner = &self.inner;
        if !inner.active.get() {
            return;
        }
        let target = inner
            .phase
            .get()
            .veil_alpha(swaypplet_ui::theme::shown().mode);
        inner.drive_to(target, true);
    }

    /// Fade the veil smoothly out to `0.0` over `--motion-exit` (called in
    /// lockstep with `Reveal::hide()`).
    pub fn fade_out(&self) {
        self.inner.active.set(false);
        self.inner.drive_to(0.0, true);
    }

    /// Immediately take the veil down with zero lingering frames (called on
    /// panel unmap or instant hides such as screenshot/lock, and when Helm
    /// is dropped).
    pub fn hide_now(&self) {
        self.inner.active.set(false);
        self.inner.clear_now();
    }

    #[cfg(test)]
    pub(crate) fn is_up_for_test(&self) -> bool {
        self.inner.sheet.borrow().is_some()
    }
}

impl Inner {
    fn drive_to(self: &Rc<Self>, target: f64, animate: bool) {
        let target = target.clamp(0.0, 1.0);
        // Already down and aiming for 0: nothing to do.
        if target <= 0.0 && self.sheet.borrow().is_none() {
            self.clear_now();
            return;
        }
        let animate = animate && anim::scale() > 0.0;
        let enter_ms = anim::ms(swaypplet_tokens::motion::ENTER);
        let exit_ms = anim::ms(swaypplet_tokens::motion::EXIT);
        self.run.set(self.run.get().toward(
            glib::monotonic_time(),
            target,
            enter_ms,
            exit_ms,
            animate,
        ));
        self.follow();
    }

    /// Put the veil where the run is now, and keep it on the run until that
    /// has ended.
    fn follow(self: &Rc<Self>) {
        if self.step(glib::monotonic_time()) {
            self.stop();
            return;
        }
        // Safety fallback in case a headless/off output ticks no frame clock.
        let left = self.run.get().span_us.max(0) as u64;
        let weak = Rc::downgrade(self);
        self.guard.arm(
            Duration::from_micros(left) + Duration::from_millis(250),
            move || {
                if let Some(inner) = weak.upgrade() {
                    inner.stop();
                    if !inner.step(i64::MAX) {
                        inner.follow();
                    }
                }
            },
        );
        if self.tick.borrow().is_some() {
            return;
        }
        let Some(window) = self.clock.upgrade() else {
            return;
        };
        let weak: Weak<Inner> = Rc::downgrade(self);
        let id = window.add_tick_callback(move |_, clock| {
            let Some(inner) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !inner.step(clock.frame_time()) {
                return glib::ControlFlow::Continue;
            }
            inner.tick.borrow_mut().take();
            inner.guard.cancel();
            glib::ControlFlow::Break
        });
        *self.tick.borrow_mut() = Some(id);
    }

    /// Show the run at `now`. True once it has ended and its end is on
    /// screen.
    fn step(&self, now: i64) -> bool {
        let mut run = self.run.get();
        let ended = run.ended(now);
        if ended && run.to <= 0.0 {
            self.sheet.take();
            self.run.set(VeilRun::CLEAR);
            return true;
        }
        let mut slot = self.sheet.borrow_mut();
        if slot.as_ref().is_some_and(FlatSheet::is_closed) {
            *slot = None;
        }
        if slot.is_none() {
            *slot = FlatSheet::new(Namespace::HelmVeil, self.monitor.upgrade().as_ref());
        }
        // A compositor without the protocols: Helm goes without a veil.
        let Some(sheet) = slot.as_mut() else {
            return true;
        };
        if sheet.set(run.at(now)) {
            return ended;
        }
        // Not placed yet. The fade starts when it can be seen, so that a
        // slow open does not begin it halfway.
        if run.span_us > 0 && run.from <= 0.0 && now != i64::MAX {
            run.t0_us = now;
            self.run.set(run);
        }
        false
    }

    fn stop(&self) {
        if let Some(id) = self.tick.borrow_mut().take() {
            id.remove();
        }
        self.guard.cancel();
    }

    fn clear_now(&self) {
        self.stop();
        self.run.set(VeilRun::CLEAR);
        self.sheet.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn veil_enter_and_exit_curves_progress_monotonically() {
        let enter = VeilRun::CLEAR.toward(0, 0.22, 300.0, 200.0, true);
        assert!(enter.entering);
        assert_eq!(enter.span_us, 300_000);
        assert_eq!(enter.at(0), 0.0);
        assert_eq!(enter.at(300_000), 0.22);
        // Decelerate curve covers more than half the distance by midpoint.
        assert!(enter.at(150_000) > 0.11);

        let exit = enter.toward(300_000, 0.0, 300.0, 200.0, true);
        assert!(!exit.entering);
        assert_eq!(exit.span_us, 200_000);
        assert!((exit.at(300_000) - 0.22).abs() < 1e-9);
        assert_eq!(exit.at(500_000), 0.0);
        // Accelerate curve leaves slowly at first and gathers speed.
        assert!(exit.at(400_000) > 0.11);
    }

    #[test]
    fn mid_flight_reversal_starts_from_current_opacity_without_jumping() {
        let enter = VeilRun::CLEAR.toward(0, 0.22, 300.0, 200.0, true);
        let mid_alpha = enter.at(80_000);
        assert!(mid_alpha > 0.0 && mid_alpha < 0.22);

        let back = enter.toward(80_000, 0.0, 300.0, 200.0, true);
        assert!(!back.entering);
        assert!((back.at(80_000) - mid_alpha).abs() < 1e-9);
        assert!(back.span_us > 0 && back.span_us <= 200_000);
        assert_eq!(back.at(80_000 + back.span_us), 0.0);
    }

    #[test]
    fn reduced_motion_or_no_animate_snaps_immediately() {
        let snap_in = VeilRun::CLEAR.toward(10, 0.34, 300.0, 200.0, false);
        assert!(snap_in.ended(10));
        assert_eq!(snap_in.at(10), 0.34);

        let snap_out = snap_in.toward(20, 0.0, 300.0, 200.0, false);
        assert!(snap_out.ended(20));
        assert_eq!(snap_out.at(20), 0.0);
    }
}
