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

mod compositor;
mod reveal;
mod slide;
mod spring;
#[cfg(test)]
mod tests;
mod tween;

pub use compositor::{ask_about_motion_again, set_layer_blur};
pub use reveal::{Reveal, glass_channel};
pub use slide::{SlideBin, nudge};
pub use spring::Spring;
pub use tween::{Frames, Tween};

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
