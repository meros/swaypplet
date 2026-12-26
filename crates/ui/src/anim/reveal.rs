//! The shared show and hide of every glass surface.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::{glib, prelude::*};
use gtk4_layer_shell::LayerShell;

use super::compositor::{
    Motion, motion_support, request_motion, restate_layer_blur, set_layer_blur,
};
use super::slide::SlideBin;
use super::{accelerate, animations_enabled, decelerate, ms, standard};

/// The glass-pane opacity channel for a fade between `from` and `to` at
/// linear progress `t`.
///
/// Zero is the only boundary the compositor cannot follow. swayfx frosts
/// every pixel with alpha above zero at full strength and offers no ramp, so
/// a pane at 0.3 is not a third-frosted card: it is a *fully* frosted
/// rectangle wearing a third of its tint, which reads as a darkened square
/// with nothing in it. Crossing that boundary is therefore a step, taken in
/// a single frame, so the tint arrives and leaves with the frost.
///
/// A 90 ms ramp used to cross it instead, and those ~5 frames at each end
/// were the darkened square. Between two frosted states there is no such
/// mismatch — both are fully frosted — so an ordinary eased ramp is right,
/// which is what the collapsed stack's dimming wants.
pub fn glass_channel(from: f64, to: f64, t: f64) -> f64 {
    if from == 0.0 {
        return if t > 0.0 { to } else { from };
    }
    if to == 0.0 {
        return if t >= 1.0 { to } else { from };
    }
    from + (to - from) * standard(t)
}

/// The alpha of an entrance's first frame: nothing to the eye, and not zero.
/// A compositor may leave a surface at zero out of its scene and send it no
/// frame callback, and GTK waits for that one before the next tick: the fade
/// would never move, with the surface up and holding the keyboard.
const FIRST_FRAME_ALPHA: f64 = 0.01;

pub(super) struct RevealInner {
    pub(super) window: gtk4::Window,
    pane: gtk4::Widget,
    content: RefCell<Option<gtk4::Widget>>,
    pub(super) slide: RefCell<Option<(SlideBin, f64)>>,
    pub(super) shown: Cell<bool>,
    pub(super) tick: RefCell<Option<gtk4::TickCallbackId>>,
    /// The compositor's own alpha for this surface, when it offers one. Bound
    /// on the first show, because the surface does not exist before that.
    pub(super) alpha: RefCell<Option<posture_base_gtk::alpha::SurfaceAlpha>>,
    /// Whether this surface is counted among its namespace's glass
    /// ([`set_layer_blur`]). Counted once per showing, however many times
    /// `show` is called while it is up, and given back exactly once: by the
    /// hide, or by [`Reveal::release`] for a surface torn down while shown.
    counted: Cell<bool>,
    /// When the surface's first frame since it mapped was committed, on the
    /// monotonic clock (µs); `None` until it is. An entrance runs from there.
    pub(super) painted: Rc<Cell<Option<i64>>>,
    /// Run once the hide has finished and the surface is unmapped. A caller
    /// that owns the surface (one card of a stack, say) drops it here.
    on_hidden: RefCell<Option<Box<dyn Fn()>>>,
}

/// One show/hide transition for every glass surface (motion on glass, see
/// the module header): the pane's tint rides [`glass_channel`], the content
/// fades eased over the full duration, an optional [`SlideBin`] adds the
/// directional settle, and the window unmaps only once the exit finishes.
/// Respects reduced motion ([`animations_enabled`]) by jumping.
///
/// Fade and settle are one timeline, not two. [`animate`](Reveal::animate)
/// drives the [`SlideBin`] from its own tick, off the same start stamp, the
/// same duration and the same curve as the alpha — so the two cannot disagree
/// about when the transition is over or about where it is in the middle. They
/// used to: the settle ran on [`standard`] while the fade ran on
/// [`decelerate`]/[`accelerate`], which on the way out is a decelerating
/// motion against an accelerating fade. The card did 90 % of its travel in the
/// first 60 % of the exit, then sat still for the rest while the alpha, which
/// had barely moved, collapsed — a jerk, a pause, and a card that blinked out
/// of a standstill. Both directions now use the fade's own curve, which is
/// also what `docs/MOTION.md` prescribes for a thing arriving or leaving;
/// [`standard`] stays what it is documented to be, the curve between two
/// *on-screen* states, and [`SlideBin::slide_to`]'s callers are all of those.
#[derive(Clone)]
pub struct Reveal {
    pub(super) inner: Rc<RevealInner>,
}

impl Reveal {
    /// `pane` is the widget whose CSS carries the frosted card background —
    /// its alpha is what swayfx stencils blur against, so [`Reveal`] owns
    /// its opacity outright and lands it on exactly 0.0 when hidden.
    pub fn new(window: &gtk4::Window, pane: &impl IsA<gtk4::Widget>) -> Self {
        Reveal {
            inner: Rc::new(RevealInner {
                window: window.clone(),
                pane: pane.clone().upcast(),
                content: RefCell::new(None),
                slide: RefCell::new(None),
                shown: Cell::new(false),
                tick: RefCell::new(None),
                alpha: RefCell::new(None),
                counted: Cell::new(false),
                painted: Rc::default(),
                on_hidden: RefCell::new(None),
            }),
        }
    }

    /// Everything drawn on the glass; fades over the full enter/exit
    /// duration. Without one, pane and content fade as a single channel.
    pub fn set_content(&self, content: &impl IsA<gtk4::Widget>) {
        *self.inner.content.borrow_mut() = Some(content.clone().upcast());
    }

    /// Drive the material outright, for a gesture that is following a finger
    /// rather than playing a transition. Cancels any transition in flight.
    pub fn set_alpha(&self, a: f64) {
        self.cancel_tick();
        self.set_material_alpha(a);
        if let Some(c) = &*self.inner.content.borrow() {
            c.set_opacity(if self.inner.alpha.borrow().is_some() {
                1.0
            } else {
                a
            });
        }
    }

    /// Give up the compositor alpha handle while the surface it is bound to
    /// still exists.
    ///
    /// `wp_alpha_modifier_surface_v1` must be destroyed *before* its
    /// `wl_surface`: once the surface is gone, every request on the handle,
    /// the destructor included, is a fatal protocol error (see
    /// [`crate::alpha`]). [`release`](Self::release) does it for a surface
    /// about to be destroyed, which `shell::Surface`'s teardown calls first.
    fn release_alpha(&self) {
        drop(self.inner.alpha.borrow_mut().take());
    }

    /// Let go of everything this Reveal holds on the compositor's side, for
    /// a surface about to be destroyed: the alpha handle (see
    /// [`release_alpha`](Self::release_alpha)) and, when the surface is
    /// still counted as showing, its share of the namespace's glass. A
    /// surface destroyed while up used to keep its count forever, and the
    /// namespace then never saw its last surface leave.
    pub fn release(&self) {
        self.cancel_tick();
        self.release_alpha();
        if self.inner.counted.replace(false) {
            set_layer_blur(self.inner.window.namespace(), false, || {});
        }
    }

    /// Pair the fade with a settle: `bin` translates from `px` below its
    /// resting spot to 0 on show and back on hide, on the fade's own tick and
    /// curve (see the type's docs).
    pub fn slide(self, bin: &SlideBin, px: f64) -> Self {
        *self.inner.slide.borrow_mut() = Some((bin.clone(), px));
        self
    }

    /// Called once the exit has finished and the surface is unmapped. Only
    /// one hook; setting it again replaces the previous one.
    pub fn connect_hidden(&self, f: impl Fn() + 'static) {
        *self.inner.on_hidden.borrow_mut() = Some(Box::new(f));
    }

    /// Logical state: what the surface is transitioning toward.
    pub fn is_shown(&self) -> bool {
        self.inner.shown.get()
    }

    pub fn show(&self) {
        let inner = &self.inner;
        inner.shown.set(true);
        let was_visible = inner.window.is_visible();
        // Map first, enable the material second. The surface maps with no
        // effect on it, so the compositor has no effect state to initialise
        // and there is no black transition frame. The enable then goes out
        // over async IPC and lands a frame or two into the fade, which costs
        // nothing: the material's weight rides the same alpha modifier the
        // fade drives (see set_material_alpha), so a surface at 0.1 gets a
        // material at 0.1 whether the enable has arrived yet or not.
        inner.window.set_visible(true);
        if !was_visible {
            self.watch_first_paint();
        }
        // Rebind when the handle has nothing left to speak to. GDK builds a
        // new `wl_surface` for a window it re-realizes, and an alpha handle
        // is bound to the surface it was made for, not to the window — so a
        // surface that came back needs a new one or the material never fades
        // again (and, before `is_valid`, took the process down instead).
        let rebind = inner
            .alpha
            .borrow()
            .as_ref()
            .is_none_or(|alpha| !alpha.is_valid());
        if rebind {
            *inner.alpha.borrow_mut() =
                posture_base_gtk::alpha::SurfaceAlpha::attach(&inner.window);
        }
        if inner.window.is_layer_window() {
            if !inner.counted.replace(true) {
                set_layer_blur(inner.window.namespace(), true, || {});
            }
            if inner.alpha.borrow().is_some()
                && let (Some(ns), Some((bin, px))) =
                    (inner.window.namespace(), &*inner.slide.borrow())
            {
                request_motion(&ns, bin, *px);
            }
        }
        if !animations_enabled() {
            self.cancel_tick();
            if let Some(a) = &*inner.alpha.borrow() {
                a.set(1.0);
            }
            inner.pane.set_opacity(1.0);
            if let Some(c) = &*inner.content.borrow() {
                c.set_opacity(1.0);
            }
            if let Some((bin, _)) = &*inner.slide.borrow() {
                bin.jump_to(0.0);
            }
            return;
        }
        // Start from the fully hidden pose on a fresh map OR a parked
        // surface (pane at exactly 0) — instant-hide paths (window unmapped
        // without hide()) would otherwise skip the enter transition.
        if !was_visible || self.material_alpha() == 0.0 {
            self.set_material_alpha(0.0);
            if let Some(c) = &*inner.content.borrow() {
                c.set_opacity(if inner.alpha.borrow().is_some() {
                    1.0
                } else {
                    0.0
                });
            }
            if let Some((bin, px)) = &*inner.slide.borrow() {
                bin.jump_to(if self.client_slides() { *px } else { 0.0 });
            }
        }
        self.animate(true);
    }

    /// When the transition asked for at `asked` begins to run; `None` while
    /// it has to wait, which every tick of it asks again.
    ///
    /// An exit begins at once. An entrance begins when there is something to
    /// see: the first frame of a surface waits for its buffers, tens of ms
    /// for one that spans a 4K output, and a fade timed from the show spent
    /// that wait unseen and came in half way.
    fn started(&self, entering: bool, asked: i64) -> Option<i64> {
        if !entering {
            return Some(asked);
        }
        if let Some(painted) = self.inner.painted.get() {
            return Some(asked.max(painted));
        }
        // Pending, for the commit that carries the first buffer: `set`
        // commits by itself, and there is no buffer yet.
        if let Some(alpha) = &*self.inner.alpha.borrow()
            && alpha.get() < FIRST_FRAME_ALPHA
        {
            alpha.set_pending(FIRST_FRAME_ALPHA);
        }
        None
    }

    /// Note when the frame that puts this surface on screen is committed.
    fn watch_first_paint(&self) {
        let painted = self.inner.painted.clone();
        let Some(clock) = self.inner.window.frame_clock() else {
            painted.set(Some(glib::monotonic_time()));
            return;
        };
        painted.set(None);
        let id: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
        let handler = id.clone();
        id.set(Some(clock.connect_after_paint(move |clock| {
            painted.set(Some(glib::monotonic_time()));
            if let Some(id) = handler.take() {
                clock.disconnect(id);
            }
        })));
    }

    pub fn hide(&self) {
        let inner = &self.inner;
        inner.shown.set(false);
        if !animations_enabled() || !inner.window.is_visible() {
            self.cancel_tick();
            self.finish_hide();
            return;
        }
        self.animate(false);
    }

    /// Whether this Reveal moves its SlideBin itself. Only when sway cannot:
    /// with the alpha modifier bound, the surface is a layer surface and sway
    /// has the motion option, sway moves the whole surface from the same
    /// alpha, and the card redraws nothing to move.
    fn client_slides(&self) -> bool {
        let inner = &self.inner;
        if inner.alpha.borrow().is_none() || !inner.window.is_layer_window() {
            return true;
        }
        if inner.window.namespace().is_none() {
            return true;
        }
        motion_support() == Motion::Client
    }

    /// The material's current opacity: the compositor's number when it owns
    /// it, the pane widget's alpha otherwise.
    pub(super) fn material_alpha(&self) -> f64 {
        match &*self.inner.alpha.borrow() {
            Some(a) => a.get(),
            None => self.inner.pane.opacity(),
        }
    }

    /// Drive the material. With `wp_alpha_modifier_v1` this is one number for
    /// pane, frost and content together, which is what makes the frost fade
    /// at all; the pane widget then stays fully opaque and the content stops
    /// needing a fade of its own. Without it, the old split stands: the pane
    /// carries the tint and the content fades on top of it.
    fn set_material_alpha(&self, a: f64) {
        match &*self.inner.alpha.borrow() {
            Some(m) => {
                // `set` commits the surface itself, so the number lands on
                // this frame without a redraw. A queue_draw here used to
                // repaint the whole card every frame of every fade, and each
                // of those commits cost the compositor a new outline for the
                // glass.
                m.set(a);
                self.inner.pane.set_opacity(1.0);
            }
            None => self.inner.pane.set_opacity(a),
        }
    }

    fn cancel_tick(&self) {
        if let Some(id) = self.inner.tick.take() {
            id.remove();
        }
    }

    /// Hide fully: opacities land on exactly 0.0 and the surface UNMAPS, so
    /// interaction with whatever is behind resumes unconditionally. The
    /// frost is dropped first and the unmap waits for sway's acknowledgment
    /// — unmapping a blurred surface flashes a black frame, and a mapped
    /// alpha-0 one keeps a stale frost, so effects-off-then-unmap is the only
    /// clean exit (see [`set_layer_blur`]). A show() racing the
    /// acknowledgment wins: the unmap is skipped.
    fn finish_hide(&self) {
        let inner = &self.inner;
        self.set_material_alpha(0.0);
        if let Some(c) = &*inner.content.borrow() {
            c.set_opacity(0.0);
        }
        if let Some((bin, px)) = &*inner.slide.borrow() {
            bin.jump_to(*px);
        }
        if !inner.window.is_visible() {
            self.hidden();
            return;
        }
        if inner.window.is_layer_window() && inner.counted.replace(false) {
            let this = self.clone();
            set_layer_blur(inner.window.namespace(), false, move || {
                if this.inner.shown.get() {
                    // A show() beat the reply here and counted the surface
                    // again. Its enable went out on a connection of its own
                    // and may have reached sway before this disable, so the
                    // enable is restated; the count is already right.
                    restate_layer_blur(this.inner.window.namespace());
                } else {
                    this.inner.window.set_visible(false);
                    this.hidden();
                }
            });
        } else {
            inner.window.set_visible(false);
            self.hidden();
        }
    }

    /// Announce the surface is gone. Taken rather than borrowed, so a hook
    /// that drops the Reveal it belongs to cannot re-enter it.
    fn hidden(&self) {
        let hook = self.inner.on_hidden.borrow_mut().take();
        if let Some(f) = hook {
            f();
        }
        // What the surface held is free now; give it back.
        posture_base_core::process_tune::trim_soon();
    }

    /// Drive pane, content and settle from their *current* values toward the
    /// target, so retriggers mid-transition reverse smoothly.
    fn animate(&self, entering: bool) {
        self.cancel_tick();
        let inner = &self.inner;
        let compositor_owns = inner.alpha.borrow().is_some();
        let pane_from = self.material_alpha();
        let content_from = inner.content.borrow().as_ref().map(|c| c.opacity());
        // Where the settle starts and ends, resolved once: a hide that
        // interrupts a show has to carry on from the offset the show reached,
        // exactly as the alpha does.
        let client_slides = self.client_slides();
        if !client_slides && let Some((bin, _)) = &*inner.slide.borrow() {
            bin.jump_to(0.0);
        }
        let slide = inner
            .slide
            .borrow()
            .as_ref()
            .filter(|_| client_slides)
            .and_then(|(bin, px)| {
                let from = bin.offset();
                let to = if entering { 0.0 } else { *px };
                (from != to).then(|| (bin.clone(), from, to))
            });
        let target = if entering { 1.0 } else { 0.0 };
        let total = ms(if entering {
            posture_tokens::motion::ENTER
        } else {
            posture_tokens::motion::EXIT
        });
        // Arriving decelerates into place; leaving gathers speed and goes.
        // One curve for both directions made every surface hesitate on its
        // way out. See docs/MOTION.md.
        let ease: fn(f64) -> f64 = if entering { decelerate } else { accelerate };
        let asked = glib::monotonic_time();
        let this = self.clone();
        let id = inner.pane.add_tick_callback(move |_, _| {
            let Some(start) = this.started(entering, asked) else {
                return glib::ControlFlow::Continue;
            };
            let t = (((glib::monotonic_time() - start) as f64 / 1000.0) / total).clamp(0.0, 1.0);
            let e = ease(t);
            // One `e` for both channels, so the card is exactly as far along
            // its travel as it is along its fade, in every frame.
            if let Some((bin, from, to)) = &slide {
                bin.jump_to(from + (to - from) * e);
            }
            if compositor_owns {
                // Material and content are one object now, eased together.
                this.set_material_alpha(pane_from + (target - pane_from) * e);
            } else {
                this.set_material_alpha(glass_channel(pane_from, target, t));
                if let (Some(from), Some(c)) = (content_from, this.inner.content.borrow().as_ref())
                {
                    c.set_opacity(from + (target - from) * e);
                }
            }
            if t >= 1.0 {
                this.inner.tick.take();
                if !entering {
                    this.finish_hide();
                }
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        *inner.tick.borrow_mut() = Some(id);
    }
}
