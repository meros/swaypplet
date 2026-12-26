//! What is asked of the compositor: glass behind a surface while it shows, and
//! moving the surface itself.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gtk4::{glib, subclass::prelude::*};

use super::slide::SlideBin;

/// Who moves a namespace's surfaces for a [`Reveal`]'s settle.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Motion {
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
pub(super) fn motion_support() -> Motion {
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
pub(super) fn request_motion(namespace: &str, bin: &SlideBin, px: f64) {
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
pub(super) fn restate_layer_blur(namespace: Option<glib::GString>) {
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
