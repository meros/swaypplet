//! The idle manager's rules, as a reducer: [`step`] takes the state and one
//! thing that happened, and returns what the outputs, logind, the locker and
//! the wayland thread have to be told. Nothing in here touches a device, a
//! socket or the clock; [`World`] is the one window onto the machine, so the
//! security invariant in the crate docs (never blank an unlocked session) is
//! something a test can hold the rules to.
//!
//! The run loop in `lib.rs` is the only caller. It keeps the order a pass has
//! always had: drain presence, run the settings check, sleep until the next
//! event or deadline, fire the deadlines, then handle the event.

use std::time::{Duration, Instant};

use posture_base_core::lock_proto::{EXIT_NO_PAM, EXIT_UNAVAILABLE, EXIT_UNLOCKED, RECOVER_REASON};
use posture_model::store::Idle;
use posture_system::presence::Event as PresenceEvent;

use crate::Ev;
use crate::backlight::Light;
use crate::outputs::Power;
use crate::wayland::{LOCK_IDLE, Timeout};

/// How long to wait for the locker before releasing the sleep inhibitor
/// anyway. Suspend must not hang on a locker that fails to start.
///
/// 4 s rather than 3: the compositor now defers `locked` until the lock
/// screen is fully opaque and that frame has been presented, which adds the
/// entrance to the path this deadline bounds. The sleep path suppresses the
/// cross-fade entirely (locker.rs), so in practice it pays none of that, but
/// the deadline has to survive the case where it does. logind's
/// InhibitDelayMaxSec is 5 s, so this still leaves room for the release round
/// trip.
pub(crate) const SLEEP_RELEASE_MAX: Duration = Duration::from_secs(4);

/// How long unlocks stay held without a resume. logind always says when the
/// machine is awake again, unless it restarted in between, and then nothing
/// else would ever let the user back in. Counted on a clock that stands still
/// while the machine sleeps, so a long sleep does not use it up.
pub(crate) const HOLD_MAX: Duration = Duration::from_secs(30);

/// How long the sensor has to say "gone" before the walk-away lock believes
/// it. It reads 0 for a moment with someone sitting still in front of it: of
/// 350 departures it reported in two weeks, 14 were over within 2 s.
const AWAY_HOLD: Duration = Duration::from_secs(3);

/// How long the machine has to be left alone, no input and no unlock, before
/// a departure locks it. Hands on the keyboard are better evidence than the
/// sensor, which said "gone" for ten seconds after a fingerprint had matched
/// (2026-12-24), and locked a session five seconds after its unlock.
const AWAY_QUIET: Duration = Duration::from_secs(10);

/// What the rules read from the machine, at the moment they read it.
pub(crate) trait World {
    fn now(&self) -> Instant;
    /// A battery exists and nothing is charging it.
    fn on_battery(&self) -> bool;
    /// Any supply reports online=1.
    fn on_ac(&self) -> bool;
    /// The No Lock switch is armed.
    fn no_lock(&self) -> bool;
    /// The No Sleep switch is armed.
    fn no_sleep(&self) -> bool;
    /// A compositor idle inhibitor is up.
    fn idle_inhibited(&self) -> bool;
}

/// What a step asks of the world, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    Power(&'static str, Power),
    PowerBrightness(&'static str, Power, Light),
    Brightness(&'static str, Light),
    /// Start a supervised locker for this reason.
    StartLocker(&'static str),
    /// Warm the next locker.
    Prewarm,
    /// Tell the locker to accept no unlock (`true`), or that unlocks count
    /// again. Applies to a locker started later too.
    HoldUnlock(bool),
    ReleaseSleepInhibitor,
    SetLockedHint(bool),
    /// Re-arm the wayland thread's timers for this tier set.
    Retime(Idle),
    /// `systemctl suspend`.
    Suspend,
    /// A source died: exit(1).
    Exit,
}

/// One thing a pass of the run loop hands the rules.
pub(crate) enum Input {
    /// Every presence event queued since the last pass. Taken as one batch,
    /// because only where the sensor settled is an edge.
    Presence(Vec<PresenceEvent>),
    /// The settings check is due. `reload` is the file, read again when it
    /// was written; `minute` the local minute of day; `next_check` the next
    /// minute boundary when this check was due by the clock.
    Settings {
        reload: Option<Idle>,
        minute: u16,
        next_check: Option<Instant>,
    },
    /// The loop woke: fire whatever deadline has passed.
    Deadlines,
    Event(Ev),
}

pub(crate) struct State {
    /// The tiers as the file has them.
    pub saved: Idle,
    /// The tiers in force this minute: `saved`, or the night window's.
    pub cfg: Idle,
    pub settings_changed: bool,
    pub next_settings_check: Instant,
    pub locker_active: bool,
    /// True only between the compositor's lock confirmation (LockerUp) and
    /// LockerGone. locker_active alone means "a launch is in flight".
    pub locker_confirmed: bool,
    /// The locker accepted an unlock and has not exited yet. Its lock is
    /// still up, but nothing may count on it.
    pub locker_leaving: bool,
    /// The locker promised to accept no unlock until it is freed.
    pub locker_held: bool,
    /// A lock was asked for while the locker was leaving: start this one when
    /// it is gone.
    pub relock: Option<&'static str>,
    /// Some(_) from PrepareForSleep(true) to PrepareForSleep(false), while
    /// unlocks are held; the instant is where that is given up (`HOLD_MAX`).
    pub sleeping: Option<Instant>,
    /// Deadline for releasing the sleep inhibitor while a locker launch is in
    /// flight. Some(_) means PrepareForSleep(true) arrived and we still hold
    /// the inhibitor.
    pub sleep_release: Option<Instant>,
    /// When the locked, idle session's backlight should fade to `dim_level`.
    /// Some(_) only while locked AND idle AND neither dimmed nor blanked; any
    /// input or unlock clears it. See `lock_dim_deadline`.
    pub lock_dim_at: Option<Instant>,
    /// When the locked, idle session's outputs should go off. Some(_) only
    /// while locked AND idle; any input clears it. See `blank_deadline`.
    pub blank_at: Option<Instant>,
    /// True after these rules powered the outputs off, until they power them
    /// back on. Kept across an abnormal locker exit so the next keypress
    /// still rescues a dark screen without spamming `output * power on` on
    /// every 2 s pause while unlocked.
    pub blanked: bool,
    /// The power source as last read, for the blank tier. Read again at every
    /// arm and on the minute check rather than watched: a minute's lag on an
    /// unplug costs at most a minute of lit lock screen.
    pub battery: bool,
    /// Why the current locker was started ("idle" | "manual" | "sleep" |
    /// "switch"); decides whether LockerUp blanks the outputs.
    pub lock_reason: &'static str,
    /// Mirrors the logind session Active property.
    pub session_active: bool,
    /// True only while the dim tier's 10% is on the screen, so the resume
    /// restores brightness it actually took away.
    pub dimmed: bool,
    /// Mirrors the sensor, for the tiers that ask whether anyone is here.
    /// None until the first reading lands.
    pub present: Option<bool>,
    /// When the sensor said the user left, until that locks the session or
    /// turns out wrong. One departure is one lock at most.
    pub away_since: Option<Instant>,
    /// Input within the last `LOCK_IDLE`, as the compositor tells it.
    pub input_active: bool,
    /// The last sign of someone at the machine: the end of input, or an
    /// unlock (a fingerprint or a face is no input to the compositor).
    pub last_input: Option<Instant>,
}

impl State {
    pub fn new(saved: Idle, cfg: Idle, next_settings_check: Instant, battery: bool) -> Self {
        Self {
            saved,
            cfg,
            settings_changed: false,
            next_settings_check,
            locker_active: false,
            locker_confirmed: false,
            locker_leaving: false,
            locker_held: false,
            relock: None,
            sleeping: None,
            sleep_release: None,
            lock_dim_at: None,
            blank_at: None,
            blanked: false,
            battery,
            lock_reason: "manual",
            session_active: true,
            dimmed: false,
            present: None,
            away_since: None,
            input_active: false,
            last_input: None,
        }
    }

    /// When the departure under way locks the session. `None` while there is
    /// none, or while input says otherwise: the end of input sets the time.
    fn away_lock_at(&self) -> Option<Instant> {
        let held = self.away_since? + AWAY_HOLD;
        if self.input_active {
            return None;
        }
        Some(self.last_input.map_or(held, |t| held.max(t + AWAY_QUIET)))
    }

    /// Whether the settings check runs this pass.
    pub fn settings_due(&self, now: Instant) -> bool {
        self.settings_changed || now >= self.next_settings_check
    }

    /// The nearest deadline the loop has to wake for.
    pub fn deadline(&self) -> Instant {
        [
            Some(self.next_settings_check),
            self.sleep_release,
            self.sleeping,
            self.lock_dim_at,
            self.blank_at,
            self.away_lock_at(),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(self.next_settings_check)
    }
}

/// When the locked, idle session's outputs should go off, counted from now.
///
/// The blank deadline is the ONLY thing that blanks the screen. Blanking used
/// to be tangled into three separate paths: a 600 ms deferred blank after any
/// idle or presence lock, a 30 s re-blank tier after input while locked, and
/// the pre-suspend blank. Two of those meant that locking for any reason, or
/// glancing at the machine and looking away, put the panel out within a
/// second, and the lock screen was effectively never visible.
///
/// Now: lock and blank are unrelated. Locking leaves the screen lit. The
/// outputs go off only after `blank_after_s` of continuous idle time *while
/// locked*, and any input resets it. The suspend path still blanks, because
/// that is the machine powering down rather than an idle policy. `None` is
/// the setting's "never": the lock screen stays lit until something else
/// turns it off.
///
/// On battery the tier is the shorter of the two settings
/// (`Idle::blank_after_on`). The power source is read by the caller at arm
/// time and again on the minute check, so unplugging while locked shortens a
/// countdown already running.
fn blank_deadline(
    cfg: &Idle,
    on_battery: bool,
    now: Instant,
    elapsed: Duration,
) -> Option<Instant> {
    let secs = cfg.blank_after_on(on_battery);
    (secs > 0).then(|| now + Duration::from_secs(u64::from(secs)).saturating_sub(elapsed))
}

/// When the locked, idle session's backlight should dim to `dim_level`,
/// counted from `now` minus whatever idle time (`elapsed`) already passed
/// before `Idled(LockIdle)` fired. `None` is the setting's "never".
fn lock_dim_deadline(cfg: &Idle, now: Instant, elapsed: Duration) -> Option<Instant> {
    let secs = cfg.lock_dim_after_s;
    (secs > 0).then(|| now + Duration::from_secs(u64::from(secs)).saturating_sub(elapsed))
}

fn lock_dim_label(cfg: &Idle) -> String {
    match cfg.lock_dim_after_s {
        0 => "never (setting)".to_string(),
        secs => format!("{secs}s"),
    }
}

/// The blank tier as the log lines say it: `300s (on battery)`, `900s`, or
/// the setting's never.
fn blank_label(cfg: &Idle, on_battery: bool) -> String {
    match cfg.blank_after_on(on_battery) {
        0 => "never (setting)".to_string(),
        secs if on_battery && secs != cfg.blank_after_s => format!("{secs}s (on battery)"),
        secs => format!("{secs}s"),
    }
}

pub(crate) fn step(s: &mut State, input: Input, w: &impl World) -> Vec<Effect> {
    let mut out = Vec::new();
    match input {
        Input::Presence(events) => presence(s, events, w, &mut out),
        Input::Settings {
            reload,
            minute,
            next_check,
        } => settings(s, reload, minute, next_check, w, &mut out),
        Input::Deadlines => deadlines(s, w, &mut out),
        Input::Event(ev) => event(s, ev, w, &mut out),
    }
    out
}

fn release_inhibitor(s: &mut State, out: &mut Vec<Effect>) {
    if s.sleep_release.take().is_some() {
        out.push(Effect::ReleaseSleepInhibitor);
    }
}

/// Let the machine sleep once the lock is real and nothing can end it.
fn release_if_safe(s: &mut State, out: &mut Vec<Effect>) {
    if s.locker_confirmed && s.locker_held && !s.locker_leaving {
        release_inhibitor(s, out);
    }
}

fn ensure_locked(s: &mut State, reason: &'static str, out: &mut Vec<Effect>) {
    if s.locker_active && s.locker_leaving {
        // The unlock came first, so this lock is still owed.
        if s.relock.is_none() {
            log::info!("lock: unlock under way — locking again after it ({reason})");
            s.relock = Some(reason);
            // Warm now: a sleep that waits for this has four seconds.
            out.push(Effect::Prewarm);
        }
        return;
    }
    if s.locker_active {
        log::info!("lock: locker already running — skip ({reason})");
        return;
    }
    s.locker_active = true;
    s.locker_confirmed = false;
    s.locker_held = false;
    s.lock_reason = reason;
    s.away_since = None;
    out.push(Effect::StartLocker(reason));
}

fn presence(s: &mut State, events: Vec<PresenceEvent>, w: &impl World, out: &mut Vec<Effect>) {
    let mut now_present = None;
    for event in events {
        match event {
            PresenceEvent::Changed(state) => {
                // Only a change in the settled state is an edge to act on;
                // the owner sends its opening reading too.
                if s.present != Some(state) {
                    s.present = Some(state);
                    now_present = Some(state);
                }
            }
            // Display only; the bar is what reads it.
            PresenceEvent::Attention(_) => {}
            // Not a departure, so nothing locks. But the last reading may
            // have been "present", which would hold off the idle lock for as
            // long as the sensor stays away: forget it.
            PresenceEvent::Gone => {
                log::info!("presence: sensor gone — idle timers decide");
                s.present = None;
                s.away_since = None;
                now_present = None;
            }
        }
    }
    let Some(now_present) = now_present else {
        return;
    };
    if now_present {
        log::info!("presence: user back — powering outputs on");
        // The mirror of the blank invariant. Blanking is dangerous without a
        // confirmed lock, so it is guarded; powering on never is, so this is
        // unconditional. Without it, returning to a blanked session leaves
        // you facing a dark screen until you touch something — and the
        // locker is by then already attempting face unlock behind it, so the
        // machine looks dead at exactly the moment it is working.
        //
        // Outputs only, no brightness restore. If the dim tier had faded the
        // screen it stays faded, which is still legible, and the existing
        // input-driven Resumed(Dim) path is what should own brightness —
        // presence is not input, and overriding a deliberate brightness
        // setting from a walk-past would be worse than a dim lock screen.
        //
        // Presence is not input, so it does not *disarm* the blank deadline
        // — but it does light the screen, so it must arm one. Without this, a
        // walk-past after the deadline had already fired would power the
        // panel on with nothing left to turn it off again, and the lock
        // screen would sit lit until someone touched a key.
        s.blanked = false;
        s.away_since = None;
        if s.locker_confirmed {
            s.battery = w.on_battery();
            s.blank_at = blank_deadline(&s.cfg, s.battery, w.now(), Duration::ZERO);
            if !s.dimmed && s.lock_dim_at.is_none() {
                s.lock_dim_at = lock_dim_deadline(&s.cfg, w.now(), Duration::ZERO);
            }
        }
        out.push(Effect::Power("presence.back", Power::On));
    } else if s.locker_active && !s.locker_leaving {
        log::info!("presence: user gone — already locked");
    } else if walk_away_locks(s, w) {
        log::info!("presence: user gone — locking once that holds and nobody touches anything");
        s.away_since = Some(w.now());
    }
}

/// Whether a departure locks the session, and why not. Asked when the sensor
/// reports it and again when it would lock.
fn walk_away_locks(s: &State, w: &impl World) -> bool {
    let why = if !s.cfg.walk_away_lock {
        "walk-away lock off (setting)"
    } else if w.no_lock() {
        "No Lock armed"
    } else if w.idle_inhibited() {
        // Absence is the one tier the compositor cannot suppress for us. The
        // timeout tiers ride ext-idle-notify, which honours idle inhibitors
        // on its own (wayland.rs), so a video player or a hand-set
        // `inhibit_idle` already holds them off; walking away is not idle,
        // so this path has to ask. One IPC round trip, twice a departure
        // rather than on the tick.
        "idle inhibited"
    } else {
        return true;
    };
    log::info!("presence: user gone — {why}, not locking");
    false
}

/// The settings file (an event) and the clock (each minute boundary). An
/// edit is reloaded whole, and the night window is resolved on every check,
/// so one comparison covers both causes: an edit in the pane, and the window
/// opening or closing. The blank duration and the dim level are read from
/// `cfg` at fire time, so they need no re-arm at all.
fn settings(
    s: &mut State,
    reload: Option<Idle>,
    minute: u16,
    next_check: Option<Instant>,
    w: &impl World,
    out: &mut Vec<Effect>,
) {
    if let Some(next) = next_check {
        s.next_settings_check = next;
    }
    let reloaded = std::mem::take(&mut s.settings_changed);
    if let Some(saved) = reload {
        s.saved = saved;
    }
    let fresh = s.saved.resolve(minute);
    let was_battery = std::mem::replace(&mut s.battery, w.on_battery());
    if s.battery != was_battery {
        log::info!(
            "idle: {} — screen off {}",
            if s.battery { "on battery" } else { "on AC" },
            blank_label(&fresh, s.battery)
        );
    }
    let old_lock_dim = s.cfg.lock_dim_after_s;
    let cfg_changed = fresh != s.cfg;
    let tier_changed = cfg_changed || s.battery != was_battery;
    if cfg_changed {
        log::info!(
            "idle: {} — dim {}s to {}%, lock {}s, lock dim {}s, blank {}s, suspend {}s (0 is never)",
            if reloaded {
                "settings changed"
            } else if s.saved.in_night(minute) {
                "night window open"
            } else {
                "night window closed"
            },
            fresh.dim_after_s,
            fresh.dim_level,
            fresh.lock_after_s,
            fresh.lock_dim_after_s,
            fresh.blank_after_s,
            fresh.suspend_after_s
        );
        s.cfg = fresh;
        out.push(Effect::Retime(s.cfg));
    }
    // A blank already counting down was armed against the old tier, or the
    // old power source. Shorten it to the new one, never extend it: the
    // window's job, and the battery tier's, is to put the screen out sooner,
    // and a locked screen that stays lit past the new deadline because the
    // window opened one second too late is the bug this avoids. Plugging in
    // therefore leaves a shorter countdown alone. `None` from the new tier is
    // "never", which disarms.
    if tier_changed && let Some(at) = s.blank_at {
        s.blank_at = blank_deadline(&s.cfg, s.battery, w.now(), Duration::ZERO)
            .map(|fresh_at| at.min(fresh_at));
    }
    if cfg_changed {
        if let Some(at) = s.lock_dim_at {
            s.lock_dim_at =
                lock_dim_deadline(&s.cfg, w.now(), Duration::ZERO).map(|fresh_at| at.min(fresh_at));
        } else if old_lock_dim == 0
            && s.cfg.lock_dim_after_s > 0
            && s.locker_confirmed
            && !s.dimmed
            && !s.blanked
        {
            s.lock_dim_at = lock_dim_deadline(&s.cfg, w.now(), Duration::ZERO);
        }
    }
}

/// Deadlines fire on every pass, event traffic or not.
fn deadlines(s: &mut State, w: &impl World, out: &mut Vec<Effect>) {
    if s.away_lock_at().is_some_and(|d| w.now() >= d) {
        s.away_since = None;
        if walk_away_locks(s, w) {
            log::info!("presence: still gone — locking");
            ensure_locked(s, "presence", out);
        }
    }
    if s.sleep_release.is_some_and(|d| w.now() >= d) {
        log::warn!(
            "before-sleep: no lock to rely on after {SLEEP_RELEASE_MAX:?} — releasing inhibitor anyway"
        );
        // Whatever is on the panel is not a locked screen, and with the
        // cross-fade it may be a half-dissolved one. Blank before releasing,
        // so the last frame scanned out — the one still on the panel at
        // resume, before the compositor repaints — is nothing.
        s.blanked = true;
        s.lock_dim_at = None;
        out.push(Effect::Power("before-sleep.timeout", Power::Off));
        release_inhibitor(s, out);
    }
    if s.sleeping.is_some_and(|d| w.now() >= d) {
        log::warn!("before-sleep: no resume after {HOLD_MAX:?} awake — accepting unlocks again");
        s.sleeping = None;
        s.locker_held = false;
        out.push(Effect::HoldUnlock(false));
    }
    if s.blank_at.is_some_and(|d| w.now() >= d) {
        s.blank_at = None;
        // Gates checked at fire time, not at arm time: the lock must still be
        // confirmed (the security invariant — never blank an unlocked
        // session; a crash relaunch keeps the compositor lock held, so
        // confirmed stays true through the gap) and the session must still be
        // on the seat, since a switch-away lock leaves our idle timers
        // running on a VT we no longer own.
        if s.locker_confirmed && s.session_active {
            s.blanked = true;
            s.lock_dim_at = None;
            log::info!(
                "lock.blank: {} idle while locked",
                blank_label(&s.cfg, s.battery)
            );
            out.push(Effect::Power("lock.blank", Power::Off));
        } else {
            log::info!("lock.blank: skipped (session inactive or locker gone)");
        }
    }
    // Checked after `blank_at` so a clock jump past both tiers powers the
    // panel off directly without pointlessly adjusting brightness first.
    if s.lock_dim_at.is_some_and(|d| w.now() >= d) {
        s.lock_dim_at = None;
        if s.locker_confirmed && s.session_active && !s.dimmed && !s.blanked {
            s.dimmed = true;
            log::info!(
                "lock.dim: {}s idle while locked — {}%",
                s.cfg.lock_dim_after_s,
                s.cfg.dim_level
            );
            out.push(Effect::Brightness("lock.dim", Light::Dim(s.cfg.dim_level)));
        } else {
            log::info!("lock.dim: skipped (session inactive, locker gone, dimmed or blanked)");
        }
    }
}

fn event(s: &mut State, ev: Ev, w: &impl World, out: &mut Vec<Effect>) {
    match ev {
        Ev::Idled(Timeout::Dim) => {
            // Dimming is the first step toward the lock, so No Lock owns it:
            // a screen that fades while you read it is the same complaint as
            // one that locks while you read it.
            if w.no_lock() {
                log::info!("idle.dim: skip (No Lock)");
            } else if s.dimmed || s.blanked {
                log::info!("idle.dim: skip (already dimmed or blanked)");
            } else {
                s.dimmed = true;
                s.lock_dim_at = None;
                log::info!(
                    "idle.dim: {}s idle — {}%",
                    s.cfg.dim_after_s,
                    s.cfg.dim_level
                );
                out.push(Effect::Brightness("idle.dim", Light::Dim(s.cfg.dim_level)));
            }
        }
        // Restore only what this tier faded. The resume fires whether or not
        // the dim did.
        Ev::Resumed(Timeout::Dim) => {
            if std::mem::take(&mut s.dimmed) {
                out.push(Effect::Brightness("idle.dim.resume", Light::Restore));
            }
        }

        Ev::Idled(Timeout::Lock) => {
            // Sitting still is not being away. While the sensor sees someone
            // the 300 s tier is suppressed and the absence path owns locking
            // instead; nothing re-arms this tier until input resumes, which
            // is the intent. With the walk-away lock off nothing would lock
            // after the departure, so then the timer alone decides.
            if w.no_lock() {
                log::info!("idle.lock: skip (No Lock)");
            } else if s.cfg.walk_away_lock && s.present == Some(true) {
                log::info!("idle.lock: skip (present)");
            } else {
                log::info!("idle.lock: {}s idle — fire", s.cfg.lock_after_s);
                ensure_locked(s, "idle", out);
            }
        }
        Ev::Resumed(Timeout::Lock) => {}

        // Input stopped while locked: start counting toward the locked dim
        // and the blank, subtracting `LOCK_IDLE` so the detector's own wait
        // is not double-counted.
        Ev::Idled(Timeout::LockIdle) => {
            s.input_active = false;
            s.last_input = w.now().checked_sub(LOCK_IDLE);
            if s.locker_confirmed && !s.blanked {
                s.battery = w.on_battery();
                s.blank_at = blank_deadline(&s.cfg, s.battery, w.now(), LOCK_IDLE);
                match s.blank_at {
                    Some(_) => {
                        log::info!("lock.blank: armed for {}", blank_label(&s.cfg, s.battery))
                    }
                    None => log::info!("lock.blank: never (setting)"),
                }
                if !s.dimmed {
                    s.lock_dim_at = lock_dim_deadline(&s.cfg, w.now(), LOCK_IDLE);
                    match s.lock_dim_at {
                        Some(_) => log::info!("lock.dim: armed for {}", lock_dim_label(&s.cfg)),
                        None => log::info!("lock.dim: never (setting)"),
                    }
                }
            }
        }
        // Input resumed: cancel any pending locked dim/blank, restore
        // brightness if dimmed, and re-power outputs while locked (or if
        // outputs were left blanked after a locker died). Silent while
        // unlocked and already lit, since `LockIdle` fires after every 2 s
        // pause.
        Ev::Resumed(Timeout::LockIdle) => {
            s.input_active = true;
            if s.blank_at.take().is_some() {
                log::info!("lock.blank: disarmed (input)");
            }
            if s.lock_dim_at.take().is_some() {
                log::info!("lock.dim: disarmed (input)");
            }
            let need_power = s.locker_confirmed || s.blanked;
            let need_brightness = std::mem::take(&mut s.dimmed);
            if need_power {
                s.blanked = false;
            }
            match (need_power, need_brightness) {
                (true, true) => out.push(Effect::PowerBrightness(
                    "idle.lock-idle.resume",
                    Power::On,
                    Light::Restore,
                )),
                (true, false) => out.push(Effect::Power("idle.lock-idle.resume", Power::On)),
                (false, true) => {
                    out.push(Effect::Brightness("idle.lock-idle.resume", Light::Restore))
                }
                (false, false) => {}
            }
        }

        Ev::Idled(Timeout::Suspend) => {
            // Never suspend from an inactive session: our idle timers keep
            // advancing after a VT switch, so an unguarded suspend would sleep
            // the whole machine out from under the user who is actively on
            // another VT.
            if !s.session_active {
                log::info!("idle.suspend: session inactive — skip");
            } else if w.on_ac() {
                log::info!("idle.suspend: on AC — skip");
            } else if w.no_sleep() {
                // No Sleep's inhibitor covers logind's *lid* handling, and
                // this tier is not logind's. Without this the second path
                // wins anyway: shut the lid on battery, and twenty minutes
                // later the machine this switch exists to keep awake
                // suspends itself.
                log::info!("idle.suspend: No Sleep armed — skip");
            } else {
                log::info!("idle.suspend: {}s idle on battery", s.cfg.suspend_after_s);
                out.push(Effect::Suspend);
            }
        }
        Ev::Resumed(Timeout::Suspend) => {}

        Ev::Sleep(true) => {
            log::info!("before-sleep: fire");
            s.sleeping = Some(w.now() + HOLD_MAX);
            s.sleep_release = Some(w.now() + SLEEP_RELEASE_MAX);
            // Hold the inhibitor until the lock is confirmed (LockerUp) and
            // the locker has promised to keep it (LockerHeld). Releasing on a
            // mere spawn is how a suspend freeze once caught the locker
            // mid-startup and slept the machine unlocked. Releasing on a
            // confirmed lock alone did the same when an unlock had just been
            // accepted, or was accepted before the machine froze.
            s.locker_held = false;
            out.push(Effect::HoldUnlock(true));
            if !s.locker_confirmed || s.locker_leaving {
                ensure_locked(s, "sleep", out);
            }
        }
        Ev::Sleep(false) => {
            // logind.rs re-takes the inhibitor itself on resume.
            s.sleeping = None;
            s.sleep_release = None;
            s.locker_held = false;
            out.push(Effect::HoldUnlock(false));
            s.dimmed = false;
            s.blanked = false;
            if s.locker_confirmed {
                s.battery = w.on_battery();
                s.blank_at = blank_deadline(&s.cfg, s.battery, w.now(), Duration::ZERO);
                s.lock_dim_at = lock_dim_deadline(&s.cfg, w.now(), Duration::ZERO);
            }
            out.push(Effect::PowerBrightness(
                "after-resume",
                Power::On,
                Light::Restore,
            ));
            if !s.locker_active {
                // Awake with no lock at all: the one for this sleep could not
                // be had. Late is better than never.
                log::warn!("after-resume: not locked — locking now");
                ensure_locked(s, "sleep", out);
            }
        }

        Ev::LockSignal => {
            log::info!("lock: signal");
            ensure_locked(s, "manual", out);
        }
        Ev::UnlockSignal => {
            log::info!("unlock: signal");
            s.blank_at = None;
            s.lock_dim_at = None;
            s.dimmed = false;
            s.blanked = false;
            out.push(Effect::PowerBrightness("unlock", Power::On, Light::Restore));
        }

        Ev::RecoverLock => {
            // Re-power outputs first: the dead locker may have left them
            // blanked, and the new lock surface needs a lit output to be
            // seen. Then lock with a reason that keeps the UI visible.
            s.dimmed = false;
            s.blanked = false;
            out.push(Effect::PowerBrightness(
                "recover",
                Power::On,
                Light::Restore,
            ));
            ensure_locked(s, RECOVER_REASON, out);
        }
        Ev::LockerUp => {
            s.locker_confirmed = true;
            if s.sleep_release.is_some() && !s.locker_leaving {
                // Suspend path: blank now. The machine is about to sleep and
                // the inhibitor must not wait on a timer. This is the one
                // blank that is not an idle policy.
                log::info!("lock: locker up — blanking outputs (sleep)");
                s.blank_at = None;
                s.lock_dim_at = None;
                s.blanked = true;
                out.push(Effect::Power("lock.blank", Power::Off));
            } else {
                // Every other lock reason, without exception, leaves the
                // screen lit. The lock screen is meant to be seen: it is
                // where face unlock reports what it is doing, and a panel
                // that goes dark a second after locking made that invisible.
                // Dimming and blanking wait for real idle time.
                s.battery = w.on_battery();
                s.blank_at = blank_deadline(&s.cfg, s.battery, w.now(), Duration::ZERO);
                s.lock_dim_at = if s.dimmed || s.blanked {
                    None
                } else {
                    lock_dim_deadline(&s.cfg, w.now(), Duration::ZERO)
                };
                log::info!(
                    "lock: locker up ({}) — screen stays lit, dim {}, blank in {}",
                    s.lock_reason,
                    if s.dimmed {
                        "already dimmed".to_string()
                    } else {
                        format!("in {}", lock_dim_label(&s.cfg))
                    },
                    blank_label(&s.cfg, s.battery)
                );
            }
            // Record the lock in logind so a service restart can recover it
            // (see Ev::RecoverLock).
            out.push(Effect::SetLockedHint(true));
            release_if_safe(s, out);
        }
        Ev::LockerHeld => {
            if s.sleeping.is_some() {
                s.locker_held = true;
                release_if_safe(s, out);
            }
        }
        Ev::LockerUnlocking => {
            if s.locker_active {
                s.locker_leaving = true;
                if s.sleeping.is_some() {
                    ensure_locked(s, "sleep", out);
                }
            }
        }
        Ev::LockerCrashed => {
            // Its replacement is the lock a relock would have started.
            s.locker_leaving = false;
            s.locker_held = false;
            s.relock = None;
        }
        Ev::SessionActive(false) => {
            s.session_active = false;
            // Leaving the seat (fast user switch, bare VT change): lock the
            // abandoned session behind us. Idempotent when the switcher
            // script already sent Lock.
            ensure_locked(s, "switch", out);
        }
        Ev::SessionActive(true) => {
            s.session_active = true;
            if s.locker_active {
                // Returning to a locked session: light the outputs so the
                // lock screen shows instead of a dead panel.
                s.dimmed = false;
                s.blanked = false;
                if s.locker_confirmed {
                    s.battery = w.on_battery();
                    s.blank_at = blank_deadline(&s.cfg, s.battery, w.now(), Duration::ZERO);
                    s.lock_dim_at = lock_dim_deadline(&s.cfg, w.now(), Duration::ZERO);
                }
                out.push(Effect::PowerBrightness(
                    "switch.return",
                    Power::On,
                    Light::Restore,
                ));
            }
        }
        Ev::LockerGone { rc } => {
            s.locker_active = false;
            s.locker_confirmed = false;
            s.locker_leaving = false;
            s.locker_held = false;
            // An unlock on the way into sleep, or before a lock that was
            // asked for since: lock again. Not after a locker that could not
            // lock at all, which would only fail again; the resume retries.
            let relock = s
                .relock
                .take()
                .or(s.sleeping.map(|_| "sleep"))
                .filter(|_| rc == EXIT_UNLOCKED);
            // The lock episode is over, so the lock deadlines go with it.
            // The fire-time gate would refuse anyway, but leaving a live
            // deadline pointing at an unlocked session is the kind of state
            // that survives one refactor and blanks a desktop after the next.
            s.blank_at = None;
            s.lock_dim_at = None;
            if relock.is_none() {
                // Nothing is coming that suspend could wait for.
                release_inhibitor(s, out);
            }
            match rc {
                EXIT_UNLOCKED => {
                    log::info!("lock: clean unlock");
                    s.last_input = Some(w.now());
                    s.dimmed = false;
                    s.blanked = false;
                    out.push(Effect::SetLockedHint(false));
                    out.push(Effect::PowerBrightness("unlock", Power::On, Light::Restore));
                }
                EXIT_UNAVAILABLE => {
                    log::warn!("lock: lock unavailable (rc=2) — another locker or no protocol")
                }
                // The locker has told the desktop. Nothing here can lock in its
                // place, and the next reason to lock asks again.
                EXIT_NO_PAM => log::error!(
                    "lock: NOT LOCKED ({}) — the PAM service is missing",
                    s.lock_reason
                ),
                _ => log::error!("lock: locker never started (rc={rc}) — NOT blanking"),
            }
            // The outputs are lit above for this one too: the compositor
            // confirms a lock only once it is on the screen. It takes the
            // warmed locker, and the next is warmed when it is gone.
            if let Some(reason) = relock {
                log::info!("lock: locking again ({reason})");
                ensure_locked(s, reason, out);
                return;
            }
            // Arm the next one straight away, so the warm-up lands now rather
            // than on whoever locks next. rc=2 included: a lock that could
            // not be acquired says nothing about the next one.
            out.push(Effect::Prewarm);
        }

        Ev::Fatal(msg) => {
            log::error!("idle: fatal: {msg}");
            out.push(Effect::Exit);
        }
        // A cable is a visible event: the user is at the machine, or just
        // came to it. While locked, light the outputs and count the blank
        // again from now (`Resumed(LockIdle)` only fires on input, so
        // nothing else would re-arm it). The lock itself is untouched.
        Ev::PowerSource => {
            s.battery = w.on_battery();
            if s.locker_confirmed && s.session_active {
                log::info!(
                    "lock.blank: power source changed ({}) — lighting outputs",
                    if s.battery { "battery" } else { "AC" }
                );
                s.blanked = false;
                out.push(Effect::Power("power-source", Power::On));
                s.blank_at = blank_deadline(&s.cfg, s.battery, w.now(), Duration::ZERO);
                if !s.dimmed {
                    s.lock_dim_at = lock_dim_deadline(&s.cfg, w.now(), Duration::ZERO);
                }
            }
        }
        // Handled at the top of the next pass, with the clock.
        Ev::SettingsChanged => s.settings_changed = true,
        // The presence queue is drained at the top of the next pass.
        Ev::Wake => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        now: Cell<Instant>,
        battery: bool,
        no_lock: bool,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                now: Cell::new(Instant::now()),
                battery: false,
                no_lock: false,
            }
        }
        fn advance(&self, by: Duration) {
            self.now.set(self.now.get() + by);
        }
    }

    impl World for Fake {
        fn now(&self) -> Instant {
            self.now.get()
        }
        fn on_battery(&self) -> bool {
            self.battery
        }
        fn on_ac(&self) -> bool {
            !self.battery
        }
        fn no_lock(&self) -> bool {
            self.no_lock
        }
        fn no_sleep(&self) -> bool {
            false
        }
        fn idle_inhibited(&self) -> bool {
            false
        }
    }

    /// With the walk-away lock on, which is not the default.
    fn state(w: &Fake) -> State {
        let cfg = Idle {
            walk_away_lock: true,
            ..Idle::default()
        };
        State::new(cfg, cfg, w.now() + Duration::from_secs(60), false)
    }

    fn blanks(effects: &[Effect]) -> bool {
        effects.iter().any(|e| {
            matches!(
                e,
                Effect::Power(_, Power::Off) | Effect::PowerBrightness(_, Power::Off, _)
            )
        })
    }

    /// Run `inputs` through the rules, firing deadlines after each one the
    /// way the loop does, and say whether anything powered the outputs off
    /// while the lock was not confirmed.
    fn blanked_unlocked(s: &mut State, w: &Fake, inputs: Vec<Input>) -> bool {
        let mut bad = false;
        for input in inputs {
            for i in [input, Input::Deadlines] {
                let confirmed_before = s.locker_confirmed;
                let out = step(s, i, w);
                if blanks(&out) && !(confirmed_before || s.locker_confirmed) {
                    bad = true;
                }
            }
        }
        bad
    }

    #[test]
    fn locking_never_blanks_until_the_compositor_confirms() {
        let w = Fake::new();
        let mut s = state(&w);
        let out = step(&mut s, Input::Event(Ev::Idled(Timeout::Lock)), &w);
        assert_eq!(out, [Effect::StartLocker("idle")]);
        // Input stops and the blank tier passes, with no LockerUp: the
        // locker is still starting, or died before the lock was real.
        step(&mut s, Input::Event(Ev::Idled(Timeout::LockIdle)), &w);
        w.advance(Duration::from_secs(3600));
        assert!(!blanks(&step(&mut s, Input::Deadlines, &w)));
    }

    #[test]
    fn a_confirmed_lock_blanks_once_the_tier_passes() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        w.advance(Duration::from_secs(u64::from(s.cfg.blank_after_s)));
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [Effect::Power("lock.blank", Power::Off)]
        );
    }

    #[test]
    fn a_blank_armed_while_locked_dies_with_the_lock() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        step(&mut s, Input::Event(Ev::LockerGone { rc: 0 }), &w);
        w.advance(Duration::from_secs(3600));
        assert!(!blanks(&step(&mut s, Input::Deadlines, &w)));
    }

    #[test]
    fn a_crash_relaunch_does_not_reopen_the_blank_gate() {
        let w = Fake::new();
        let mut s = state(&w);
        // A locker that never confirmed, then gave up.
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerGone { rc: 1 }), &w);
        step(&mut s, Input::Event(Ev::Idled(Timeout::LockIdle)), &w);
        w.advance(Duration::from_secs(3600));
        assert!(!blanks(&step(&mut s, Input::Deadlines, &w)));
    }

    #[test]
    fn no_idle_path_blanks_an_unlocked_session() {
        let w = Fake::new();
        let mut s = state(&w);
        let walk = vec![
            Input::Presence(vec![PresenceEvent::Changed(true)]),
            Input::Event(Ev::Idled(Timeout::Dim)),
            Input::Event(Ev::Idled(Timeout::LockIdle)),
            Input::Presence(vec![PresenceEvent::Changed(false)]),
            Input::Event(Ev::SessionActive(false)),
            Input::Event(Ev::SessionActive(true)),
            Input::Presence(vec![PresenceEvent::Changed(true)]),
            Input::Event(Ev::Idled(Timeout::Lock)),
            Input::Event(Ev::Idled(Timeout::LockIdle)),
            Input::Event(Ev::UnlockSignal),
            Input::Event(Ev::LockerGone { rc: 0 }),
            Input::Event(Ev::Idled(Timeout::LockIdle)),
        ];
        for input in walk {
            w.advance(Duration::from_secs(1000));
            assert!(!blanked_unlocked(&mut s, &w, vec![input]));
        }
    }

    #[test]
    fn the_sleep_path_blanks_on_confirmation_and_releases() {
        let w = Fake::new();
        let mut s = state(&w);
        let out = step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        assert_eq!(
            out,
            [Effect::HoldUnlock(true), Effect::StartLocker("sleep")]
        );
        assert!(!blanks(&step(&mut s, Input::Deadlines, &w)));
        assert!(step(&mut s, Input::Event(Ev::LockerHeld), &w).is_empty());
        let out = step(&mut s, Input::Event(Ev::LockerUp), &w);
        assert_eq!(
            out,
            [
                Effect::Power("lock.blank", Power::Off),
                Effect::SetLockedHint(true),
                Effect::ReleaseSleepInhibitor,
            ]
        );
    }

    #[test]
    fn a_locker_that_misses_the_sleep_deadline_still_lets_the_machine_sleep() {
        // The one blank without a confirmed lock, by design: the machine is
        // going down either way, and the frame left on the panel at resume
        // should be nothing rather than the desktop.
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        w.advance(SLEEP_RELEASE_MAX);
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [
                Effect::Power("before-sleep.timeout", Power::Off),
                Effect::ReleaseSleepInhibitor,
            ]
        );
    }

    #[test]
    fn an_unlock_that_lands_as_the_machine_goes_to_sleep_locks_again_first() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        // The password was accepted and the locker is fading out when the
        // lid closes; then it exits.
        let out = step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        assert!(!out.contains(&Effect::ReleaseSleepInhibitor), "{out:?}");
        let out = step(
            &mut s,
            Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
            &w,
        );
        assert!(!out.contains(&Effect::ReleaseSleepInhibitor), "{out:?}");
        assert!(out.contains(&Effect::StartLocker("sleep")), "{out:?}");
    }

    /// Locked and confirmed.
    fn locked(w: &Fake) -> State {
        let mut s = state(w);
        step(&mut s, Input::Event(Ev::LockSignal), w);
        step(&mut s, Input::Event(Ev::LockerUp), w);
        s
    }

    #[test]
    fn a_sleep_during_an_unlock_waits_for_the_next_lock() {
        let w = Fake::new();
        let mut s = locked(&w);
        assert!(step(&mut s, Input::Event(Ev::LockerUnlocking), &w).is_empty());
        // The next locker warms while this one fades.
        assert_eq!(
            step(&mut s, Input::Event(Ev::Sleep(true)), &w),
            [Effect::HoldUnlock(true), Effect::Prewarm]
        );
        assert_eq!(
            step(
                &mut s,
                Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
                &w
            ),
            [
                Effect::SetLockedHint(false),
                Effect::PowerBrightness("unlock", Power::On, Light::Restore),
                Effect::StartLocker("sleep"),
            ]
        );
        assert!(step(&mut s, Input::Event(Ev::LockerHeld), &w).is_empty());
        assert_eq!(
            step(&mut s, Input::Event(Ev::LockerUp), &w),
            [
                Effect::Power("lock.blank", Power::Off),
                Effect::SetLockedHint(true),
                Effect::ReleaseSleepInhibitor,
            ]
        );
    }

    #[test]
    fn a_confirmed_lock_is_slept_behind_once_it_is_held() {
        let w = Fake::new();
        let mut s = locked(&w);
        assert_eq!(
            step(&mut s, Input::Event(Ev::Sleep(true)), &w),
            [Effect::HoldUnlock(true)]
        );
        assert_eq!(
            step(&mut s, Input::Event(Ev::LockerHeld), &w),
            [Effect::ReleaseSleepInhibitor]
        );
        // Awake: the same lock, and it opens again.
        assert_eq!(
            step(&mut s, Input::Event(Ev::Sleep(false)), &w),
            [
                Effect::HoldUnlock(false),
                Effect::PowerBrightness("after-resume", Power::On, Light::Restore),
            ]
        );
        step(&mut s, Input::Event(Ev::LockerUnlocking), &w);
        let out = step(
            &mut s,
            Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
            &w,
        );
        assert!(!out.contains(&Effect::StartLocker("sleep")), "{out:?}");
    }

    #[test]
    fn an_unlock_that_beats_the_hold_is_locked_again() {
        let w = Fake::new();
        let mut s = locked(&w);
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        assert_eq!(
            step(&mut s, Input::Event(Ev::LockerUnlocking), &w),
            [Effect::Prewarm]
        );
        let out = step(
            &mut s,
            Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
            &w,
        );
        assert!(!out.contains(&Effect::ReleaseSleepInhibitor), "{out:?}");
        assert!(out.contains(&Effect::StartLocker("sleep")), "{out:?}");
    }

    #[test]
    fn a_password_typed_during_the_entrance_is_no_lock_to_sleep_behind() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        step(&mut s, Input::Event(Ev::LockerUnlocking), &w);
        // The compositor confirms the lock, which the locker ends at once.
        assert_eq!(
            step(&mut s, Input::Event(Ev::LockerUp), &w),
            [Effect::SetLockedHint(true)]
        );
        let out = step(
            &mut s,
            Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
            &w,
        );
        assert!(!out.contains(&Effect::ReleaseSleepInhibitor), "{out:?}");
        assert!(out.contains(&Effect::StartLocker("sleep")), "{out:?}");
    }

    #[test]
    fn an_unlock_that_never_finishes_still_lets_the_machine_sleep() {
        let w = Fake::new();
        let mut s = locked(&w);
        step(&mut s, Input::Event(Ev::LockerUnlocking), &w);
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        w.advance(SLEEP_RELEASE_MAX);
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [
                Effect::Power("before-sleep.timeout", Power::Off),
                Effect::ReleaseSleepInhibitor,
            ]
        );
        // It finishes after the resume: the lock is still owed.
        step(&mut s, Input::Event(Ev::Sleep(false)), &w);
        let out = step(
            &mut s,
            Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
            &w,
        );
        assert!(out.contains(&Effect::StartLocker("sleep")), "{out:?}");
    }

    #[test]
    fn a_normal_unlock_starts_no_new_locker() {
        let w = Fake::new();
        let mut s = locked(&w);
        assert!(step(&mut s, Input::Event(Ev::LockerUnlocking), &w).is_empty());
        assert_eq!(
            step(
                &mut s,
                Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
                &w
            ),
            [
                Effect::SetLockedHint(false),
                Effect::PowerBrightness("unlock", Power::On, Light::Restore),
                Effect::Prewarm,
            ]
        );
    }

    #[test]
    fn a_sleep_that_could_not_lock_does_not_spin_and_locks_on_resume() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        assert_eq!(
            step(
                &mut s,
                Input::Event(Ev::LockerGone {
                    rc: EXIT_UNAVAILABLE
                }),
                &w
            ),
            [Effect::ReleaseSleepInhibitor, Effect::Prewarm]
        );
        let out = step(&mut s, Input::Event(Ev::Sleep(false)), &w);
        assert!(out.contains(&Effect::StartLocker("sleep")), "{out:?}");
    }

    #[test]
    fn an_idle_lock_that_is_refused_stays_lit_and_is_asked_for_again() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::Idled(Timeout::Lock)), &w);
        assert_eq!(
            step(&mut s, Input::Event(Ev::LockerGone { rc: EXIT_NO_PAM }), &w),
            [Effect::Prewarm]
        );
        // The screen that says so is not turned off as if it were locked.
        step(&mut s, Input::Event(Ev::Idled(Timeout::LockIdle)), &w);
        w.advance(Duration::from_secs(3600));
        assert!(!blanks(&step(&mut s, Input::Deadlines, &w)));
        // The next idle period tries, and says it, again.
        assert_eq!(
            step(&mut s, Input::Event(Ev::Idled(Timeout::Lock)), &w),
            [Effect::StartLocker("idle")]
        );
    }

    #[test]
    fn a_refused_lock_before_sleep_holds_nothing_up_and_is_tried_on_resume() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        assert_eq!(
            step(&mut s, Input::Event(Ev::LockerGone { rc: EXIT_NO_PAM }), &w),
            [Effect::ReleaseSleepInhibitor, Effect::Prewarm]
        );
        let out = step(&mut s, Input::Event(Ev::Sleep(false)), &w);
        assert!(out.contains(&Effect::StartLocker("sleep")), "{out:?}");
        // Refused again: no loop, and the desktop is there to be told.
        assert_eq!(
            step(&mut s, Input::Event(Ev::LockerGone { rc: EXIT_NO_PAM }), &w),
            [Effect::Prewarm]
        );
    }

    #[test]
    fn a_resume_that_is_never_announced_does_not_lock_the_user_out() {
        let w = Fake::new();
        let mut s = locked(&w);
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        step(&mut s, Input::Event(Ev::LockerHeld), &w);
        w.advance(HOLD_MAX);
        assert!(s.deadline() <= w.now());
        let out = step(&mut s, Input::Deadlines, &w);
        assert!(out.contains(&Effect::HoldUnlock(false)), "{out:?}");
        step(&mut s, Input::Event(Ev::LockerUnlocking), &w);
        let out = step(
            &mut s,
            Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
            &w,
        );
        assert!(!out.contains(&Effect::StartLocker("sleep")), "{out:?}");
    }

    #[test]
    fn a_locker_that_crashes_takes_its_promises_with_it() {
        let w = Fake::new();
        let mut s = locked(&w);
        step(&mut s, Input::Event(Ev::LockerUnlocking), &w);
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        assert!(step(&mut s, Input::Event(Ev::LockerCrashed), &w).is_empty());
        // The replacement confirms, but has promised nothing yet.
        let out = step(&mut s, Input::Event(Ev::LockerUp), &w);
        assert!(!out.contains(&Effect::ReleaseSleepInhibitor), "{out:?}");
        assert_eq!(
            step(&mut s, Input::Event(Ev::LockerHeld), &w),
            [Effect::ReleaseSleepInhibitor]
        );
    }

    #[test]
    fn a_locker_that_unlocks_while_the_sleep_waits_for_it_is_replaced() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        // Still starting: the sleep waits for this lock.
        step(&mut s, Input::Event(Ev::Sleep(true)), &w);
        let out = step(
            &mut s,
            Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
            &w,
        );
        assert!(!out.contains(&Effect::ReleaseSleepInhibitor), "{out:?}");
        assert!(out.contains(&Effect::StartLocker("sleep")), "{out:?}");
    }

    #[test]
    fn a_second_trigger_while_locking_starts_no_second_locker() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        assert!(step(&mut s, Input::Event(Ev::Idled(Timeout::Lock)), &w).is_empty());
        assert!(step(&mut s, Input::Event(Ev::SessionActive(false)), &w).is_empty());
    }

    #[test]
    fn sitting_still_in_view_does_not_lock() {
        let w = Fake::new();
        let mut s = state(&w);
        step(
            &mut s,
            Input::Presence(vec![PresenceEvent::Changed(true)]),
            &w,
        );
        assert!(step(&mut s, Input::Event(Ev::Idled(Timeout::Lock)), &w).is_empty());
    }

    /// The sensor must not hold the timer off when nothing locks on leaving:
    /// the computer would stay open.
    #[test]
    fn without_the_walk_away_lock_the_timer_locks_whatever_the_sensor_sees() {
        let w = Fake::new();
        let cfg = Idle::default();
        let mut s = State::new(cfg, cfg, w.now() + Duration::from_secs(60), false);
        sensor(&mut s, &w, true);
        assert_eq!(
            step(&mut s, Input::Event(Ev::Idled(Timeout::Lock)), &w),
            [Effect::StartLocker("idle")]
        );
    }

    fn sensor(s: &mut State, w: &Fake, present: bool) -> Vec<Effect> {
        step(s, Input::Presence(vec![PresenceEvent::Changed(present)]), w)
    }

    /// Let `by` pass, then fire what is due.
    fn wait(s: &mut State, w: &Fake, by: Duration) -> Vec<Effect> {
        w.advance(by);
        step(s, Input::Deadlines, w)
    }

    const LOCKS: [Effect; 1] = [Effect::StartLocker("presence")];

    #[test]
    fn walking_away_locks_once_the_sensor_holds_to_it() {
        let w = Fake::new();
        let mut s = state(&w);
        sensor(&mut s, &w, true);
        assert!(sensor(&mut s, &w, false).is_empty());
        assert_eq!(s.deadline(), w.now() + AWAY_HOLD);
        assert_eq!(wait(&mut s, &w, AWAY_HOLD), LOCKS);
        assert!(s.away_since.is_none());
    }

    #[test]
    fn a_moment_of_gone_locks_nothing() {
        let w = Fake::new();
        let mut s = state(&w);
        sensor(&mut s, &w, true);
        sensor(&mut s, &w, false);
        assert!(wait(&mut s, &w, Duration::from_secs(2)).is_empty());
        sensor(&mut s, &w, true);
        assert!(wait(&mut s, &w, Duration::from_secs(60)).is_empty());
    }

    /// 2026-12-23 23:16: unlocked, and locked again five seconds later.
    #[test]
    fn a_gone_right_after_an_unlock_waits_for_the_user_to_be_still() {
        let w = Fake::new();
        let mut s = locked(&w);
        sensor(&mut s, &w, true);
        step(&mut s, Input::Event(Ev::LockerGone { rc: 0 }), &w);
        w.advance(Duration::from_secs(4));
        assert!(sensor(&mut s, &w, false).is_empty());
        assert!(wait(&mut s, &w, Duration::from_secs(5)).is_empty());
        // Nobody touched it: this one did leave.
        assert_eq!(wait(&mut s, &w, Duration::from_secs(1)), LOCKS);
    }

    #[test]
    fn a_gone_does_not_lock_someone_who_is_typing() {
        let w = Fake::new();
        let mut s = state(&w);
        sensor(&mut s, &w, true);
        step(&mut s, Input::Event(Ev::Resumed(Timeout::LockIdle)), &w);
        sensor(&mut s, &w, false);
        assert!(wait(&mut s, &w, Duration::from_secs(60)).is_empty());
        // The typing stops, and the sensor still sees nobody.
        w.advance(LOCK_IDLE);
        step(&mut s, Input::Event(Ev::Idled(Timeout::LockIdle)), &w);
        let left = AWAY_QUIET - LOCK_IDLE;
        assert_eq!(s.away_lock_at(), Some(w.now() + left));
        assert_eq!(wait(&mut s, &w, left), LOCKS);
    }

    #[test]
    fn a_gone_from_before_the_unlock_is_not_acted_on_after_it() {
        let w = Fake::new();
        let mut s = locked(&w);
        sensor(&mut s, &w, true);
        sensor(&mut s, &w, false);
        step(&mut s, Input::Event(Ev::LockerGone { rc: 0 }), &w);
        assert!(wait(&mut s, &w, Duration::from_secs(60)).is_empty());
    }

    #[test]
    fn no_lock_set_while_a_departure_waits_is_obeyed() {
        let mut w = Fake::new();
        let mut s = state(&w);
        sensor(&mut s, &w, true);
        sensor(&mut s, &w, false);
        w.no_lock = true;
        assert!(wait(&mut s, &w, AWAY_HOLD).is_empty());
        w.no_lock = false;
        assert!(wait(&mut s, &w, Duration::from_secs(60)).is_empty());
    }

    #[test]
    fn a_lost_sensor_locks_nothing_but_gives_the_idle_lock_back() {
        let w = Fake::new();
        let mut s = state(&w);
        step(
            &mut s,
            Input::Presence(vec![PresenceEvent::Changed(true)]),
            &w,
        );
        assert!(step(&mut s, Input::Presence(vec![PresenceEvent::Gone]), &w).is_empty());
        assert!(!step(&mut s, Input::Event(Ev::Idled(Timeout::Lock)), &w).is_empty());
    }

    #[test]
    fn a_window_that_shortens_the_tier_shortens_a_running_countdown() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        let armed = s.blank_at.expect("armed on LockerUp");
        let shorter = Idle {
            blank_after_s: 60,
            ..s.saved
        };
        let out = step(
            &mut s,
            Input::Settings {
                reload: Some(shorter),
                minute: 0,
                next_check: None,
            },
            &w,
        );
        assert_eq!(out, [Effect::Retime(shorter)]);
        assert!(s.blank_at.expect("still armed") < armed);
    }

    #[test]
    fn a_confirmed_lock_dims_after_lock_dim_after_s_then_blanks() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        let dim_at = s.lock_dim_at.expect("lock_dim armed on LockerUp");
        assert!(s.deadline() <= dim_at);

        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s) - 1));
        assert!(step(&mut s, Input::Deadlines, &w).is_empty());

        w.advance(Duration::from_secs(1));
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [Effect::Brightness("lock.dim", Light::Dim(s.cfg.dim_level))]
        );
        assert!(s.dimmed);
        assert!(s.lock_dim_at.is_none());

        // Advancing to blank_after_s powers outputs off without dimming again.
        let rest = s.cfg.blank_after_s - s.cfg.lock_dim_after_s;
        w.advance(Duration::from_secs(u64::from(rest)));
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [Effect::Power("lock.blank", Power::Off)]
        );
        assert!(s.blanked);
    }

    #[test]
    fn input_while_locked_restores_brightness_and_does_not_double_count_lock_idle() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)));
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [Effect::Brightness("lock.dim", Light::Dim(s.cfg.dim_level))]
        );

        // Input wakes and restores the brightness, disarming both timers.
        assert_eq!(
            step(&mut s, Input::Event(Ev::Resumed(Timeout::LockIdle)), &w),
            [Effect::PowerBrightness(
                "idle.lock-idle.resume",
                Power::On,
                Light::Restore
            )]
        );
        assert!(!s.dimmed);
        assert!(s.lock_dim_at.is_none());
        assert!(s.blank_at.is_none());

        // Input stops: LOCK_IDLE elapses before Idled(LockIdle) arrives.
        w.advance(LOCK_IDLE);
        step(&mut s, Input::Event(Ev::Idled(Timeout::LockIdle)), &w);

        // Remaining time is lock_dim_after_s - LOCK_IDLE (not full lock_dim_after_s).
        let remaining = Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)) - LOCK_IDLE;
        w.advance(remaining - Duration::from_secs(1));
        assert!(step(&mut s, Input::Deadlines, &w).is_empty());

        w.advance(Duration::from_secs(1));
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [Effect::Brightness("lock.dim", Light::Dim(s.cfg.dim_level))]
        );
    }

    #[test]
    fn already_dimmed_from_unlocked_idle_does_not_redim_on_lock() {
        let w = Fake::new();
        let mut s = state(&w);
        assert_eq!(
            step(&mut s, Input::Event(Ev::Idled(Timeout::Dim)), &w),
            [Effect::Brightness("idle.dim", Light::Dim(s.cfg.dim_level))]
        );
        step(&mut s, Input::Event(Ev::Idled(Timeout::Lock)), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        assert!(s.lock_dim_at.is_none());

        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)));
        assert!(step(&mut s, Input::Deadlines, &w).is_empty());

        // Resuming restores brightness once even if both LockIdle and Dim fire.
        assert_eq!(
            step(&mut s, Input::Event(Ev::Resumed(Timeout::LockIdle)), &w),
            [Effect::PowerBrightness(
                "idle.lock-idle.resume",
                Power::On,
                Light::Restore
            )]
        );
        assert!(step(&mut s, Input::Event(Ev::Resumed(Timeout::Dim)), &w).is_empty());
    }

    #[test]
    fn lock_dim_disarms_on_unlock_and_locker_gone() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        assert!(s.lock_dim_at.is_some());
        step(
            &mut s,
            Input::Event(Ev::LockerGone { rc: EXIT_UNLOCKED }),
            &w,
        );
        assert!(s.lock_dim_at.is_none());
        assert!(!s.dimmed);
        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)));
        assert!(step(&mut s, Input::Deadlines, &w).is_empty());

        // UnlockSignal also clears lock_dim_at and dimmed.
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)));
        step(&mut s, Input::Deadlines, &w);
        assert!(s.dimmed);
        step(&mut s, Input::Event(Ev::UnlockSignal), &w);
        assert!(s.lock_dim_at.is_none());
        assert!(!s.dimmed);
    }

    #[test]
    fn lock_dim_still_protects_a_manually_locked_session_under_no_lock() {
        let mut w = Fake::new();
        w.no_lock = true;
        let mut s = state(&w);
        // Unlocked dim is suppressed by No Lock.
        assert!(step(&mut s, Input::Event(Ev::Idled(Timeout::Dim)), &w).is_empty());
        // Manual lock still dims after lock_dim_after_s.
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)));
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [Effect::Brightness("lock.dim", Light::Dim(s.cfg.dim_level))]
        );
    }

    #[test]
    fn lock_dim_respects_never_inactive_session_and_blanked_state() {
        // 0 = never.
        let w = Fake::new();
        let never = Idle {
            lock_dim_after_s: 0,
            ..Idle::default()
        };
        let mut s = State::new(never, never, w.now() + Duration::from_secs(60), false);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        assert!(s.lock_dim_at.is_none());

        // Inactive session skips lock.dim; returning restores brightness and re-arms.
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::SessionActive(false)), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)));
        assert!(step(&mut s, Input::Deadlines, &w).is_empty());
        assert!(!s.dimmed);

        assert_eq!(
            step(&mut s, Input::Event(Ev::SessionActive(true)), &w),
            [Effect::PowerBrightness(
                "switch.return",
                Power::On,
                Light::Restore
            )]
        );
        assert!(s.lock_dim_at.is_some());
        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)));
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [Effect::Brightness("lock.dim", Light::Dim(s.cfg.dim_level))]
        );

        // Blank shorter than lock_dim blanks and disarms lock_dim without dimming.
        let short_blank = Idle {
            blank_after_s: 15,
            lock_dim_after_s: 60,
            ..Idle::default()
        };
        let mut s = State::new(
            short_blank,
            short_blank,
            w.now() + Duration::from_secs(60),
            false,
        );
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        w.advance(Duration::from_secs(15));
        assert_eq!(
            step(&mut s, Input::Deadlines, &w),
            [Effect::Power("lock.blank", Power::Off)]
        );
        assert!(s.lock_dim_at.is_none());
        w.advance(Duration::from_secs(60));
        assert!(step(&mut s, Input::Deadlines, &w).is_empty());
    }

    #[test]
    fn presence_back_keeps_dimmed_state_and_arms_lock_dim_when_not_dimmed() {
        let w = Fake::new();
        let mut s = state(&w);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        // Dim, then blank.
        w.advance(Duration::from_secs(u64::from(s.cfg.lock_dim_after_s)));
        step(&mut s, Input::Deadlines, &w);
        w.advance(Duration::from_secs(u64::from(s.cfg.blank_after_s)));
        step(&mut s, Input::Deadlines, &w);
        assert!(s.dimmed && s.blanked);

        // Walking past powers on outputs only (brightness stays dimmed).
        assert_eq!(
            step(
                &mut s,
                Input::Presence(vec![PresenceEvent::Changed(true)]),
                &w
            ),
            [Effect::Power("presence.back", Power::On)]
        );
        assert!(s.dimmed && !s.blanked);
        assert!(s.lock_dim_at.is_none());

        // If blanked while NOT dimmed (e.g. blank < lock_dim), presence back arms lock_dim.
        let short_blank = Idle {
            blank_after_s: 15,
            lock_dim_after_s: 30,
            ..Idle::default()
        };
        let mut s = State::new(
            short_blank,
            short_blank,
            w.now() + Duration::from_secs(60),
            false,
        );
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        w.advance(Duration::from_secs(15));
        step(&mut s, Input::Deadlines, &w);
        assert!(!s.dimmed && s.blanked);
        step(
            &mut s,
            Input::Presence(vec![PresenceEvent::Changed(true)]),
            &w,
        );
        assert!(s.lock_dim_at.is_some());
    }

    #[test]
    fn settings_reload_shortens_or_disarms_active_lock_dim() {
        let w = Fake::new();
        let initial = Idle {
            lock_dim_after_s: 120,
            ..Idle::default()
        };
        let mut s = State::new(initial, initial, w.now() + Duration::from_secs(60), false);
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        let armed = s.lock_dim_at.expect("armed on LockerUp");

        let shorter = Idle {
            lock_dim_after_s: 15,
            ..s.saved
        };
        step(
            &mut s,
            Input::Settings {
                reload: Some(shorter),
                minute: 0,
                next_check: None,
            },
            &w,
        );
        assert!(s.lock_dim_at.expect("still armed") < armed);

        let never = Idle {
            lock_dim_after_s: 0,
            ..s.saved
        };
        step(
            &mut s,
            Input::Settings {
                reload: Some(never),
                minute: 0,
                next_check: None,
            },
            &w,
        );
        assert!(s.lock_dim_at.is_none());
    }

    #[test]
    fn power_source_and_unlocked_lock_idle_behave_cleanly() {
        let w = Fake::new();
        let mut s = state(&w);
        // Unlocked LockIdle resume does not spam Power::On.
        assert!(step(&mut s, Input::Event(Ev::Idled(Timeout::LockIdle)), &w).is_empty());
        assert!(step(&mut s, Input::Event(Ev::Resumed(Timeout::LockIdle)), &w).is_empty());

        // PowerSource while locked & not dimmed re-arms lock_dim_at from now.
        step(&mut s, Input::Event(Ev::LockSignal), &w);
        step(&mut s, Input::Event(Ev::LockerUp), &w);
        let first = s.lock_dim_at.expect("armed");
        w.advance(Duration::from_secs(10));
        assert_eq!(
            step(&mut s, Input::Event(Ev::PowerSource), &w),
            [Effect::Power("power-source", Power::On)]
        );
        assert!(s.lock_dim_at.expect("re-armed") > first);
    }
}
