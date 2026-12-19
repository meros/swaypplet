//! The settings file: what the pane changes that is not the glass material.
//!
//! Two files, three optional sections each, and the same shape as glass:
//!
//! - `/etc/swaypplet/settings.json` is the *system default*, written by Nix
//!   (`users/modules/theme/settings.nix` in the nixos repo). Optional; a
//!   host without one gets the constants this binary ships, which are the
//!   same numbers.
//! - `~/.config/swaypplet/settings.json` is the user's override. A section
//!   that is present replaces the system's section whole; one that is
//!   absent means "the system default", which is what Reset returns to.
//!
//! So the user file is a record of what was changed rather than a dump of
//! every value, and a fresh account has no file at all. The wallpaper has no
//! system section here: its system default is the sway config's own `bg`
//! line, which `wallpaper::system_default` reads back from the compositor.
//!
//! Three processes touch the user file and none of them share memory. The
//! panel (`swaypplet_app::run`) writes on every edit, coalesced by [`SAVE_DEBOUNCE_MS`],
//! and publishes the new value in-process through [`subscribe`] and [`watch`] so the bar's
//! clock and the OSD route follow without a restart. `swaypplet settings`
//! (`cli.rs`) writes it from a keybind or a script. The idle manager
//! (`swaypplet_idle::run`) only reads. So every reader watches the file's mtime on a
//! one-second tick — the idle loop on its own (`crates/idle/src/lib.rs`), the panel
//! through [`watch`] — and reloads when it moves. Nothing here talks to
//! systemd or sway.
//!
//! Glass is deliberately not in this file. `glass.json` is an override of a
//! *system* material that Nix ships and the pane exports back to Nix; the
//! values here have no Nix side and no export. Two files with two meanings
//! read better than one file with a footnote.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::Value;

use glib::prelude::*;
use swaypplet_base_core::service::{Observed, Subscription};

pub use super::schema::*;

/// How long after the last edit the file is written. Long enough that a
/// slider drag is one write, short enough that a switch flipped just before
/// the panel is closed still lands.
const SAVE_DEBOUNCE_MS: u64 = 800;

/// Where Nix leaves the system defaults. `SWAYPPLET_SETTINGS_CONFIG`
/// overrides it, for the render harness and for trying a set of defaults
/// without a rebuild.
const SYSTEM_CONFIG: &str = "/etc/swaypplet/settings.json";

/// Which file is being read, which decides how loud an unknown key is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    /// Nix wrote it, from a table `cross-repo-guard.nix` checks against
    /// `crates/model/data/settings-defaults.json`; a key that still gets here is a bug,
    /// and it is logged as one.
    System,
    /// A person or the CLI wrote it; a stale or misspelled key is a warning.
    User,
}

/// One settings file, either layer. Missing is empty; unparseable is empty
/// with a warning; a key the structs do not have is reported and dropped,
/// which is what serde would have done silently; a value out of range is
/// clamped.
fn read(path: &std::path::Path, layer: Layer) -> Settings {
    let Ok(raw) = std::fs::read(path) else {
        return Settings::default();
    };
    let mut value: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("settings: ignoring unreadable {}: {e}", path.display());
            return Settings::default();
        }
    };
    super::schema::migrate(&mut value);
    for key in unknown_keys(&value) {
        match layer {
            Layer::System => log::error!(
                "settings: {} has `{key}`, which this build does not know — ignored; \
                 theme/settings.nix and crates/model/data/settings-defaults.json disagree",
                path.display()
            ),
            Layer::User => log::warn!(
                "settings: {} has `{key}`, which this build does not know — ignored",
                path.display()
            ),
        }
    }
    match serde_json::from_value::<Settings>(value) {
        Ok(settings) => settings.sanitized(),
        Err(e) => {
            log::warn!("settings: ignoring {}: {e}", path.display());
            Settings::default()
        }
    }
}

impl Settings {
    /// The user's file, or nothing overridden when there is none or it does
    /// not parse. A stale file is logged and ignored rather than failing the
    /// caller: the system default is always a safe answer.
    pub fn load() -> Settings {
        read(&path(), Layer::User)
    }

    /// Write the file, or remove it when everything is back at the default.
    pub fn save(&self) {
        let path = path();
        if self.is_default() {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => log::warn!("settings: cannot remove {}: {e}", path.display()),
            }
            return;
        }
        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            log::warn!("settings: cannot create {}: {e}", parent.display());
            return;
        }
        match serde_json::to_vec_pretty(self) {
            // With a final newline: the file is meant to be opened in an
            // editor as well as by this module.
            Ok(mut json) => {
                json.push(b'\n');
                if let Err(e) = std::fs::write(&path, json) {
                    log::warn!("settings: cannot write {}: {e}", path.display());
                }
            }
            Err(e) => log::warn!("settings: cannot serialise: {e}"),
        }
    }
}

/// The system defaults, read once per process. Nix rewrites the file only
/// on a switch, which restarts every unit that reads it.
pub fn system() -> &'static Settings {
    static SYSTEM: OnceLock<Settings> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        // This crate's tests read no system file: the host's
        // /etc/swaypplet/settings.json is whatever the last switch wrote, and
        // a default changed here before that switch would fail the tests
        // that compare against the defaults, which blocks the push that the
        // switch waits for.
        let path = match std::env::var("SWAYPPLET_SETTINGS_CONFIG") {
            Ok(p) => PathBuf::from(p),
            Err(_) if cfg!(test) => return Settings::default(),
            Err(_) => PathBuf::from(SYSTEM_CONFIG),
        };
        read(&path, Layer::System)
    })
}

/// `~/.config/swaypplet/settings.json`.
pub fn path() -> PathBuf {
    swaypplet_base_core::paths::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("swaypplet")
        .join("settings.json")
}

// ── The panel's live copy ───────────────────────────────────────────────
//
// Main thread only, like every widget that reads it. The idle manager never
// touches this half: it reads the file.

thread_local! {
    static LIVE: Observed<Settings> = Observed::new(Settings::default());
    static SAVE_TIMER: swaypplet_base_core::spawn::Timeout = swaypplet_base_core::spawn::Timeout::new();
    /// While `true` (e.g. during Grading Rail live scrubbing or Compare Before
    /// peek), in-memory edits notify observers immediately without scheduling
    /// disk writes until grading exits.
    static DEFER_SAVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether an edit occurred while [`DEFER_SAVE`] was held.
    static DEFER_DIRTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Read the file into the live copy. Once, at panel startup, before anything
/// that observes it is built.
pub fn init() {
    LIVE.with(|live| live.set(Settings::load()));
}

/// Follow the file for the life of the process: a write by `swaypplet
/// settings` (or by hand) lands in the live copy as soon as it is renamed
/// into place (`swaypplet_base_core::watch`, inotify; nothing polls). The panel's own
/// saves reload to what is already live, which `set_if_changed` drops.
pub fn follow_file() {
    let monitors = swaypplet_base_core::watch::files(&[path()], || {
        LIVE.with(|live| live.set_if_changed(Settings::load()));
    });
    // For the life of the process.
    std::mem::forget(monitors);
}

/// A snapshot of the live copy. For one field on a hot path, [`with`]
/// reads without the clone.
///
/// The live copy is a thread-local, so this is a main-thread read. On a
/// worker it does not fail and does not warn: it answers with a
/// default-constructed `Settings`, which looks like a session where nothing
/// was ever changed. Read what a worker needs before you spawn it and hand
/// the values over. `swaypplet_ui::theme::wallpaper::picked_wallpaper` carries the scar.
pub fn current() -> Settings {
    LIVE.with(|live| live.with(Clone::clone))
}

/// Read the live copy in place. Do not call [`update`] from inside `f`.
pub fn with<R>(f: impl FnOnce(&Settings) -> R) -> R {
    LIVE.with(|live| live.with(f))
}

/// Run `cb` when the live copy changes, until the guard drops. The
/// callback sees the new value through [`current`].
pub fn subscribe(cb: impl Fn() + 'static) -> Subscription {
    LIVE.with(|live| live.subscribe(cb))
}

/// Run `cb` with `owner` when the live copy changes, while `owner` lives.
pub fn watch<O: IsA<glib::Object>>(owner: &O, cb: impl Fn(&O) + 'static) {
    LIVE.with(|live| live.watch(owner, cb));
}

/// Run `cb` when the live copy changes, for the rest of the process. For
/// observers built once at startup.
pub fn observe_forever(cb: impl Fn() + 'static) {
    LIVE.with(|live| live.connect_change_forever(cb));
}

/// Observers of the live copy registered now.
pub fn slot_count() -> usize {
    LIVE.with(|live| live.slot_count())
}

/// Run `cb` with the new `select` of the live copy when, and only when, it
/// changed, until the guard drops. The settings notify on every edit (a
/// slider drag is dozens), so an observer that cares about one section
/// would otherwise redo its work for every other section's edit.
pub fn subscribe_section<T: PartialEq + Clone + 'static>(
    select: impl Fn(&Settings) -> T + 'static,
    cb: impl Fn(T) + 'static,
) -> Subscription {
    let latest = Latest::new(with(&select));
    subscribe(move || {
        // Read and compared before `cb` runs, so `cb` may edit the settings.
        if let Some(now) = latest.moved(with(&select)) {
            cb(now);
        }
    })
}

/// [`subscribe_section`] for as long as `owner` lives.
pub fn watch_section<O: IsA<glib::Object>, T: PartialEq + Clone + 'static>(
    owner: &O,
    select: impl Fn(&Settings) -> T + 'static,
    cb: impl Fn(&O, T) + 'static,
) {
    let weak = owner.downgrade();
    subscribe_section(select, move |now| {
        if let Some(owner) = weak.upgrade() {
            cb(&owner, now);
        }
    })
    .bind(owner);
}

/// [`subscribe_section`] for the rest of the process.
pub fn observe_section_forever<T: PartialEq + Clone + 'static>(
    select: impl Fn(&Settings) -> T + 'static,
    cb: impl Fn(T) + 'static,
) {
    subscribe_section(select, cb).forever();
}

/// The last value an observer saw.
struct Latest<T>(RefCell<T>);

impl<T: PartialEq + Clone> Latest<T> {
    fn new(initial: T) -> Self {
        Self(RefCell::new(initial))
    }

    /// `now` if it differs from the last value, which it then becomes.
    fn moved(&self, now: T) -> Option<T> {
        let mut last = self.0.borrow_mut();
        if *last == now {
            return None;
        }
        *last = now.clone();
        Some(now)
    }
}

/// Change the live copy, notify observers now, and write the file after the
/// debounce (unless [`set_defer_save`] is active). A no-op edit is dropped
/// before it reaches either.
pub fn update(edit: impl FnOnce(&mut Settings)) {
    let mut next = current();
    edit(&mut next);
    LIVE.with(|live| {
        if live.with(|cur| *cur == next) {
            return;
        }
        live.set(next);
        if DEFER_SAVE.with(std::cell::Cell::get) {
            DEFER_DIRTY.with(|d| d.set(true));
        } else {
            schedule_save();
        }
    });
}

/// Defer disk writes to `~/.config/swaypplet/settings.json` while `defer` is
/// true (live Grading Rail preview / Compare peek). Leaving deferred mode
/// schedules one coalesced save if any edit landed while deferred.
pub fn set_defer_save(defer: bool) {
    let prev = DEFER_SAVE.with(|d| d.replace(defer));
    if prev == defer {
        return;
    }
    if defer {
        SAVE_TIMER.with(|timer| timer.cancel());
    } else if DEFER_DIRTY.with(|d| d.replace(false)) {
        schedule_save();
    }
}

/// Whether disk persistence is currently deferred by [`set_defer_save`].
pub fn is_save_deferred() -> bool {
    DEFER_SAVE.with(std::cell::Cell::get)
}

/// Set one dotted key (`"look.mode"`, `"night_light.night_k"`) on the live
/// copy, notifying observers immediately and following [`set_defer_save`].
pub fn set_key(key: &str, value: Value) -> Result<(), String> {
    let mut result = Ok(());
    update(|s| {
        result = s.set(key, value);
    });
    result
}

/// Change one section of the live copy: take what is in force, let `f`
/// change it, and store it as an override — or as no override, when it is
/// back at the binary's default, which keeps the file honest about what
/// was changed.
pub fn edit<S: Section>(f: impl FnOnce(&mut S)) {
    update(|s| {
        let mut section = S::in_force(s);
        f(&mut section);
        *S::slot(s) = (section != S::default()).then_some(section);
    });
}

/// Drop one section's override from the live copy.
pub fn reset<S: Section>() {
    update(|s| *S::slot(s) = None);
}

fn schedule_save() {
    SAVE_TIMER.with(|timer| {
        timer.arm(std::time::Duration::from_millis(SAVE_DEBOUNCE_MS), || {
            current().save()
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("swaypplet-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn a_section_observer_hears_only_its_own_section_move() {
        let latest = Latest::new(Some(1));
        assert_eq!(latest.moved(Some(1)), None, "another section's edit");
        assert_eq!(latest.moved(Some(2)), Some(Some(2)));
        assert_eq!(latest.moved(Some(2)), None, "said once");
        assert_eq!(latest.moved(None), Some(None), "a reset is a change");
    }

    #[test]
    fn out_of_range_values_are_clamped_and_unknown_keys_reported() {
        let file = scratch("clamp.json");
        std::fs::write(
            &file,
            r#"{"idle": {"dim_level": 0, "lock_after_s": 0}, "keys": {"volume_step": 90},
                "alerts": {"stack": 9, "quiet_to_h": 40}, "night": {"temp": 1}, "bar": {"clok": true}}"#,
        )
        .unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(unknown_keys(&value), vec!["bar.clok", "night"]);
        let s = read(&file, Layer::User);
        let idle = s.idle.unwrap();
        assert_eq!(idle.dim_level, 1);
        // Zero on a timer is a valid "never" and is left alone.
        assert_eq!(idle.lock_after_s, 0);
        assert_eq!(s.keys.unwrap().volume_step, 25);
        assert_eq!(s.alerts.unwrap().stack, 5);
        assert_eq!(s.alerts.unwrap().quiet_to_h, 23);
        // The unknown key is dropped; the section it sat in still loads.
        assert!(s.bar.is_some());
        // A file that is not JSON is the same as no file.
        std::fs::write(&file, "not json").unwrap();
        assert!(read(&file, Layer::System).is_default());
    }

    #[test]
    fn the_system_layer_reads_a_full_file_without_consulting_itself() {
        // `read(_, System)` is what `system()` runs inside its OnceLock. If
        // anything on this path reached for `system()` the real process
        // would hang; here it would recurse into `read` and, at worst,
        // overflow. Either way the shape of the call is what is guarded.
        let file = scratch("system.json");
        std::fs::write(&file, include_str!("../data/settings-defaults.json")).unwrap();
        let s = read(&file, Layer::System);
        assert_eq!(s.idle, Some(Idle::default()));
        assert_eq!(s.alerts, Some(Alerts::default()));
        assert!(s.wallpaper.is_none());
    }
}
