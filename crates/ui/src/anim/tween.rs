//! A run of frames with no surface of its own, and a number eased over one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::{glib, prelude::*};

use super::{animations_enabled, ms, standard};

struct FramesInner {
    pub(super) tick: RefCell<Option<gtk4::TickCallbackId>>,
    guard: posture_base_core::spawn::Timeout,
    done: RefCell<Option<Box<dyn FnOnce()>>>,
}

/// Linear progress 0..1 over `ms`, one call per frame, for a change that has
/// no surface of its own to animate: the theme's colours fading, the glass
/// material following them. It rides the frame clock of a window already on
/// screen, so it ticks at the display's rate and only while something is
/// drawn; with no window mapped there is nothing to fade and
/// [`Frames::start`] answers `None`, so the caller jumps to the end.
///
/// `done` runs once at the end, on the frame that reaches 1 (`frame` is not
/// called with 1 itself), or `ms` + 250 ms after the start if that window
/// stopped drawing on the way: a fade never outlives its duration by more
/// than that. [`Frames::cancel`] stops it without calling either.
#[derive(Clone)]
pub struct Frames(Rc<FramesInner>);

impl Frames {
    pub fn start(
        ms: f64,
        frame: impl Fn(f64) + 'static,
        done: impl FnOnce() + 'static,
    ) -> Option<Frames> {
        let widget = gtk4::Window::list_toplevels()
            .into_iter()
            .find(|w| w.is_mapped())?;
        let this = Frames(Rc::new(FramesInner {
            tick: RefCell::new(None),
            guard: posture_base_core::spawn::Timeout::new(),
            done: RefCell::new(Some(Box::new(done))),
        }));
        let span_us = (ms * 1000.0).max(1.0);
        let start = Cell::new(None::<i64>);
        let inner = this.0.clone();
        let id = widget.add_tick_callback(move |_, clock| {
            let now = clock.frame_time();
            let t0 = start.get().unwrap_or_else(|| {
                start.set(Some(now));
                now
            });
            let t = (now - t0) as f64 / span_us;
            if t < 1.0 {
                frame(t);
                return glib::ControlFlow::Continue;
            }
            // Returning Break removes this callback; forget the id so a
            // cancel from inside `done` does not remove it a second time.
            drop(inner.tick.borrow_mut().take());
            Frames(inner.clone()).end(true);
            glib::ControlFlow::Break
        });
        *this.0.tick.borrow_mut() = Some(id);
        let inner = this.0.clone();
        this.0.guard.arm(
            std::time::Duration::from_millis(ms.round() as u64 + 250),
            move || Frames(inner).end(true),
        );
        Some(this)
    }

    /// Stop without calling `done`. Idempotent.
    pub fn cancel(&self) {
        self.end(false);
    }

    fn end(&self, call_done: bool) {
        if let Some(id) = self.0.tick.borrow_mut().take() {
            id.remove();
        }
        self.0.guard.cancel();
        let done = self.0.done.borrow_mut().take();
        if call_done && let Some(done) = done {
            done();
        }
    }
}

/// A drawn number (a fill, a hairline's length) eased from where it is to
/// a new target over a motion token, on [`Frames`]. A new target mid-way
/// starts from the value on screen, so repeated changes read as one
/// continuous sweep; reduced motion, or no window drawing, jumps.
#[derive(Clone, Default)]
pub struct Tween {
    pub(super) shown: Rc<Cell<f64>>,
    pub(super) run: Rc<RefCell<Option<Frames>>>,
}

impl Tween {
    /// The value to draw now.
    pub fn value(&self) -> f64 {
        self.shown.get()
    }

    /// Ease toward `target` over `m`, calling `draw` on every frame of the
    /// way and once at the end.
    pub fn to(&self, target: f64, m: posture_tokens::motion::Motion, draw: impl Fn() + 'static) {
        if let Some(run) = self.run.borrow_mut().take() {
            run.cancel();
        }
        let from = self.shown.get();
        if !animations_enabled() || from == target {
            self.shown.set(target);
            draw();
            return;
        }
        let draw = Rc::new(draw);
        let frame = {
            let (shown, draw) = (self.shown.clone(), draw.clone());
            move |t: f64| {
                shown.set(tween_at(from, target, t));
                draw();
            }
        };
        let done = {
            let (shown, draw, run) = (self.shown.clone(), draw.clone(), self.run.clone());
            move || {
                run.borrow_mut().take();
                shown.set(target);
                draw();
            }
        };
        match Frames::start(ms(m), frame, done) {
            Some(run) => *self.run.borrow_mut() = Some(run),
            None => {
                self.shown.set(target);
                draw();
            }
        }
    }
}

/// Where a [`Tween`] from `from` to `to` is at progress `t`, on the
/// [`standard`] curve: it moves between two on-screen states.
pub(super) fn tween_at(from: f64, to: f64, t: f64) -> f64 {
    from + (to - from) * standard(t)
}
