//! The theme inputs right now (docs/design-system.md §2): the Look
//! settings, with `auto` resolved by the sun and held back until a switch
//! cannot happen in front of someone.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use super::wallpaper::Sample;
use posture_model::schema::{Look, ThemeMode, Tint as Reach};
use posture_tokens::{Backdrop, Inputs, Mode, Tint};

/// How long a sun-driven switch may wait for the session to be locked
/// before it happens anyway (§2.1).
const PATIENCE: Duration = Duration::from_secs(600);

thread_local! {
    /// The mode on screen, for the sun's hysteresis band.
    static SHOWN: Cell<Mode> = const { Cell::new(Mode::Dark) };
    /// Whether a mode has been resolved in this process yet: the first one
    /// applies at once, since nothing is on screen to switch under anyone.
    static STARTED: Cell<bool> = const { Cell::new(false) };
    /// A mode the sun asks for that is not on screen yet, and since when.
    static PENDING: RefCell<Option<(Mode, Instant)>> = const { RefCell::new(None) };
    /// The tint last resolved.
    static TINT: Cell<Tint> = const { Cell::new(Tint::Off) };
    /// The wallpaper text's backdrop last read.
    static BACKDROP: Cell<Option<Backdrop>> = const { Cell::new(None) };
    /// The Look mode setting last resolved, to tell a choice made just now
    /// from the sun moving.
    static SETTING: Cell<Option<ThemeMode>> = const { Cell::new(None) };
    /// Set by [`own_mode`]: this process resolves the inputs and publishes
    /// them.
    static OWNER: Cell<bool> = const { Cell::new(false) };
    /// What the owner last wrote to [`theme_file`], so a resolution that
    /// moved nothing writes nothing.
    static PUBLISHED: Cell<Option<Inputs>> = const { Cell::new(None) };
    /// What this process last read from [`theme_file`], when it is not the
    /// owner: `shown` answers from it.
    static FOLLOWED: Cell<Option<Inputs>> = const { Cell::new(None) };
    /// Dark forced over the Look mode while the wallpaper's battery choice
    /// is black ([`set_battery_dark`]).
    static BATTERY_DARK: Cell<bool> = const { Cell::new(false) };
    /// Set by [`set_solid`] in the owner.
    static SOLID: Cell<bool> = const { Cell::new(false) };
}

/// Say that nothing draws glass behind the cards of this session, or that
/// something does (`glass::meet_compositor`). The owner's to say; every
/// other process reads it in the published inputs.
pub fn set_solid(on: bool) {
    SOLID.with(|s| s.set(on));
}

/// Force dark mode over the Look setting, or stop forcing it: the
/// wallpaper's `black` on battery (`posture_ambient::wallpaper_battery`). Layered
/// over the setting rather than written to it, so plugging in brings back
/// what the person chose. Whether it moved: the caller resolves again only
/// then.
///
/// Letting go counts as a choice made just now, so Auto shows the sun's
/// mode at once rather than holding the forced dark until nobody is looking.
pub fn set_battery_dark(on: bool) -> bool {
    if BATTERY_DARK.with(|b| b.replace(on)) == on {
        return false;
    }
    if !on {
        SETTING.with(|c| c.set(None));
    }
    true
}

/// Make this process the one that resolves the theme (the panel in a
/// session, the greeter on the login screen).
///
/// Resolving is more than reading the settings: `auto` follows the sun with
/// a hysteresis band, a sun switch waits for the lock or for `PATIENCE`, and
/// the tint and the text backdrop come from the wallpaper sampler. Processes
/// that each resolved from their own start time and their own triggers
/// disagreed: the panel sent light glass while the lock screen, which only
/// looked again once a minute, kept dark mode's white text on it. So exactly
/// one process resolves, writes the whole answer to [`theme_file`] before it
/// sends the glass from the same answer, and every other process draws what
/// that file says ([`super::follow`]).
pub fn own_mode() {
    OWNER.with(|o| o.set(true));
}

/// Where the owner publishes the inputs it resolved, as JSON: one file per
/// compositor (named by `WAYLAND_DISPLAY`), in the runtime directory. Per
/// compositor, because the theme is what one screen shows: a nested session
/// (the render harness) or the greeter has its own. In the runtime
/// directory, so a new session never reads the last one's answer.
pub fn theme_file() -> std::path::PathBuf {
    posture_base_core::paths::per_display_file("posture/theme", "json", "wayland-0")
}

/// The inputs the owner published, or `None` before it has (the panel is not
/// up yet, or not running) or when the file is from another build.
fn published() -> Option<Inputs> {
    serde_json::from_str(&std::fs::read_to_string(theme_file()).ok()?).ok()
}

/// Write `inputs` for the other processes, when they moved. Next to the file
/// and renamed over it, so a reader sees the old answer or the new one.
fn publish(inputs: Inputs) {
    if PUBLISHED.with(|p| p.replace(Some(inputs))) == Some(inputs) {
        return;
    }
    let path = theme_file();
    let written = serde_json::to_string(&inputs)
        .map_err(std::io::Error::other)
        .and_then(|json| posture_base_core::fs::write_atomic(&path, json));
    if let Err(e) = written {
        log::warn!("theme: cannot write {}: {e}", path.display());
        PUBLISHED.with(|p| p.set(None));
    }
}

/// The mode last resolved.
fn shown_mode() -> Mode {
    SHOWN.with(Cell::get)
}

/// The inputs with the mode and the tint as they were last resolved rather
/// than resolved again: see `theme::shown`. In a process that follows the
/// owner, the inputs it last read.
pub(super) fn shown() -> Inputs {
    if let Some(followed) = FOLLOWED.with(Cell::get) {
        return followed;
    }
    let look = posture_model::store::with(|s| s.look());
    build(
        &look,
        SHOWN.with(Cell::get),
        TINT.with(Cell::get),
        BACKDROP.with(Cell::get),
    )
}

/// The one place outside tests that an `Inputs` is made: the Look settings,
/// with a mode and a tint already resolved. [`inputs`] resolves them and
/// [`shown`] reuses the last resolution; both end here, so the two cannot
/// map a Look setting differently.
fn build(look: &Look, mode: Mode, tint: Tint, backdrop: Option<Backdrop>) -> Inputs {
    Inputs {
        mode,
        accent: look.accent,
        neutral: look.neutral,
        contrast: look.contrast,
        motion: (look.motion.scale() * 100.0).round() as u8,
        tint,
        backdrop,
        solid: SOLID.with(Cell::get),
    }
}

/// The Look setting's reach with the wallpaper's hues, as the panel last
/// sampled it (`super::wallpaper`), the accent on the colour the Look pane
/// picked. Off until a sample exists: a wallpaper with no usable colour, or
/// one not sampled yet, leaves the tokens shipped.
fn tint(reach: Reach, sample: Option<&Sample>, pick: u8) -> Tint {
    if reach == Reach::Off {
        return Tint::Off;
    }
    match (reach, sample.map(|s| s.palette(usize::from(pick)))) {
        (Reach::Accents, Some(p)) => Tint::Accents(p),
        (Reach::Full, Some(p)) => Tint::Full(p),
        _ => Tint::Off,
    }
}

/// The mode the sun asks for, or dark where no location is known.
fn sun_mode() -> Mode {
    super::sun::daylight_now()
        .map(|e| super::sun::mode(e, shown_mode()))
        .unwrap_or(Mode::Dark)
}

/// `wanted` if it may be shown now: at startup, while the session is
/// locked, or once it has waited `PATIENCE`. Otherwise the mode on screen,
/// with `wanted` remembered.
fn when_unseen(wanted: Mode) -> Mode {
    let now = shown_mode();
    if wanted == now || !STARTED.with(Cell::get) {
        PENDING.with(|p| *p.borrow_mut() = None);
        return wanted;
    }
    let since = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        match *p {
            Some((m, t)) if m == wanted => t,
            _ => {
                *p = Some((wanted, Instant::now()));
                Instant::now()
            }
        }
    });
    if super::locked::is_locked() || since.elapsed() >= PATIENCE {
        PENDING.with(|p| *p.borrow_mut() = None);
        wanted
    } else {
        now
    }
}

/// The mode Auto shows: the sun's, at once when Auto was chosen just now
/// (the person asked, and is looking at it), else when nobody is looking
/// ([`when_unseen`]).
fn auto_mode(sun: Mode, chosen_now: bool) -> Mode {
    if chosen_now {
        PENDING.with(|p| *p.borrow_mut() = None);
        return sun;
    }
    when_unseen(sun)
}

/// `POSTURE_MODE` forces a mode: the render harness checks both.
fn forced() -> Option<Mode> {
    match std::env::var("POSTURE_MODE").as_deref() {
        Ok("light") => Some(Mode::Light),
        Ok("dark") => Some(Mode::Dark),
        _ => None,
    }
}

/// The theme inputs right now: the owner's answer, published, in every
/// process but the owner; resolved here in the owner, and in a process that
/// finds nothing published yet (the owner is not up).
pub fn inputs() -> Inputs {
    if !OWNER.with(Cell::get)
        && let Some(mut inputs) = published()
    {
        if let Some(mode) = forced() {
            inputs.mode = mode;
        }
        FOLLOWED.with(|f| f.set(Some(inputs)));
        return inputs;
    }
    let inputs = resolve();
    if OWNER.with(Cell::get) {
        publish(inputs);
    }
    inputs
}

/// Resolve the inputs from the Look settings, the sun and the wallpaper's
/// cache line.
fn resolve() -> Inputs {
    let look = posture_model::store::with(|s| s.look());
    // Whether the mode setting moved since the last resolution: then the
    // person just chose it, and Auto shows the sun's answer at once.
    let chosen_now = SETTING.with(|c| c.replace(Some(look.mode))) != Some(look.mode);
    let battery_dark = BATTERY_DARK.with(Cell::get).then_some(Mode::Dark);
    let mode = forced()
        .or(battery_dark)
        .unwrap_or_else(|| match look.mode {
            // A choice made in the pane applies at once: the person made it.
            ThemeMode::Dark => Mode::Dark,
            ThemeMode::Light => Mode::Light,
            ThemeMode::Auto => auto_mode(sun_mode(), chosen_now),
        });
    // One read of the one-line cache for both of the wallpaper's inputs.
    // While battery-dark holds the wallpaper at solid black, text standing on
    // bare wallpaper (the lock screen's switch-user button) sits on black
    // rather than on the cached image behind it.
    let (sample, backdrop) = match super::wallpaper::read() {
        Some((sample, backdrop)) => (sample, Some(backdrop)),
        None => (None, None),
    };
    let backdrop = if battery_dark.is_some() {
        Some(Backdrop {
            luminance: 0,
            spread: 0,
        })
    } else {
        backdrop
    };
    let tint = tint(look.tint, sample.as_ref(), look.tint_colour);
    SHOWN.with(|s| s.set(mode));
    TINT.with(|t| t.set(tint));
    BACKDROP.with(|b| b.set(backdrop));
    STARTED.with(|s| s.set(true));
    build(&look, mode, tint, backdrop)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Choosing Auto shows the sun's mode at once; the sun moving while Auto
    /// is already set waits until nobody is looking.
    #[test]
    fn auto_applies_at_once_when_chosen_and_waits_when_the_sun_moves() {
        STARTED.with(|s| s.set(true));
        SHOWN.with(|s| s.set(Mode::Dark));
        PENDING.with(|p| *p.borrow_mut() = None);
        // Chosen just now: the sun says light, light it is.
        assert_eq!(auto_mode(Mode::Light, true), Mode::Light);
        // Already on Auto, the sun turns: the dark on screen stays for now.
        SHOWN.with(|s| s.set(Mode::Dark));
        assert_eq!(auto_mode(Mode::Light, false), Mode::Dark);
        assert!(PENDING.with(|p| p.borrow().is_some()));
        // Choosing Auto again clears the wait and applies.
        assert_eq!(auto_mode(Mode::Light, true), Mode::Light);
        assert!(PENDING.with(|p| p.borrow().is_none()));
    }

    /// The battery's forced dark wins over Light, and letting go of it
    /// brings Auto's sun answer back at once.
    #[test]
    fn battery_dark_layers_over_the_setting_and_lets_go_at_once() {
        STARTED.with(|s| s.set(true));
        assert!(set_battery_dark(true));
        assert!(!set_battery_dark(true), "no change, no resolve");
        assert!(BATTERY_DARK.with(Cell::get));
        let resolved = resolve();
        assert_eq!(resolved.mode, Mode::Dark);
        assert_eq!(
            resolved.backdrop,
            Some(Backdrop {
                luminance: 0,
                spread: 0,
            })
        );
        assert!(set_battery_dark(false));
        // The next resolution reads as a fresh choice of the setting.
        assert_eq!(SETTING.with(Cell::get), None);
    }

    /// What the owner writes is what a follower reads, tint and backdrop
    /// included.
    #[test]
    fn the_published_inputs_round_trip() {
        let inputs = Inputs {
            mode: Mode::Light,
            tint: posture_tokens::Tint::Full(posture_tokens::Palette {
                primary: 200,
                ground: 30,
                secondary: Some(310),
            }),
            backdrop: Some(Backdrop {
                luminance: 62,
                spread: 9,
            }),
            ..Inputs::default()
        };
        let json = serde_json::to_string(&inputs).unwrap();
        assert_eq!(serde_json::from_str::<Inputs>(&json).unwrap(), inputs);
    }
}
