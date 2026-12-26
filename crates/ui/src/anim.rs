//! Shared motion scale for all animated surfaces.
//!
//! The scale, the curves and the reasoning are in `docs/MOTION.md`. This
//! module implements the Rust half; the generator's `--motion-*` tokens
//! (`crates/tokens/src/`, used by `crates/ui/data/css/`) are the CSS half,
//! and the two evaluate the same curves so a card driven from here and a
//! label driven from a stylesheet move together.
//!
//! Three curves, from Material 3's standard set: [`standard`] between two
//! on-screen states, [`decelerate`] for anything arriving, [`accelerate`] for
//! anything leaving. Durations: the motion tokens' exit, enter and move,
//! always through [`ms`]; the micro, emphasis and dwell tiers are CSS-only
//! and live in the stylesheet.
//!
//! # Motion on glass: split the pane from the content
//!
//! swayfx composites layer_effects blur at full strength behind any surface
//! pixel with alpha > 0 — scenefx's `blur_ignore_transparent` is a stencil
//! that discards only pixels with alpha exactly 0 (tex.frag:
//! `if (discard_transparent && gl_FragColor.a == 0.0) discard;`), and blur
//! strength never scales with layer-surface alpha (verified against swayfx
//! 0.5.3; `layer_effects` has no radius/strength either, so there is no
//! compositor-side ramp to drive). The frost is binary. What made the old
//! single crossfade read as a flash was the frost arriving *without its
//! tint*: for most of a 300 ms fade the card was a fully frosted, slightly
//! darkened rectangle carrying almost none of its own color.
//!
//! The recipe, per Apple's material rule (never alpha-fade the effect view;
//! fade what sits on it): the *pane* — the widget whose CSS carries the
//! frosted card background — steps straight to full tint so tint and frost
//! land in the same frame, while the *content* on it fades over the full
//! enter or exit token. Exits mirror it: content fades first, and the
//! pane drops from full tint to exactly 0.0 (the stencil threshold) in one
//! frame at the end. Ramping the pane across that boundary is what produced
//! a darkened square, because every intermediate alpha is fully frosted and
//! only partly tinted; [`glass_channel`] carries the argument. [`Reveal`]
//! packages this; surfaces with a directional entrance add a short
//! [`SLIDE_PX`] settle on top. This is now every surface: the lock screen
//! used to ramp a real GSK sigma on a client-side pane, and the compositor
//! draws its glass too since it gained a session-lock material.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::{glib, graphene, prelude::*, subclass::prelude::*};
use gtk4_layer_shell::LayerShell;

// Anything that moves plays the tokens of `posture_tokens::motion`
// through [`ms`] (docs/design-system.md §3.8).
// The scale's other three tiers — micro (150ms), emphasis (400ms) and dwell
// (500ms) — have no Rust consumer. Micro is below the threshold where a
// hand-driven tick is worth its wakeups, and the other two are only ever
// keyframes: emphasis lost its last caller when the field's glyph marks went,
// and the tier lives on in crates/ui/data/css/components/ where the verdict
// animations are.
// They are declared there rather than sitting in this file as dead constants
// that look authoritative and govern nothing.

/// Travel distance of the settle that accompanies a fade on surfaces with a
/// directional entrance. Short by design — the fade carries the transition,
/// the slide only gives it a direction.
pub const SLIDE_PX: f64 = 24.0;

/// Evaluate a CSS `cubic-bezier(x1, y1, x2, y2)` at `t`.
///
/// The curve is parametric — the CSS control points describe x and y
/// separately — so getting y for a given time means solving x(u) = t for the
/// parameter u first, then evaluating y(u). Newton-Raphson converges in a
/// handful of steps here because x is monotonic for any legal CSS curve, with
/// a bisection fallback for the flat-derivative case (`decelerate` starts with
/// x' = 0, which is exactly where Newton stalls).
///
/// This exists so the Rust-driven surfaces and the stylesheet share curves
/// rather than approximate each other. `ease_out_cubic` used to stand in for
/// all of them, including exits, which meant everything left the screen
/// decelerating — a thing going away should gather speed, not hesitate.
fn cubic_bezier(x1: f64, y1: f64, x2: f64, y2: f64, t: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    // B(u) for a unit cubic with P0 = (0,0) and P3 = (1,1).
    let curve = |a: f64, b: f64, u: f64| {
        let v = 1.0 - u;
        3.0 * v * v * u * a + 3.0 * v * u * u * b + u * u * u
    };
    let slope = |a: f64, b: f64, u: f64| {
        let v = 1.0 - u;
        3.0 * v * v * (a) + 6.0 * v * u * (b - a) + 3.0 * u * u * (1.0 - b)
    };

    let mut u = t;
    for _ in 0..8 {
        let dx = slope(x1, x2, u);
        if dx.abs() < 1e-6 {
            break;
        }
        let err = curve(x1, x2, u) - t;
        if err.abs() < 1e-7 {
            return curve(y1, y2, u);
        }
        u -= err / dx;
    }
    // Newton bailed: bisect, which cannot fail on a monotonic x.
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    u = t;
    for _ in 0..24 {
        let x = curve(x1, x2, u);
        if (x - t).abs() < 1e-7 {
            break;
        }
        if x > t {
            hi = u;
        } else {
            lo = u;
        }
        u = (lo + hi) / 2.0;
    }
    curve(y1, y2, u)
}

/// Between two on-screen states: reflow, colour, a value settling.
pub fn standard(t: f64) -> f64 {
    let c = posture_tokens::motion::STANDARD;
    cubic_bezier(c.0, c.1, c.2, c.3, t)
}

/// Arriving. Starts at speed and settles.
pub fn decelerate(t: f64) -> f64 {
    let c = posture_tokens::motion::DECELERATE;
    cubic_bezier(c.0, c.1, c.2, c.3, t)
}

/// Leaving. Gathers speed and goes.
pub fn accelerate(t: f64) -> f64 {
    let c = posture_tokens::motion::ACCELERATE;
    cubic_bezier(c.0, c.1, c.2, c.3, t)
}

/// The session's animation duration multiplier: `0.0` when reduced motion or
/// Look → Motion = Off is active, `1.0` at full speed, `0.5` at half length,
/// or stretched by `POSTURE_ANIM_SCALE`. Read per call so a Look → Motion
/// change lands on the next animation.
pub fn scale() -> f64 {
    if !animations_enabled() {
        return 0.0;
    }
    let motion = posture_model::store::with(|s| s.look().motion.scale());
    if motion <= 0.0 {
        return 0.0;
    }
    motion * debug_scale()
}

/// The one place an animation length is decided, so reduced motion and the
/// debug stretch below apply to every surface without each one remembering
/// to ask.
///
/// Reduced motion collapses to a single frame rather than zero, because the
/// state flow (exit removal, unmap, frost teardown) rides the same tick as
/// the motion and still has to run.
pub fn duration(ms: f64) -> f64 {
    let s = scale();
    if s <= 0.0 {
        return 1.0;
    }
    ms * s
}

/// A motion token's length as this session plays it: [`duration`] of the
/// token, so Look → Motion and reduced motion reach it. Rust never reads a
/// token's `.ms` for anything that moves or waits on motion; this is the
/// one door (design lint `motion-bypass`).
pub fn ms(m: posture_tokens::motion::Motion) -> f64 {
    duration(m.ms)
}

/// [`ms`] as a timer length, for a wait that has to end with a CSS
/// animation of the same token (which the generator scales the same way).
pub fn span(m: posture_tokens::motion::Motion) -> std::time::Duration {
    std::time::Duration::from_millis(ms(m).round() as u64)
}

/// `POSTURE_ANIM_SCALE` stretches every animation by this factor. A fade
/// that is right at 200 ms is very hard to judge and nearly impossible to
/// capture; at 20x it is four seconds and every frame can be looked at. Read
/// once, because it is a debugging switch and not a live setting.
fn debug_scale() -> f64 {
    static SCALE: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *SCALE.get_or_init(|| {
        std::env::var("POSTURE_ANIM_SCALE")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(1.0)
    })
}

/// GTK's own reduced-motion switch (gtk-enable-animations, which the a11y
/// settings and `GTK_DEBUG=no-animations` both drive). GTK CSS has no
/// `prefers-reduced-motion` media query, so every animation entry point
/// checks here and jumps to the end state instead.
pub fn animations_enabled() -> bool {
    gtk4::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

/// Toggle a namespace's compositor frost at runtime, so a frosted surface
/// can be hidden without a black frame: mapping or unmapping a BLURRED
/// surface makes swayfx re-initialize blur state, and that transition frame
/// renders black. Disabling the blur node first is unconditional — swayfx
/// skips the node entirely, no stencil, nothing drawn. So blur is show/hide
/// state: enabled right after map, disabled before unmap.
///
/// Glass has to be named alongside blur. The two effects share one scene
/// node, which swayfx keeps live while `blur_enabled ||
/// liquid_glass_enabled`, and the sway config gives every
/// posture namespace `liquid_glass enable` and no `blur enable` at all.
/// `blur disable` on its own therefore turns nothing off, the node survives
/// the unmap, and the black transition frame is back.
///
/// Leaving the surface mapped instead is not an alternative, and the reason
/// is not the frost. A mapped surface with nothing left to draw stops
/// committing, so the compositor goes on showing the last buffer it was
/// sent — the content mid-fade. Disabling the effects does not touch that,
/// because it is the client's own pixels. Hiding means unmapping.
///
/// One command carries both effects. `layer_criteria_parse` splits the
/// effects string on `;` and `,`, and sway's own command splitter is
/// quote-aware (`argsep` tracks `"`), so the semicolon stays inside the
/// quoted argument: one IPC round trip and one acknowledgment for `then` to
/// sequence on. It is also the safer shape on a compositor without the
/// patch, where `liquid_glass` is not a known effect. `layer_criteria_add`
/// deletes the namespace's existing criteria before parsing the new cmdlist
/// and a parse failure destroys the replacement, so the namespace is left
/// with no effects at all; sending the two separately would instead land
/// `blur enable` and then strip the blur_ignore_transparent it needs, which
/// is the screen-sized slab and the crash below. sway answers CMD_SUCCESS
/// either way (`cmd_layer_effects` ignores a NULL criteria), so the failure
/// shows up in its log rather than in the reply.
///
/// Only ever `blur`/`liquid_glass` `enable|disable`, NEVER `reset`. sway
/// merges a runtime `layer_effects` into the namespace's existing criteria
/// (layer_criteria.c `layer_criteria_add` clones the old effects first), so
/// this keeps the blur_ignore_transparent, corner_radius and `liquid_glass_*`
/// numbers the sway config set. `reset` clears blur_ignore_transparent, which
/// sends sway into `wlr_scene_blur_set_transparency_mask_source(node, NULL)`;
/// that dereferences the NULL source at scenefx wlr_scene.c:1153 and takes
/// the whole compositor down (scenefx 0.4.1-git/37ccd72, swayfx 0.5.3-git).
///
/// `then` runs on the GTK thread once sway has acknowledged the change,
/// which hide uses to sequence the unmap after the frost is gone — and on
/// failure too, so a wedged socket can't strand a surface mapped forever.
/// One command means one reply and one `then`, on either path.
/// Who moves a namespace's surfaces for a [`Reveal`]'s settle.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Motion {
    /// Not known yet: nobody slides, so the settle can never run twice. Costs
    /// at most the settle on the entrance that asks.
    Asked,
    /// sway's `motion slide` in layer_effects: it moves the whole surface by
    /// (1 - alpha) x distance, from the alpha modifier this Reveal already
    /// sends, and the client draws nothing for it.
    Compositor,
    /// sway has no such option: the SlideBin moves the card inside the
    /// surface, as before.
    Client,
}

thread_local! {
    /// Whether this sway has the layer motion option, once asked.
    static MOTION: Cell<Option<Motion>> = const { Cell::new(None) };
    /// A zero-motion request that came in while the probe was out
    /// (`request_motion`): namespace and edge, sent once the answer is in.
    static ZERO_PENDING: RefCell<Vec<(String, &'static str)>> = const { RefCell::new(Vec::new()) };
}

/// A namespace no surface uses, for asking sway what it can parse.
const PROBE_NAMESPACE: &str = crate::shell::Namespace::MotionProbe.as_str();

/// Whether sway moves layer surfaces itself, asking it the first time.
///
/// Never by sending the real option and reading the reply. A sway without
/// the motion patch answers success to a layer_effects it cannot parse, and
/// drops the namespace's existing effects while doing it: a panel told
/// `motion` there loses its glass, and on 2026-09-25 a live sway fed that
/// went down. The patched sway rejects a bad option with an error and keeps
/// what it had. So the question is an invalid motion on a namespace nobody
/// uses: an error means this sway parses motion, success means it does not
/// even check, and either way nothing real is touched. Only sway is asked:
/// another compositor may refuse the command for reasons of its own, and
/// there, as when nothing answers, the client moves its panels itself.
fn motion_support() -> Motion {
    if let Some(known) = MOTION.with(Cell::get) {
        return known;
    }
    MOTION.with(|m| m.set(Some(Motion::Asked)));
    use posture_base_core::sway::features;
    match features::known() {
        Some(f) => ask_about_motion(Some(f)),
        None => features::ask(ask_about_motion),
    }
    MOTION.with(Cell::get).unwrap_or(Motion::Asked)
}

/// The compositor's list of features settles it; one without a list is
/// asked with the probe ([`motion_support`]).
fn ask_about_motion(features: Option<posture_base_core::sway::features::Features>) {
    let features = features.unwrap_or_default();
    if features.has("layer_motion") || features.denies("layer_motion") {
        return settle_motion(features.has("layer_motion"));
    }
    posture_base_core::sway::ipc::sway_refuses(
        &format!("layer_effects \"{PROBE_NAMESPACE}\" \"motion probe\""),
        settle_motion,
    );
}

/// After a reload, when the compositor may be another build. What was known
/// stands until the new answer is in.
pub fn ask_about_motion_again() {
    if MOTION.with(Cell::get).is_some() {
        ask_about_motion(posture_base_core::sway::features::known());
    }
}

fn settle_motion(by_compositor: bool) {
    let motion = if by_compositor {
        Motion::Compositor
    } else {
        Motion::Client
    };
    MOTION.with(|m| m.set(Some(motion)));
    let pending = ZERO_PENDING.with(|z| std::mem::take(&mut *z.borrow_mut()));
    if motion == Motion::Compositor {
        for (ns, edge) in pending {
            send_motion(&ns, edge, 0.0);
        }
    }
}

/// Tell sway to move `namespace`'s surfaces the way `bin` would, `px` along
/// its axis. Sent on every show once sway is known to take it: it is one IPC
/// call, and a `swaymsg reload` drops runtime layer_effects.
fn request_motion(namespace: &str, bin: &SlideBin, px: f64) {
    let edge = match (bin.imp().horizontal.get(), px >= 0.0) {
        (true, true) => "right",
        (true, false) => "left",
        (false, true) => "bottom",
        (false, false) => "top",
    };
    match motion_support() {
        Motion::Compositor => send_motion(namespace, edge, px),
        // A zero is a correction (a mist, cancelling the slide an earlier
        // run left in sway), not an optimisation, so it must not be lost to
        // the probe still being out on the first show.
        Motion::Asked if px == 0.0 => {
            ZERO_PENDING.with(|z| z.borrow_mut().push((namespace.to_string(), edge)));
        }
        _ => {}
    }
}

/// One `motion slide` for `namespace`, sent the way it always was.
fn send_motion(namespace: &str, edge: &str, px: f64) {
    posture_base_core::sway::ipc::run_command_then(
        &format!(
            "layer_effects \"{namespace}\" \"motion slide {edge} {}\"",
            px.abs().round()
        ),
        || {},
    );
}

pub fn set_layer_blur(namespace: Option<glib::GString>, on: bool, then: impl FnOnce() + 'static) {
    let Some(ns) = namespace else {
        then();
        return;
    };
    // Counted, because `layer_effects` addresses a namespace and this call
    // addresses a surface. A notification stack is several cards, each with
    // its own surface, all named `posture-notification`; the bar is one
    // surface per output under `posture-bar`. Sending the disable when one
    // of them goes away turned the effect off for every other one still on
    // screen, and for every surface that mapped afterwards - a card that had
    // simply followed another arrived as flat alpha with no glass at all,
    // which is a race with a stale look and no error anywhere.
    //
    // So the command follows the namespace's population rather than any one
    // surface: enable when the first arrives, disable when the last leaves.
    let boundary = SURFACES.with(|surfaces| {
        let mut surfaces = surfaces.borrow_mut();
        let count = surfaces.entry(ns.to_string()).or_insert(0);
        if on {
            let first = *count == 0;
            *count += 1;
            first
        } else if *count == 0 {
            // A hide with no show behind it. Surfaces are torn down on paths
            // that never mapped - a card dismissed before it was presented, a
            // window dropped at shutdown - and treating that as the last one
            // leaving sent a disable that turned the effect off for every
            // surface still on screen. Nothing on the surface says it was
            // never counted, so the count has to say it.
            false
        } else {
            *count -= 1;
            *count == 0
        }
    });
    if !boundary {
        then();
        return;
    }
    send_layer_blur(&ns, on, then);
}

/// Send the enable again for a namespace that still has surfaces showing,
/// without counting anything: for a disable that may have overtaken the
/// enable after it (each command is its own connection, so sway can see
/// them in either order).
fn restate_layer_blur(namespace: Option<glib::GString>) {
    let Some(ns) = namespace else { return };
    let showing = SURFACES.with(|s| s.borrow().get(ns.as_str()).is_some_and(|&n| n > 0));
    if showing {
        send_layer_blur(&ns, true, || {});
    }
}

fn send_layer_blur(ns: &str, on: bool, then: impl FnOnce() + 'static) {
    // Opaque cards: nothing behind them to turn on, and sway would log an
    // error for each one shown.
    if crate::theme::shown().solid {
        then();
        return;
    }
    let effects = if on {
        "blur enable; liquid_glass enable"
    } else {
        "blur disable; liquid_glass disable"
    };
    posture_base_core::sway::ipc::run_command_then(
        &format!("layer_effects \"{ns}\" \"{effects}\""),
        then,
    );
}

thread_local! {
    /// How many surfaces of each namespace are currently asking for the
    /// compositor's material. GTK is single-threaded and every show and hide
    /// runs on its main loop, so a thread-local is the whole synchronisation
    /// story.
    static SURFACES: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
}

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

// ── Frames: a run of frames with no surface of its own ──────────────────

struct FramesInner {
    tick: RefCell<Option<gtk4::TickCallbackId>>,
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

// ── Tween: one number eased toward a target ─────────────────────────────

/// A drawn number (a fill, a hairline's length) eased from where it is to
/// a new target over a motion token, on [`Frames`]. A new target mid-way
/// starts from the value on screen, so repeated changes read as one
/// continuous sweep; reduced motion, or no window drawing, jumps.
#[derive(Clone, Default)]
pub struct Tween {
    shown: Rc<Cell<f64>>,
    run: Rc<RefCell<Option<Frames>>>,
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
fn tween_at(from: f64, to: f64, t: f64) -> f64 {
    from + (to - from) * standard(t)
}

// ── Reveal: the shared show/hide transition ────────────────────────────

/// The alpha of an entrance's first frame: nothing to the eye, and not zero.
/// A compositor may leave a surface at zero out of its scene and send it no
/// frame callback, and GTK waits for that one before the next tick: the fade
/// would never move, with the surface up and holding the keyboard.
const FIRST_FRAME_ALPHA: f64 = 0.01;

struct RevealInner {
    window: gtk4::Window,
    pane: gtk4::Widget,
    content: RefCell<Option<gtk4::Widget>>,
    slide: RefCell<Option<(SlideBin, f64)>>,
    /// EXPERIMENT: when set, the content's fade is this mist's progress and
    /// the slide does not run. See `crate::scatter`.
    scatter: RefCell<Option<crate::scatter::ScatterBin>>,
    shown: Cell<bool>,
    tick: RefCell<Option<gtk4::TickCallbackId>>,
    /// The compositor's own alpha for this surface, when it offers one. Bound
    /// on the first show, because the surface does not exist before that.
    alpha: RefCell<Option<posture_base_gtk::alpha::SurfaceAlpha>>,
    /// Whether this surface is counted among its namespace's glass
    /// ([`set_layer_blur`]). Counted once per showing, however many times
    /// `show` is called while it is up, and given back exactly once: by the
    /// hide, or by [`Reveal::release`] for a surface torn down while shown.
    counted: Cell<bool>,
    /// When the surface's first frame since it mapped was committed, on the
    /// monotonic clock (µs); `None` until it is. An entrance runs from there.
    painted: Rc<Cell<Option<i64>>>,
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
    inner: Rc<RevealInner>,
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
                scatter: RefCell::new(None),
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
        if let Some(bin) = &*self.inner.scatter.borrow() {
            // A finger on a mist: it follows as progress, the surface alpha
            // as the transition would pair it. Pane and content stay opaque
            // (a hide leaves the content at 0): the mist fades them.
            self.inner.pane.set_opacity(1.0);
            if let Some(c) = &*self.inner.content.borrow() {
                c.set_opacity(1.0);
            }
            bin.set_progress(1.0 - a);
            let compositor = self.compositor_alpha();
            bin.set_compensate(compositor);
            if compositor {
                self.set_material_alpha(crate::scatter::surface_alpha(1.0 - a));
            }
            return;
        }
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

    /// EXPERIMENT: enter and leave through `bin`'s mist instead of the
    /// fade and the settle. The whole element materialises: the surface
    /// alpha rides [`crate::scatter::surface_alpha`], taking the glass with
    /// it, and the mist makes up for that alpha so its structure still
    /// shows. The slide stays at rest.
    pub fn scatter(self, bin: &crate::scatter::ScatterBin) -> Self {
        *self.inner.scatter.borrow_mut() = Some(bin.clone());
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
                // A mist does not move: zero travel, stated rather than left
                // out, because sway keeps a runtime `motion` from an earlier
                // run until it reloads and would go on sliding the surface
                // from the alpha this Reveal sends.
                let px = if inner.scatter.borrow().is_some() {
                    0.0
                } else {
                    *px
                };
                request_motion(&ns, bin, px);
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
            if let Some(bin) = &*inner.scatter.borrow() {
                bin.set_progress(0.0);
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
            if let Some(bin) = &*inner.scatter.borrow() {
                bin.set_progress(1.0);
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
        if inner.scatter.borrow().is_some() {
            // The mist has its own in/out; nothing slides.
            return false;
        }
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
    fn material_alpha(&self) -> f64 {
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

    /// Whether the compositor's alpha modifier is bound to the surface as it
    /// is now (a re-realized window has a new surface and a stale handle).
    fn compositor_alpha(&self) -> bool {
        self.inner
            .alpha
            .borrow()
            .as_ref()
            .is_some_and(|a| a.is_valid())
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
            bin.jump_to(if inner.scatter.borrow().is_some() {
                0.0
            } else {
                *px
            });
        }
        if let Some(bin) = &*inner.scatter.borrow() {
            bin.set_progress(1.0);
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
        if let Some(bin) = self.inner.scatter.borrow().clone() {
            self.animate_scatter(&bin, entering);
            return;
        }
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

impl Reveal {
    /// EXPERIMENT: the mist's timeline. Progress runs linearly in time (each
    /// particle carries its own curve, accelerate out and therefore
    /// decelerate in), from wherever it is, so a retrigger reverses
    /// smoothly. Pane and content stay opaque; the surface alpha and the mist
    /// fade them, together.
    fn animate_scatter(&self, bin: &crate::scatter::ScatterBin, entering: bool) {
        let inner = &self.inner;
        inner.pane.set_opacity(1.0);
        if let Some(c) = &*inner.content.borrow() {
            c.set_opacity(1.0);
        }
        // With the compositor's alpha, glass and mist materialise together
        // and the mist makes up for the alpha. Without it the material is the
        // pane, inside the mist's own picture, and the mist alone fades.
        let compositor = self.compositor_alpha();
        bin.set_compensate(compositor);
        if let Some((slide, _)) = &*inner.slide.borrow() {
            slide.jump_to(0.0);
        }
        let from = bin.progress();
        let to = if entering { 0.0 } else { 1.0 };
        let total = ms(if entering {
            posture_tokens::motion::ENTER
        } else {
            posture_tokens::motion::EXIT
        }) * (from - to).abs();
        let asked = glib::monotonic_time();
        let this = self.clone();
        let bin = bin.clone();
        let id = inner.pane.add_tick_callback(move |_, _| {
            let Some(start) = this.started(entering, asked) else {
                return glib::ControlFlow::Continue;
            };
            let t = if total <= 0.0 {
                1.0
            } else {
                (((glib::monotonic_time() - start) as f64 / 1000.0) / total).clamp(0.0, 1.0)
            };
            let p = from + (to - from) * t;
            bin.set_progress(p);
            if compositor && let Some(m) = &*this.inner.alpha.borrow() {
                // Pending, not committed: the bin redraws this frame, and the
                // toolkit's commit then carries this alpha with the buffer
                // drawn at the same progress. Committed here, it would land
                // on the previous frame's buffer, whose particles were gained
                // for the previous alpha: a dip of up to half late in an
                // exit, wherever sway repaints between the two commits.
                m.set_pending(crate::scatter::surface_alpha(p));
                this.inner.pane.set_opacity(1.0);
                // A frame that does not move the mist must still commit.
                bin.queue_draw();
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

mod imp {
    use super::*;
    use std::cell::{Cell, RefCell};

    pub struct SlideBin {
        pub d: Cell<f64>,
        pub horizontal: Cell<bool>,
        pub scale: Cell<f64>,
        pub tick: RefCell<Option<gtk4::TickCallbackId>>,
    }

    impl Default for SlideBin {
        fn default() -> Self {
            Self {
                d: Cell::new(0.0),
                horizontal: Cell::new(false),
                scale: Cell::new(1.0),
                tick: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SlideBin {
        const NAME: &'static str = "PostureSlideBin";
        type Type = super::SlideBin;
        type ParentType = gtk4::Widget;
        // No layout manager: GTK hands allocation to a widget's layout
        // manager *instead of* its `size_allocate`, so with a BinLayout here
        // the transform below was never applied and the card was drawn and
        // picked at its layout position (the picking test failed as soon as
        // it ran with a display). Measure is passed through by hand instead.
    }

    impl ObjectImpl for SlideBin {
        fn dispose(&self) {
            crate::ui::clear_children(&*self.obj());
        }
    }

    impl WidgetImpl for SlideBin {
        // What BinLayout did: the children's request mode and the largest
        // of their sizes, so the bin measures exactly as its child does.
        fn request_mode(&self) -> gtk4::SizeRequestMode {
            self.obj()
                .first_child()
                .map_or(gtk4::SizeRequestMode::ConstantSize, |c| c.request_mode())
        }

        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (mut min, mut nat, mut min_base, mut nat_base) = (0, 0, -1, -1);
            let mut child = self.obj().first_child();
            while let Some(c) = child {
                if c.should_layout() {
                    let (cm, cn, cmb, cnb) = c.measure(orientation, for_size);
                    min = min.max(cm);
                    nat = nat.max(cn);
                    min_base = min_base.max(cmb);
                    nat_base = nat_base.max(cnb);
                }
                child = c.next_sibling();
            }
            (min, nat, min_base, nat_base)
        }

        // The offset and the scale are the child's allocation transform, not
        // a paint-time translate: GTK picks a pointer's target through the
        // same transforms it draws with, so the card takes clicks where it
        // is drawn. A paint-only move left it hit-tested at its layout
        // position while the input region followed the pixels, and a
        // notification slotted below the top of its column took no click.
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let d = self.d.get() as f32;
            let offset = if self.horizontal.get() {
                graphene::Point::new(d, 0.0)
            } else {
                graphene::Point::new(0.0, d)
            };
            let mut transform = gtk4::gsk::Transform::new().translate(&offset);
            let scale = self.scale.get() as f32;
            if scale != 1.0 {
                // Shrink symmetrically around the card's horizontal center,
                // keeping collapsed cards centered behind the stack on both
                // left- and right-anchored corners.
                let cx = width as f32 * 0.5;
                transform = transform
                    .translate(&graphene::Point::new(cx, 0.0))
                    .scale(scale, scale)
                    .translate(&graphene::Point::new(-cx, 0.0));
            }
            let widget = self.obj();
            let mut child = widget.first_child();
            while let Some(c) = child {
                if c.should_layout() {
                    c.allocate(width, height, baseline, Some(transform.clone()));
                }
                child = c.next_sibling();
            }
        }
    }
}

glib::wrapper! {
    /// Bin that places its child offset by an animatable distance, and
    /// optionally scaled, without touching layout: measure and the child's
    /// size pass through unchanged, and the move is the child's allocation
    /// transform, so drawing, picking and `compute_bounds` all see it and
    /// the surface never resizes. Anything
    /// translated past the surface edge is clipped by the fixed-size layer
    /// surface, so the child can start off its resting position and settle
    /// into place.
    ///
    /// One axis each, so two of them nest cleanly: a card's slot in a stack
    /// is vertical placement, and its entrance is a horizontal settle, and
    /// neither animation can then tread on the other's tick.
    pub struct SlideBin(ObjectSubclass<imp::SlideBin>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl SlideBin {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Offset along x instead of y.
    pub fn horizontal() -> Self {
        let bin: Self = glib::Object::new();
        bin.imp().horizontal.set(true);
        bin
    }

    pub fn set_child(&self, child: &impl IsA<gtk4::Widget>) {
        child.set_parent(self);
    }

    /// The offset the child is drawn at right now.
    pub fn offset(&self) -> f64 {
        self.imp().d.get()
    }

    /// Set the offset immediately, cancelling any running settle. Also how a
    /// caller that owns the clock — [`Reveal`], which drives this off the
    /// fade's tick — puts down one frame's offset.
    pub fn jump_to(&self, dy: f64) {
        if let Some(id) = self.imp().tick.take() {
            id.remove();
        }
        self.imp().d.set(dy);
        self.queue_allocate();
        crate::effect_shape::moved(self);
    }

    /// Render at `scale`, pinned to the trailing edge. Only the child's
    /// transform changes, so this cannot resize anything or move the surface.
    pub fn set_scale(&self, scale: f64) {
        if self.imp().scale.get() == scale {
            return;
        }
        self.imp().scale.set(scale);
        self.queue_allocate();
        crate::effect_shape::moved(self);
    }

    /// Animate the offset to `target` over `ms` on [`standard`], the curve
    /// between two on-screen states — a card changing slots, a drag springing
    /// back, a nudge. An entrance or an exit is not one of those and does not
    /// come through here: [`Reveal`] drives the settle from the fade's own
    /// tick so the two share a clock and a curve. Retargeting mid-flight
    /// continues from the current offset.
    pub fn slide_to(&self, target: f64, ms: f64) {
        self.slide_over(target, ms, standard);
    }

    /// [`slide_to`](Self::slide_to) on `motion`'s length and `curve`: a
    /// page arriving settles on `enter` with [`decelerate`], one leaving
    /// on `exit` with [`accelerate`]. Reduced
    /// motion makes it one frame.
    pub fn slide_to_with(
        &self,
        target: f64,
        motion: posture_tokens::motion::Motion,
        curve: fn(f64) -> f64,
    ) {
        self.slide_over(target, ms(motion), curve);
    }

    fn slide_over(&self, target: f64, ms: f64, curve: fn(f64) -> f64) {
        let imp = self.imp();
        if let Some(id) = imp.tick.take() {
            id.remove();
        }
        let from = imp.d.get();
        if from == target {
            return;
        }
        let start = glib::monotonic_time();
        let id = self.add_tick_callback(move |bin, _| {
            let t = (((glib::monotonic_time() - start) as f64 / 1000.0) / ms).clamp(0.0, 1.0);
            bin.imp().d.set(from + (target - from) * curve(t));
            bin.queue_allocate();
            crate::effect_shape::moved(bin);
            if t >= 1.0 {
                bin.imp().tick.take();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        imp.tick.replace(Some(id));
    }
}

impl Default for SlideBin {
    fn default() -> Self {
        Self::new()
    }
}

/// Reduced-motion-safe analytical damped harmonic oscillator (`x'' + c x' + k (x - target) = 0`,
/// unit mass).
///
/// Solved in closed form for every step, so it is unconditionally stable at any
/// frame rate (60 Hz, 120 Hz, or a stalled frame) and never explodes like
/// explicit Euler integration. [`Self::step`] obeys [`scale`] (Look → Motion,
/// `POSTURE_ANIM_SCALE`, and `gtk-enable-animations`), snapping straight to
/// `target` in one tick under reduced motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    stiffness: f64,
    damping: f64,
    value: f64,
    velocity: f64,
    target: f64,
    pos_eps: f64,
    vel_eps: f64,
}

impl Spring {
    /// Default pixel settling tolerances: sub-pixel position, imperceptible velocity.
    pub const DEFAULT_POS_EPS: f64 = 0.25;
    pub const DEFAULT_VEL_EPS: f64 = 1.5;
    /// Default stiffness for spatial layout morphs (critically damped, crisp ~280 ms settle).
    pub const MORPH_STIFFNESS: f64 = 680.0;

    /// A spring at rest at `initial` with given `stiffness` (> 0) and `damping` (> 0).
    pub fn new(stiffness: f64, damping: f64, initial: f64) -> Self {
        Self {
            stiffness: stiffness.max(1.0),
            damping: damping.max(0.0),
            value: initial,
            velocity: 0.0,
            target: initial,
            pos_eps: Self::DEFAULT_POS_EPS,
            vel_eps: Self::DEFAULT_VEL_EPS,
        }
    }

    /// A critically-damped spring (`damping = 2 * sqrt(stiffness)`): fastest
    /// settle with zero overshoot.
    pub fn critically_damped(stiffness: f64, initial: f64) -> Self {
        let k = stiffness.max(1.0);
        Self::new(k, 2.0 * k.sqrt(), initial)
    }

    /// Critically-damped preset for spatial slab morphs.
    pub fn morph(initial: f64) -> Self {
        Self::critically_damped(Self::MORPH_STIFFNESS, initial)
    }

    /// Override settling tolerances (e.g. `0.0005, 0.005` for unit scale values).
    pub fn with_epsilon(mut self, pos_eps: f64, vel_eps: f64) -> Self {
        self.pos_eps = pos_eps.max(1e-9);
        self.vel_eps = vel_eps.max(1e-9);
        self
    }

    /// Update spring constants without disturbing current value or velocity.
    pub fn set_params(&mut self, stiffness: f64, damping: f64) {
        self.stiffness = stiffness.max(1.0);
        self.damping = damping.max(0.0);
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn velocity(&self) -> f64 {
        self.velocity
    }

    /// Retarget mid-flight, preserving current position and velocity.
    pub fn set_target(&mut self, target: f64) {
        if target.is_finite() {
            self.target = target;
        }
    }

    /// Jump straight to `value` at rest (cancels velocity).
    pub fn snap(&mut self, value: f64) {
        if value.is_finite() {
            self.value = value;
            self.target = value;
            self.velocity = 0.0;
        }
    }

    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() <= self.pos_eps && self.velocity.abs() <= self.vel_eps
    }

    /// Advance by `dt_secs` obeying [`scale`] (reduced motion snaps to target
    /// in one step). Returns `true` once settled at `target`.
    pub fn step(&mut self, dt_secs: f64) -> bool {
        self.step_with_scale(dt_secs, scale())
    }

    /// Advance by `dt_secs` with an explicit duration `motion_scale` (`<= 0.0`
    /// snaps immediately, `0.5` runs twice as fast, `2.0` runs half as fast).
    /// Returns `true` once settled.
    pub fn step_with_scale(&mut self, dt_secs: f64, motion_scale: f64) -> bool {
        if !motion_scale.is_finite() || motion_scale <= 0.0 {
            self.value = self.target;
            self.velocity = 0.0;
            return true;
        }
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return self.is_settled();
        }
        self.step_raw(dt_secs / motion_scale)
    }

    /// Exact closed-form analytical advance by `dt` seconds. Returns `true`
    /// once settled at `target`.
    pub fn step_raw(&mut self, dt: f64) -> bool {
        if !dt.is_finite() || dt <= 0.0 {
            return self.is_settled();
        }
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return true;
        }

        let y = self.value - self.target;
        let v = self.velocity;
        let omega = self.stiffness.sqrt();
        let zeta = self.damping / (2.0 * omega);

        let (y_new, v_new) = if (zeta - 1.0).abs() < 1e-4 {
            // Critically damped.
            let e = (-omega * dt).exp();
            let a = y;
            let b = v + omega * y;
            (e * (a + b * dt), e * (v - b * omega * dt))
        } else if zeta < 1.0 {
            // Underdamped.
            let omega_d = omega * (1.0 - zeta * zeta).sqrt();
            let e = (-zeta * omega * dt).exp();
            let (sin, cos) = (omega_d * dt).sin_cos();
            let a = y;
            let b = (v + zeta * omega * y) / omega_d;
            let y_new = e * (a * cos + b * sin);
            let v_new = e
                * ((b * omega_d - a * zeta * omega) * cos - (a * omega_d + b * zeta * omega) * sin);
            (y_new, v_new)
        } else {
            // Overdamped.
            let s = omega * (zeta * zeta - 1.0).sqrt();
            let r1 = -zeta * omega + s;
            let r2 = -zeta * omega - s;
            let c1 = (v - r2 * y) / (r1 - r2);
            let c2 = y - c1;
            let e1 = (r1 * dt).exp();
            let e2 = (r2 * dt).exp();
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        };

        self.value = self.target + y_new;
        self.velocity = v_new;

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            true
        } else {
            false
        }
    }
}

/// Onset nudge travel/duration (battery critical).
const NUDGE_PX: f64 = -3.0;
const NUDGE_MS: f64 = 100.0;

/// One onset transient, then static rest (docs/BAR.md P2). `slide_to` has no
/// completion callback, so the return leg rides a timeout. Reduced motion
/// skips it entirely — the state classes carry the change.
pub fn nudge(slide: &SlideBin) {
    if !animations_enabled() {
        return;
    }
    let onset = duration(NUDGE_MS);
    slide.slide_to(NUDGE_PX, onset);
    let slide = slide.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(onset as u64), move || {
        slide.slide_to(0.0, ms(posture_tokens::motion::EXIT));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However long the first buffer takes, the first frame on screen is the
    /// start of the fade, and the fade then runs to its end. On the second
    /// show too, when the window has been up before.
    #[test]
    fn an_entrance_starts_at_the_first_frame() {
        use crate::gtk_test::{run, wait_until};
        use crate::shell::{Namespace, Surface};
        run("entrance at the first frame", || {
            if !animations_enabled() || scale() <= 0.0 {
                return;
            }
            let app = gtk4::Application::builder()
                .application_id("dev.posture.test.entrance")
                .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            let _ = app.register(gtk4::gio::Cancellable::NONE);
            let surface = Surface::builder(&app, Namespace::Label)
                .card(crate::ui::Card::Thin)
                .build();
            surface.card().append(&gtk4::Label::new(Some("fade")));
            let window = surface.window().clone();
            let reveal = surface.reveal().expect("a card has one").clone();
            for show in ["first", "second"] {
                surface.show();
                let seen: Rc<Cell<Option<f64>>> = Rc::default();
                let clock = window.frame_clock().expect("shown, so realized");
                let id = clock.connect_after_paint({
                    let (seen, reveal) = (seen.clone(), reveal.clone());
                    move |_| {
                        if seen.get().is_none() {
                            seen.set(Some(reveal.material_alpha()));
                        }
                    }
                });
                // A slow first buffer.
                std::thread::sleep(std::time::Duration::from_millis(200));
                wait_until("a frame is painted", || seen.get().is_some());
                clock.disconnect(id);
                let first = seen.get().unwrap_or(1.0);
                assert!(first < 0.05, "{show} show: first frame at {first:.2}");
                assert!(
                    first > 0.0 || reveal.inner.alpha.borrow().is_none(),
                    "{show} show: at zero the compositor may never ask for the next frame"
                );
                wait_until("the fade arrives", || reveal.material_alpha() >= 1.0);
                surface.hide();
                wait_until("it is gone", || !window.is_visible());
            }
        });
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn a_bezier_runs_from_zero_to_one_and_clamps_outside() {
        for (x1, y1, x2, y2) in [
            (0.2, 0.0, 0.0, 1.0),
            (0.3, 0.0, 1.0, 1.0),
            (0.0, 0.0, 0.0, 1.0),
        ] {
            assert_eq!(cubic_bezier(x1, y1, x2, y2, 0.0), 0.0);
            assert_eq!(cubic_bezier(x1, y1, x2, y2, 1.0), 1.0);
            assert_eq!(cubic_bezier(x1, y1, x2, y2, -0.5), 0.0);
            assert_eq!(cubic_bezier(x1, y1, x2, y2, 1.5), 1.0);
            // Monotonic for these control points.
            let mut last = 0.0;
            for i in 1..=20 {
                let y = cubic_bezier(x1, y1, x2, y2, f64::from(i) / 20.0);
                assert!(y >= last - 1e-9, "({x1}, {y1}, {x2}, {y2}) at {i}");
                last = y;
            }
        }
    }

    #[test]
    fn a_bezier_matches_known_values() {
        // The straight line is the identity.
        assert!(close(cubic_bezier(0.0, 0.0, 1.0, 1.0, 0.3), 0.3));
        // CSS ease-in-out is symmetric about the middle.
        assert!(close(cubic_bezier(0.42, 0.0, 0.58, 1.0, 0.5), 0.5));
        let a = cubic_bezier(0.42, 0.0, 0.58, 1.0, 0.2);
        let b = cubic_bezier(0.42, 0.0, 0.58, 1.0, 0.8);
        assert!(close(a + b, 1.0));
        // A curve whose x slope is zero at the start, where Newton stalls,
        // still lands on the curve by bisection.
        let y = cubic_bezier(0.0, 0.0, 0.0, 1.0, 0.01);
        assert!(y > 0.0 && y < 1.0);
        // Decelerating arrives early; accelerating leaves late.
        assert!(decelerate(0.5) > 0.5);
        assert!(accelerate(0.5) < 0.5);
    }

    #[test]
    fn glass_steps_across_zero_and_eases_between_frosted_states() {
        // Arriving from nothing: the full tint on the first frame.
        assert_eq!(glass_channel(0.0, 0.8, 0.0), 0.0);
        assert_eq!(glass_channel(0.0, 0.8, 0.01), 0.8);
        // Leaving to nothing: the tint holds until the last frame.
        assert_eq!(glass_channel(0.8, 0.0, 0.99), 0.8);
        assert_eq!(glass_channel(0.8, 0.0, 1.0), 0.0);
        // Between two frosted states: the standard curve.
        assert!(close(
            glass_channel(0.4, 0.8, 0.5),
            0.4 + 0.4 * standard(0.5)
        ));
        assert_eq!(glass_channel(0.4, 0.8, 1.0), 0.8);
    }

    #[test]
    fn a_tween_runs_from_where_it_is_to_the_target() {
        assert_eq!(tween_at(0.2, 0.6, 0.0), 0.2);
        assert_eq!(tween_at(0.2, 0.6, 1.0), 0.6);
        assert!(close(tween_at(1.0, 0.0, 0.5), 1.0 - standard(0.5)));
    }

    /// A slid child is hit where it is drawn, not where layout put it: a
    /// notification slotted down its column took no clicks while the bin
    /// only moved the pixels. Needs a display; without one it is skipped
    /// (a failure under POSTURE_REQUIRE_DISPLAY).
    #[test]
    fn a_slid_child_is_picked_where_it_is_drawn() {
        crate::gtk_test::run("SlideBin picking", a_slid_child_is_picked);
    }

    fn a_slid_child_is_picked() {
        let bin = SlideBin::new();
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        card.set_size_request(100, 50);
        card.set_valign(gtk4::Align::Start);
        card.set_halign(gtk4::Align::End);
        bin.set_child(&card);
        bin.jump_to(300.0);
        // The bin measures as its child does: the slide is no size.
        assert_eq!(bin.measure(gtk4::Orientation::Horizontal, -1).1, 100);
        assert_eq!(bin.measure(gtk4::Orientation::Vertical, 400).1, 50);
        bin.allocate(400, 700, -1, None);
        // What `pick` does on the way down: the point through the child's
        // transform, then the child's own hit test, which for a plain box is
        // its own rectangle. Not `pick` or `contains`: both answer no for a
        // widget that is not mapped, and mapping wants a window.
        let hit = |x: f32, y: f32| {
            bin.compute_point(&card, &graphene::Point::new(x, y))
                .is_some_and(|p| {
                    (0.0..card.width() as f32).contains(&p.x())
                        && (0.0..card.height() as f32).contains(&p.y())
                })
        };
        assert!(hit(350.0, 320.0));
        assert!(!hit(350.0, 20.0));
        let b = card.compute_bounds(&bin).expect("allocated");
        assert_eq!(
            (b.x(), b.y(), b.width(), b.height()),
            (300.0, 300.0, 100.0, 50.0)
        );

        // Collapsed: scaled symmetrically around the horizontal center (x = 200),
        // and picked there too. A 100px card at x=300 scales to x=250, width=50.
        bin.set_scale(0.5);
        bin.allocate(400, 700, -1, None);
        let b = card.compute_bounds(&bin).expect("allocated");
        assert_eq!(
            (b.x(), b.y(), b.width(), b.height()),
            (250.0, 300.0, 50.0, 25.0)
        );
        assert!(hit(275.0, 310.0));
        assert!(!hit(320.0, 310.0));
    }

    /// A slid card (a notification) is rebuilt with every list update: the
    /// bin, a settle in flight and the card in it go with the last handle.
    #[test]
    fn spring_critically_damped_converges_without_overshoot() {
        let mut s = Spring::morph(0.0);
        s.set_target(200.0);
        assert!(!s.is_settled());
        let mut prev = 0.0;
        let mut settled = false;
        for _ in 0..120 {
            settled = s.step_raw(1.0 / 60.0);
            assert!(
                s.value() >= prev - 1e-9 && s.value() <= 200.0 + 1e-6,
                "monotonic without overshoot: prev={prev} now={}",
                s.value()
            );
            prev = s.value();
            if settled {
                break;
            }
        }
        assert!(settled, "spring should settle within 2s");
        assert_eq!(s.value(), 200.0);
        assert_eq!(s.velocity(), 0.0);
    }

    #[test]
    fn spring_handles_large_dt_and_retargeting() {
        let mut s = Spring::new(540.0, 38.0, 10.0);
        s.set_target(110.0);
        // Step a few frames, then retarget mid-flight: velocity carries across.
        for _ in 0..4 {
            s.step_raw(1.0 / 60.0);
        }
        let mid_v = s.velocity();
        assert!(mid_v > 0.0);
        s.set_target(50.0);
        assert_eq!(s.velocity(), mid_v);
        // Even a huge 0.5s frame stall stays finite and converges cleanly.
        s.step_raw(0.5);
        assert!(s.value().is_finite());
        for _ in 0..120 {
            if s.step_raw(1.0 / 60.0) {
                break;
            }
        }
        assert!(s.is_settled());
        assert_eq!(s.value(), 50.0);
    }

    #[test]
    fn spring_respects_reduced_motion_and_motion_scale() {
        // Reduced motion (scale 0.0) snaps in one tick.
        let mut reduced = Spring::morph(0.0);
        reduced.set_target(300.0);
        assert!(reduced.step_with_scale(1.0 / 60.0, 0.0));
        assert_eq!(reduced.value(), 300.0);
        assert_eq!(reduced.velocity(), 0.0);

        // Half duration (scale 0.5) covers more ground per wall-clock tick than 1.0,
        // and 2x stretched (scale 2.0) covers less.
        let mut fast = Spring::morph(0.0);
        let mut normal = Spring::morph(0.0);
        let mut slow = Spring::morph(0.0);
        fast.set_target(100.0);
        normal.set_target(100.0);
        slow.set_target(100.0);
        fast.step_with_scale(0.05, 0.5);
        normal.step_with_scale(0.05, 1.0);
        slow.step_with_scale(0.05, 2.0);
        assert!(fast.value() > normal.value());
        assert!(normal.value() > slow.value());
    }

    #[test]
    fn a_dropped_slide_bin_is_freed_with_its_child() {
        crate::gtk_test::run("slide bin freed", || {
            let bin = SlideBin::new();
            bin.set_child(&crate::ui::row("x", "Title", "Sub").root);
            bin.slide_to(40.0, 200.0);
            crate::gtk_test::assert_freed("slide bin", bin);
        });
    }
}
