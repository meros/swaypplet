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
//!   rendered as a single GPU `GskColorNode` (zero texture upload), animated
//!   on the shared motion scale (`--motion-enter` decelerate / `--motion-exit`
//!   accelerate), and unmapped whenever at `0.0` so `Rest`, `GradingRail`,
//!   `QuakeCurtain`, and closed states pay zero frame or compositor cost.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib, graphene};

use swaypplet_base::spawn::Timeout;
use swaypplet_ui::anim;
use swaypplet_ui::shell::{KeyboardMode, Layer, Namespace, Surface};

use crate::phase::Phase;

/// Reference delta for proportional mid-flight duration scaling (`Triptych`
/// dark veil density). Smaller partial reversals (e.g. `0.08 -> 0.0` on a quick
/// Backspace or `GradingRail` latch) finish proportionally snappier down to
/// `MIN_PROPORTIONAL_SCALE` of the token duration.
const REF_DELTA: f64 = 0.22;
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
    inner: Option<Rc<Inner>>,
}

struct Inner {
    surface: Surface,
    sheet: VeilSheet,
    run: Cell<VeilRun>,
    phase: Cell<Phase>,
    active: Cell<bool>,
    tick: RefCell<Option<gtk4::TickCallbackId>>,
    guard: Timeout,
}

impl StageVeil {
    /// Build a hidden, click-through `Layer::Top` veil surface owned by `app`.
    /// Returns a no-op handle if the panel window has no `GtkApplication`.
    pub fn new(app: Option<&gtk4::Application>) -> Self {
        let Some(app) = app else {
            return Self { inner: None };
        };
        let surface = Surface::builder(app, Namespace::HelmVeil)
            .layer(Layer::Top)
            .fill()
            .over_exclusive_zones()
            .keyboard(KeyboardMode::None)
            .no_card()
            .build();

        let sheet = VeilSheet::new();
        sheet.set_hexpand(true);
        sheet.set_vexpand(true);
        sheet.set_can_target(false);
        sheet.set_opacity(0.0);
        surface.root().append(&sheet);

        // Keep the veil strictly click-through on every map so pointer events
        // reach Helm's Layer::Overlay backdrop handler and never block input.
        {
            let surf = surface.clone();
            surface.window().connect_map(move |_| {
                surf.set_click_through(true);
            });
        }

        let inner = Rc::new(Inner {
            surface,
            sheet,
            run: Cell::new(VeilRun::CLEAR),
            phase: Cell::new(Phase::Rest),
            active: Cell::new(false),
            tick: RefCell::new(None),
            guard: Timeout::new(),
        });

        Self { inner: Some(inner) }
    }

    /// Pin the veil to the same monitor Helm opened on.
    pub fn set_monitor(&self, monitor: Option<&gdk::Monitor>) {
        if let Some(inner) = &self.inner {
            inner.surface.set_monitor(monitor);
        }
    }

    /// Drive the veil toward `phase`'s atmospheric density (when `shown` is
    /// true) or clear to `0.0` (when `shown` is false).
    pub fn set_phase(&self, phase: Phase, shown: bool, animate: bool) {
        let Some(inner) = &self.inner else { return };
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
        let Some(inner) = &self.inner else { return };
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
        let Some(inner) = &self.inner else { return };
        inner.active.set(false);
        inner.drive_to(0.0, true);
    }

    /// Immediately unmap the veil with zero lingering frames (called on panel
    /// unmap or instant hides such as screenshot/lock).
    pub fn hide_now(&self) {
        let Some(inner) = &self.inner else { return };
        inner.active.set(false);
        inner.clear_now();
    }

    /// Destroy the veil's layer surface and stop all callbacks (`Panel::drop`).
    pub fn teardown(&self) {
        let Some(inner) = &self.inner else { return };
        inner.active.set(false);
        inner.stop_tick();
        inner.guard.cancel();
        inner.surface.teardown();
    }

    #[cfg(test)]
    pub(crate) fn window_for_test(&self) -> Option<gtk4::Window> {
        self.inner.as_ref().map(|i| i.surface.window().clone())
    }
}

impl Inner {
    fn drive_to(self: &Rc<Self>, target: f64, animate: bool) {
        let target = target.clamp(0.0, 1.0);
        let win = self.surface.window();

        // Already hidden and aiming for 0: keep unmapped and touch nothing.
        if target <= 0.0 && !win.is_visible() {
            self.stop_tick();
            self.guard.cancel();
            self.run.set(VeilRun::CLEAR);
            self.sheet.set_opacity(0.0);
            return;
        }

        let animate = animate && anim::scale() > 0.0;
        let now = glib::monotonic_time();
        let enter_ms = anim::ms(swaypplet_tokens::motion::ENTER);
        let exit_ms = anim::ms(swaypplet_tokens::motion::EXIT);
        let run = self
            .run
            .get()
            .toward(now, target, enter_ms, exit_ms, animate);
        self.run.set(run);

        if run.ended(now) {
            self.land(run.to);
            return;
        }

        self.sheet.set_opacity(run.at(now));
        if !win.is_visible() {
            self.surface.show();
        }
        self.ensure_tick();

        // Safety fallback in case a headless/off output ticks no frame clock.
        let weak = Rc::downgrade(self);
        let guard_after =
            Duration::from_micros(run.span_us.max(0) as u64) + Duration::from_millis(250);
        self.guard.arm(guard_after, move || {
            if let Some(inner) = weak.upgrade() {
                inner.land(inner.run.get().to);
            }
        });
    }

    fn ensure_tick(self: &Rc<Self>) {
        if self.tick.borrow().is_some() {
            return;
        }
        let weak: Weak<Inner> = Rc::downgrade(self);
        let id = self.surface.window().add_tick_callback(move |_, clock| {
            let Some(inner) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            let run = inner.run.get();
            inner.sheet.set_opacity(run.at(now));
            if !run.ended(now) {
                return glib::ControlFlow::Continue;
            }
            inner.tick.borrow_mut().take();
            inner.land(run.to);
            glib::ControlFlow::Break
        });
        *self.tick.borrow_mut() = Some(id);
    }

    fn stop_tick(&self) {
        if let Some(id) = self.tick.borrow_mut().take() {
            id.remove();
        }
    }

    fn land(&self, alpha: f64) {
        self.stop_tick();
        self.guard.cancel();
        let alpha = alpha.clamp(0.0, 1.0);
        let now = glib::monotonic_time();
        self.run.set(VeilRun {
            from: alpha,
            to: alpha,
            t0_us: now,
            span_us: 0,
            entering: false,
        });
        self.sheet.set_opacity(alpha);
        if alpha <= 0.0 {
            if self.surface.window().is_visible() {
                self.surface.hide();
            }
        } else if !self.surface.window().is_visible() {
            self.surface.show();
        }
    }

    fn clear_now(&self) {
        self.stop_tick();
        self.guard.cancel();
        self.run.set(VeilRun::CLEAR);
        self.sheet.set_opacity(0.0);
        if self.surface.window().is_visible() {
            self.surface.hide();
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct VeilSheet;

    #[glib::object_subclass]
    impl ObjectSubclass for VeilSheet {
        const NAME: &'static str = "SwayppletHelmVeil";
        type Type = super::VeilSheet;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for VeilSheet {}

    impl WidgetImpl for VeilSheet {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let w = self.obj();
            snapshot.append_color(
                &gdk::RGBA::BLACK,
                &graphene::Rect::new(0.0, 0.0, w.width() as f32, w.height() as f32),
            );
        }
    }
}

glib::wrapper! {
    /// Single-node solid black sheet modulated by widget opacity.
    pub struct VeilSheet(ObjectSubclass<imp::VeilSheet>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl VeilSheet {
    fn new() -> Self {
        glib::Object::new()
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
