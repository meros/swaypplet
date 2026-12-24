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
use std::path::{Path, PathBuf};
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

/// One settings file, either layer. Missing is empty; one that is there and
/// cannot be read or parsed is an error, never the same as missing: saving
/// what a missing file means would drop what is in it. A key the structs do
/// not have is reported and dropped, which is what serde would have done
/// silently; a value out of range is clamped.
fn read(path: &Path, layer: Layer) -> Result<Settings, String> {
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let bad = |e: serde_json::Error| format!("{} is not valid settings: {e}", path.display());
    let mut value: Value = serde_json::from_slice(&raw).map_err(bad)?;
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
    let settings = serde_json::from_value::<Settings>(value).map_err(bad)?;
    Ok(settings.sanitized())
}

/// [`read`] for who only wants to know what is in force.
fn read_or_default(path: &Path, layer: Layer) -> Settings {
    read(path, layer).unwrap_or_else(|e| {
        log::warn!("settings: ignored: {e}");
        Settings::default()
    })
}

/// Write `settings` as the user's file at `path`, or remove it when nothing
/// is overridden. A file that is there and cannot be read is moved aside
/// first, to `<name>.unreadable`: these settings do not come from it, so it
/// may be the only copy of what the user chose.
fn save_to(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Err(e) = read(path, Layer::User) {
        let mut aside = path.as_os_str().to_owned();
        aside.push(".unreadable");
        let aside = PathBuf::from(aside);
        std::fs::rename(path, &aside)?;
        log::warn!("settings: {e}; it is kept as {}", aside.display());
    }
    if settings.is_default() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    // With a final newline: the file is meant to be opened in an editor as
    // well as by this module.
    let mut json = serde_json::to_vec_pretty(settings)?;
    json.push(b'\n');
    // Whole or not at all, so that no reader meets half of it.
    swaypplet_base_core::fs::write_atomic(path, json)
}

impl Settings {
    /// The user's file, or nothing overridden when there is none or it does
    /// not parse. A stale file is logged and ignored rather than failing the
    /// caller: the system default is always a safe answer. To change the
    /// settings and save them, [`Settings::load_to_edit`].
    pub fn load() -> Settings {
        read_or_default(&path(), Layer::User)
    }

    /// The user's file, to change and [`save`](Self::save). An error when it
    /// is there and cannot be read: what is saved then would replace it with
    /// the defaults.
    pub fn load_to_edit() -> Result<Settings, String> {
        read(&path(), Layer::User)
    }

    /// Write the file, or remove it when everything is back at the default.
    pub fn save(&self) {
        let path = path();
        if let Err(e) = save_to(&path, self) {
            log::warn!("settings: cannot write {}: {e}", path.display());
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
        read_or_default(&path, Layer::System)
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
/// saves reload to what is already live, which `set_if_changed` drops. A
/// file that cannot be read, such as one that is half written, changes
/// nothing: the next edit would save the defaults over the user's choices.
pub fn follow_file() {
    let monitors =
        swaypplet_base_core::watch::files(&[path()], || match read(&path(), Layer::User) {
            Ok(settings) => {
                LIVE.with(|live| live.set_if_changed(settings));
            }
            Err(e) => log::warn!("settings: kept as they are: {e}"),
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
/// back at what the system says, which keeps the file honest about what
/// was changed.
pub fn edit<S: Section>(f: impl FnOnce(&mut S)) {
    update(|s| {
        let mut section = S::in_force(s);
        f(&mut section);
        *S::slot(s) = as_override(section, &S::in_force(&Settings::default()));
    });
}

/// `section` as the user's file holds it, where the system has `system`. The
/// binary's own default does not count: where the system differs from it, it
/// is a choice like any other, and dropping it would put the system's back.
fn as_override<S: PartialEq>(section: S, system: &S) -> Option<S> {
    (section != *system).then_some(section)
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
        let s = read(&file, Layer::User).unwrap();
        let idle = s.idle.unwrap();
        assert_eq!(idle.dim_level, 1);
        // Zero on a timer is a valid "never" and is left alone.
        assert_eq!(idle.lock_after_s, 0);
        assert_eq!(s.keys.unwrap().volume_step, 25);
        assert_eq!(s.alerts.unwrap().stack, 5);
        assert_eq!(s.alerts.unwrap().quiet_to_h, 23);
        // The unknown key is dropped; the section it sat in still loads.
        assert!(s.bar.is_some());
        // For who only reads, a file that is not JSON is the same as no file.
        std::fs::write(&file, "not json").unwrap();
        assert!(read_or_default(&file, Layer::System).is_default());
    }

    fn chosen() -> Settings {
        Settings {
            look: Some(Look {
                tint: Tint::Accents,
                ..Look::default()
            }),
            ..Settings::default()
        }
    }

    #[test]
    fn a_save_is_whole_and_leaves_no_other_file() {
        let file = scratch("whole/settings.json");
        save_to(&file, &chosen()).unwrap();
        // A reader that has the old file open keeps the old one, whole: the
        // new one is another file in its place.
        let mut old = std::fs::File::open(&file).unwrap();
        let mut next = chosen();
        next.bar = Some(Bar::default());
        save_to(&file, &next).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut old, &mut text).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), chosen());
        assert_eq!(read(&file, Layer::User), Ok(next));
        let dir = std::fs::read_dir(file.parent().unwrap()).unwrap();
        assert_eq!(dir.count(), 1);
        // Nothing overridden is no file.
        save_to(&file, &Settings::default()).unwrap();
        assert!(!file.exists());
        assert_eq!(read(&file, Layer::User), Ok(Settings::default()));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_never_lost() {
        let aside = scratch("damaged/settings.json.unreadable");
        let file = scratch("damaged/settings.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for damaged in [
            "",
            r#"{"look": {"tint": "acc"#,
            // A value of another build costs its whole file.
            r#"{"look": {"tint": "rainbow"}, "bar": {"tray": false}}"#,
        ] {
            for settings in [chosen(), Settings::default()] {
                std::fs::write(&file, damaged).unwrap();
                assert!(read(&file, Layer::User).is_err(), "{damaged}");
                save_to(&file, &settings).unwrap();
                assert_eq!(std::fs::read_to_string(&aside).unwrap(), damaged);
                assert_eq!(read(&file, Layer::User), Ok(settings));
            }
        }
    }

    #[test]
    fn a_choice_that_the_system_does_not_have_is_kept() {
        let ours = Look::default();
        let system = Look {
            tint: Tint::Full,
            ..Look::default()
        };
        assert_eq!(as_override(ours, &system), Some(ours));
        assert_eq!(as_override(system, &system), None);
        assert_eq!(as_override(ours, &ours), None);
    }

    #[test]
    fn the_system_layer_reads_a_full_file_without_consulting_itself() {
        // `read(_, System)` is what `system()` runs inside its OnceLock. If
        // anything on this path reached for `system()` the real process
        // would hang; here it would recurse into `read` and, at worst,
        // overflow. Either way the shape of the call is what is guarded.
        let file = scratch("system.json");
        std::fs::write(&file, include_str!("../data/settings-defaults.json")).unwrap();
        let s = read(&file, Layer::System).unwrap();
        assert_eq!(s.idle, Some(Idle::default()));
        assert_eq!(s.alerts, Some(Alerts::default()));
        assert!(s.wallpaper.is_none());
    }
}
