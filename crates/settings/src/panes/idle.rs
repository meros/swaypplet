//! The Idle & Lock tab: the idle manager's timers, what locks and unlocks,
//! and what `sudo` and `pkexec` may ask for.
//!
//! The manager is another process (`posture idle`, `idle/mod.rs`) with no
//! channel to this one, so an edit here is a file write and nothing else;
//! the manager watches the file's mtime and re-arms within about a second.
//! That is slow for a slider and fine for a dropdown, which is one reason
//! the timers are dropdowns. The other is that a duration is a choice
//! between a few sensible rungs, and a rail from 0 to an hour puts most of
//! its length on values nobody wants.
//!
//! The night window is the same three dropdowns a second time, over the same
//! ladders, plus the two clock times that bound it. It is one group rather
//! than a per-timer "and at night" column because the window is one decision:
//! either the evening has its own timers or it does not, and the switch says
//! which. The rows below the switch go insensitive when it is off, so the
//! values stay visible and stay saved.

use std::rc::Rc;

use gtk4::prelude::*;

use posture_host::Host;
use posture_model::{
    store,
    store::{Elevate, Idle},
};
use posture_settings_kit::{
    form,
    form::{Durations, dropdown_row, scale_row, section_box, switch_row, time_row},
};

/// The rungs each dropdown offers. The saved value is added if it is not
/// one of them (`form::Durations`).
const DIM_LADDER: &[u32] = &[0, 30, 60, 120, 180, 240, 300, 600, 900];
const LOCK_LADDER: &[u32] = &[0, 60, 120, 300, 600, 900, 1800, 3600];
const LOCK_DIM_LADDER: &[u32] = &[0, 15, 30, 60, 120, 300];
const BLANK_LADDER: &[u32] = &[0, 60, 120, 300, 600, 900, 1800, 3600];
const SUSPEND_LADDER: &[u32] = &[0, 600, 900, 1200, 1800, 2700, 3600, 5400];

/// One timer's dropdown: which field it edits and the rungs it offers.
struct Timer {
    label: &'static str,
    hint: &'static str,
    ladder: &'static [u32],
    get: fn(&Idle) -> u32,
    set: fn(&mut Idle, u32),
}

const TIMERS: [Timer; 6] = [
    Timer {
        label: "Dim after",
        hint: "Fade the backlight after this much idle time. Any input restores it.",
        ladder: DIM_LADDER,
        get: |i| i.dim_after_s,
        set: |i, v| i.dim_after_s = v,
    },
    Timer {
        label: "Lock after",
        hint: "Lock after this long without input. Held off while the presence sensor sees you; No Lock stops it.",
        ladder: LOCK_LADDER,
        get: |i| i.lock_after_s,
        set: |i, v| i.lock_after_s = v,
    },
    Timer {
        label: "Dim while locked",
        hint: "Fade the backlight after this long without input on the lock screen. Keeps the screen on for face unlock; any input restores it.",
        ladder: LOCK_DIM_LADDER,
        get: |i| i.lock_dim_after_s,
        set: |i, v| i.lock_dim_after_s = v,
    },
    Timer {
        label: "Screen off after",
        hint: "Locking leaves the screen lit; the screens go off after this long on the lock screen.",
        ladder: BLANK_LADDER,
        get: |i| i.blank_after_s,
        set: |i, v| i.blank_after_s = v,
    },
    Timer {
        label: "Screen off on battery",
        hint: "On battery only, counted on the lock screen. It can only make the screens go off sooner, never later. Never leaves Screen off after in charge.",
        ladder: BLANK_LADDER,
        get: |i| i.battery_blank_after_s,
        set: |i, v| i.battery_blank_after_s = v,
    },
    Timer {
        label: "Suspend after",
        hint: "On battery only: never while plugged in, never with No Sleep on, never for a session that is not in front of the screen.",
        ladder: SUSPEND_LADDER,
        get: |i| i.suspend_after_s,
        set: |i, v| i.suspend_after_s = v,
    },
];

/// The three tiers the night window replaces, over the same ladders as
/// their daytime counterparts so both halves of a decision read alike.
/// Suspend is absent on purpose: it is battery-only, and a shorter night
/// suspend would stop an overnight job (`Idle::resolve`).
const NIGHT_TIMERS: [Timer; 3] = [
    Timer {
        label: "Dim after",
        hint: "How long idle before the screen dims, in the night window.",
        ladder: DIM_LADDER,
        get: |i| i.night_dim_after_s,
        set: |i, v| i.night_dim_after_s = v,
    },
    Timer {
        label: "Lock after",
        hint: "How long idle before the session locks, in the night window. If you have already been idle longer than this when the window opens, it locks at once.",
        ladder: LOCK_LADDER,
        get: |i| i.night_lock_after_s,
        set: |i, v| i.night_lock_after_s = v,
    },
    Timer {
        label: "Screen off after",
        hint: "How long the lock screen stays lit in the night window before the screens go off. A countdown already running is shortened to this, never extended.",
        ladder: BLANK_LADDER,
        get: |i| i.night_blank_after_s,
        set: |i, v| i.night_blank_after_s = v,
    },
];

/// The status line at the system default, so it says what the default is
/// rather than that there is one.
fn describe(idle: &Idle) -> String {
    let mut text = format!(
        "System default: dim {} at {}%, lock {}, dim {} into the lock, screen off {} ({} on battery), suspend {} on battery",
        form::duration_label(idle.dim_after_s).to_lowercase(),
        idle.dim_level,
        form::duration_label(idle.lock_after_s).to_lowercase(),
        form::duration_label(idle.lock_dim_after_s).to_lowercase(),
        form::duration_label(idle.blank_after_s).to_lowercase(),
        form::duration_label(idle.blank_after_on(true)).to_lowercase(),
        form::duration_label(idle.suspend_after_s).to_lowercase(),
    );
    if idle.night {
        text.push_str(&format!(
            "; {:02}:{:02}–{:02}:{:02} dim {}, lock {}, screen off {}",
            idle.night_from_h,
            idle.night_from_m,
            idle.night_to_h,
            idle.night_to_m,
            form::duration_label(idle.night_dim_after_s).to_lowercase(),
            form::duration_label(idle.night_lock_after_s).to_lowercase(),
            form::duration_label(idle.night_blank_after_s).to_lowercase(),
        ));
    }
    text
}

/// One clock bound of the night window: its two dropdowns and the minute
/// rungs the second was built from.
struct Clock {
    hour: gtk4::DropDown,
    minute: gtk4::DropDown,
    rungs: Vec<u8>,
}

/// The short line under a row whose name does not say enough
/// (`form::subtitle`).
fn subtitle_for(label: &str) -> Option<&'static str> {
    Some(match label {
        "Dim while locked" => "Fades the lock screen before blanking",
        "Screen off after" => "Counted while the lock screen is up",
        "Screen off on battery" => "A shorter wait on battery",
        "Suspend after" => "On battery only",
        "Lock when I walk away" => "Uses the presence sensor",
        "Face for administrator access" => "The camera can answer admin prompts",
        "Card for terminal sudo" => "A password card for sudo, too",
        "Pill under the lens" => "Says what the camera sees",
        "Typing ends the face check" => "A key press stops the camera",
        _ => return None,
    })
}

/// Whether `host` has what the row `label` sets. A row that could do nothing
/// is not shown; its key stays in the settings file.
fn on_host(label: &str, host: Host) -> bool {
    match label {
        "Lock when I walk away" => host.presence,
        "Face unlock"
        | "Face for administrator access"
        | "Pill under the lens"
        | "Typing ends the face check" => host.face,
        "Card for terminal sudo" => host.sudo_card,
        _ => true,
    }
}

struct State {
    /// One per [`TIMERS`] entry, in order, with the rungs its dropdown was
    /// built from.
    dropdowns: Vec<(gtk4::DropDown, Durations)>,
    /// The same, one per [`NIGHT_TIMERS`] entry.
    night_dropdowns: Vec<(gtk4::DropDown, Durations)>,
    night: gtk4::Switch,
    /// Everything the switch governs, so one `set_sensitive` covers it.
    night_body: gtk4::Box,
    opens: Clock,
    closes: Clock,
    dim_level: gtk4::Scale,
    /// The [`LOCK`] entries that the host has ([`on_host`]). A switch that is
    /// not on the page must not be kept: its handler holds this state, and
    /// only what is in the tree is cut loose when settings close.
    lock: Vec<(&'static LockSwitch, gtk4::Switch)>,
    /// The [`ELEVATE`] entries that the host has.
    elevate: Vec<(&'static Toggle, gtk4::Switch)>,
    status: gtk4::Label,
    guard: form::Sync,
}

/// One switch on the Lock group: which field it edits.
struct LockSwitch {
    label: &'static str,
    hint: &'static str,
    get: fn(&Idle) -> bool,
    set: fn(&mut Idle, bool),
}

static LOCK: [LockSwitch; 2] = [
    LockSwitch {
        label: "Lock when I walk away",
        hint: "Lock a few seconds after the presence sensor sees you leave. Off, walking away is no different from sitting still.",
        get: |i| i.walk_away_lock,
        set: |i, v| i.walk_away_lock = v,
    },
    LockSwitch {
        label: "Face unlock",
        hint: "Try the camera while the lock screen is up. Takes effect from the next lock.",
        get: |i| i.face_unlock,
        set: |i, v| i.face_unlock = v,
    },
];

/// One switch on the Administrator access group: which field it edits.
struct Toggle {
    label: &'static str,
    hint: &'static str,
    get: fn(&Elevate) -> bool,
    set: fn(&mut Elevate, bool),
}

static ELEVATE: [Toggle; 4] = [
    Toggle {
        label: "Face for administrator access",
        hint: "Let the camera answer when administrator rights are asked for. Off, the fingerprint and the password remain; nothing here makes it easier than the password.",
        get: |e| e.face,
        set: |e, v| e.face = v,
    },
    Toggle {
        label: "Card for terminal sudo",
        hint: "When sudo asks in a terminal, show the same card apps get: type the password there or in the terminal. Off, the terminal keeps the prompt and the camera is not used for it.",
        get: |e| e.terminal_card,
        set: |e, v| e.terminal_card = v,
    },
    Toggle {
        label: "Pill under the lens",
        hint: "While the camera runs, a pill by the lens says what it sees. Off, the card's caption reports instead.",
        get: |e| e.cue,
        set: |e, v| e.cue = v,
    },
    Toggle {
        label: "Typing ends the face check",
        hint: "The first keystroke in the password field stops the camera. Off, it runs out its window alongside the typing.",
        get: |e| e.typing_abandons_face,
        set: |e, v| e.typing_abandons_face = v,
    },
];

impl State {
    fn edit(&self, f: impl FnOnce(&mut Idle)) {
        self.guard.edit(f, || self.sync());
    }

    fn edit_elevate(&self, f: impl FnOnce(&mut Elevate)) {
        self.guard.edit(f, || self.sync());
    }

    fn sync(&self) {
        self.guard.writing(|| self.draw());
    }

    fn draw(&self) {
        let settings = store::current();
        let idle = settings.idle();
        for (timer, (dropdown, durations)) in TIMERS.iter().zip(&self.dropdowns) {
            let value = (timer.get)(&idle);
            // A value outside the rungs this dropdown was built with (the
            // file changed under us) has nowhere to go; the nearest rung is
            // wrong, so leave the selection where it was and log.
            match durations.index_of(value) {
                Some(i) => dropdown.set_selected(i as u32),
                None => log::warn!("idle settings: {} = {value}s is not a rung", timer.label),
            }
        }
        for (timer, (dropdown, durations)) in NIGHT_TIMERS.iter().zip(&self.night_dropdowns) {
            let value = (timer.get)(&idle);
            match durations.index_of(value) {
                Some(i) => dropdown.set_selected(i as u32),
                None => log::warn!(
                    "idle settings: night {} = {value}s is not a rung",
                    timer.label
                ),
            }
        }
        self.night.set_active(idle.night);
        self.night_body.set_sensitive(idle.night);
        for (clock, (hour, minute)) in [&self.opens, &self.closes].into_iter().zip([
            (idle.night_from_h, idle.night_from_m),
            (idle.night_to_h, idle.night_to_m),
        ]) {
            clock.hour.set_selected(u32::from(hour.min(23)));
            match clock.rungs.iter().position(|m| *m == minute) {
                Some(i) => clock.minute.set_selected(i as u32),
                None => log::warn!("idle settings: night window minute {minute} is not a rung"),
            }
        }
        self.dim_level.set_value(f64::from(idle.dim_level));
        for (row, switch) in &self.lock {
            switch.set_active((row.get)(&idle));
        }
        let elevate = settings.elevate();
        for (toggle, switch) in &self.elevate {
            switch.set_active((toggle.get)(&elevate));
        }
        form::set_source(
            &self.status,
            settings.idle.is_some() || settings.elevate.is_some(),
            &describe(&idle),
        );
    }
}

pub struct IdlePane {
    root: gtk4::Box,
    state: Rc<State>,
}

impl IdlePane {
    pub fn new() -> Self {
        Self::on(Host::here())
    }

    fn on(host: Host) -> Self {
        let root = form::pane();

        let group = section_box(
            "Idle timers",
            "Counted from the last time you touched the keyboard or the mouse. A playing video and No Lock hold them off. Closing the lid and the Lock key are not timers and are not set here.",
        );

        let idle = store::current().idle();
        let mut dropdowns = Vec::new();
        for timer in &TIMERS {
            let durations = Durations::new(timer.ladder, (timer.get)(&idle));
            let labels = durations.labels();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let (row, dropdown) = dropdown_row(timer.label, timer.hint, &labels);
            if let Some(line) = subtitle_for(timer.label) {
                form::subtitle(&row, line);
            }
            group.append(&row);
            dropdowns.push((dropdown, durations));
        }

        let (dim_row, dim_level) = scale_row(
            "Dim to",
            "The brightness the screen fades to when it dims.",
            (5.0, 80.0, 5.0),
            |v| format!("{v:.0}%"),
        );
        form::subtitle(&dim_row, "How dark the screen dims");
        group.append(&dim_row);

        // The night window. The switch is the first row and the rest hangs
        // off `night_body`, so turning it off greys the values instead of
        // hiding them: what the window would do stays readable, and stays in
        // the file, while it is not doing it.
        let night_group = section_box(
            "Night window",
            "Shorter timers for the hours you choose here, such as the night. Outside them the timers above hold. Suspend has no night timer.",
        );
        let (night_row, night) = switch_row(
            "Use a night window",
            "Off, the timers above hold all day and the rows below are not used.",
            idle.night,
        );
        night_group.append(&night_row);

        let night_body = posture_ui::ui::vbox(1);
        let (opens_row, opens_h, opens_m, opens_rungs) = time_row(
            "From",
            "When the night timers start, local time. An end at or before the start runs past midnight, so 21:00 to 07:00 is the evening and the night.",
            idle.night_from_m,
        );
        form::dependent(&[&opens_row]);
        night_body.append(&opens_row);
        let (closes_row, closes_h, closes_m, closes_rungs) = time_row(
            "Until",
            "When the day timers are back, local time.",
            idle.night_to_m,
        );
        form::dependent(&[&closes_row]);
        night_body.append(&closes_row);

        let mut night_dropdowns = Vec::new();
        for timer in &NIGHT_TIMERS {
            let durations = Durations::new(timer.ladder, (timer.get)(&idle));
            let labels = durations.labels();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let (row, dropdown) = dropdown_row(timer.label, timer.hint, &labels);
            form::dependent(&[&row]);
            night_body.append(&row);
            night_dropdowns.push((dropdown, durations));
        }
        night_group.append(&night_body);

        let lock = section_box(
            "Lock",
            "What locks besides the timer, and what unlocks. The password and the fingerprint always work.",
        );
        let mut lock_switches = Vec::new();
        for entry in LOCK.iter().filter(|t| on_host(t.label, host)) {
            let (row, switch) = switch_row(entry.label, entry.hint, (entry.get)(&idle));
            if let Some(line) = subtitle_for(entry.label) {
                form::subtitle(&row, line);
            }
            lock.append(&row);
            lock_switches.push((entry, switch));
        }

        // Administrator access. Read by the polkit agent, which draws the
        // card for both `sudo` and `pkexec` and tells pam_race whether the
        // camera may be asked; every switch removes a way in or a surface.
        let admin = section_box(
            "Administrator access",
            "What a request for administrator rights (sudo, or an app asking) may use besides the password. The password always works.",
        );
        let elevate_now = store::current().elevate();
        let mut elevate = Vec::new();
        for toggle in ELEVATE.iter().filter(|t| on_host(t.label, host)) {
            let (row, switch) = switch_row(toggle.label, toggle.hint, (toggle.get)(&elevate_now));
            if let Some(line) = subtitle_for(toggle.label) {
                form::subtitle(&row, line);
            }
            admin.append(&row);
            elevate.push((toggle, switch));
        }

        let reset = form::ResetButtons::new(
            "Put the system's timers and access switches back and drop both sections from the settings file.",
        );
        let (footer, status) = form::reset_footer(
            &reset,
            "The timers as the `idle` attrset of theme/settings.nix, for promoting a keeper into the Nix side by hand.",
            &["idle"],
        );

        let state = Rc::new(State {
            dropdowns,
            night_dropdowns,
            night: night.clone(),
            night_body,
            opens: Clock {
                hour: opens_h.clone(),
                minute: opens_m.clone(),
                rungs: opens_rungs,
            },
            closes: Clock {
                hour: closes_h.clone(),
                minute: closes_m.clone(),
                rungs: closes_rungs,
            },
            dim_level: dim_level.clone(),
            lock: lock_switches,
            elevate,
            status,
            guard: form::Sync::default(),
        });

        for (toggle, switch) in &state.elevate {
            let (toggle, state) = (*toggle, state.clone());
            switch.connect_active_notify(move |s| {
                let on = s.is_active();
                state.edit_elevate(|e| (toggle.set)(e, on));
            });
        }

        for (index, (dropdown, _)) in state.dropdowns.iter().enumerate() {
            let state = state.clone();
            dropdown.connect_selected_notify(move |d| {
                let (_, durations) = &state.dropdowns[index];
                let Some(secs) = durations.at(d.selected() as usize) else {
                    return;
                };
                state.edit(|idle| (TIMERS[index].set)(idle, secs));
            });
        }
        for (index, (dropdown, _)) in state.night_dropdowns.iter().enumerate() {
            let state = state.clone();
            dropdown.connect_selected_notify(move |d| {
                let (_, durations) = &state.night_dropdowns[index];
                let Some(secs) = durations.at(d.selected() as usize) else {
                    return;
                };
                state.edit(|idle| (NIGHT_TIMERS[index].set)(idle, secs));
            });
        }
        {
            let state = state.clone();
            night.connect_active_notify(move |s| {
                let on = s.is_active();
                state.edit(|idle| idle.night = on);
            });
        }
        // The four clock dropdowns, each writing one field. The hour is its
        // own index; the minute goes through the rungs its dropdown was built
        // from, which may carry a hand-typed value.
        for (hour, set) in [
            (
                &opens_h,
                (|i: &mut Idle, v: u8| i.night_from_h = v) as fn(&mut Idle, u8),
            ),
            (&closes_h, |i: &mut Idle, v: u8| i.night_to_h = v),
        ] {
            let state = state.clone();
            hour.connect_selected_notify(move |d| {
                let h = d.selected().min(23) as u8;
                state.edit(|idle| set(idle, h));
            });
        }
        for (which, set) in [
            (
                true,
                (|i: &mut Idle, v: u8| i.night_from_m = v) as fn(&mut Idle, u8),
            ),
            (false, |i: &mut Idle, v: u8| i.night_to_m = v),
        ] {
            let state = state.clone();
            let minute = if which { &opens_m } else { &closes_m };
            minute.connect_selected_notify(move |d| {
                let clock = if which { &state.opens } else { &state.closes };
                let Some(m) = clock.rungs.get(d.selected() as usize).copied() else {
                    return;
                };
                state.edit(|idle| set(idle, m));
            });
        }
        for (entry, switch) in &state.lock {
            let (entry, state) = (*entry, state.clone());
            switch.connect_active_notify(move |s| {
                let on = s.is_active();
                state.edit(|idle| (entry.set)(idle, on));
            });
        }
        {
            let state = state.clone();
            dim_level.connect_value_changed(move |s| {
                let level = (s.value() / 5.0).round() as u8 * 5;
                state.edit(|idle| idle.dim_level = level);
            });
        }
        {
            let state = state.clone();
            let undone = state.clone();
            reset.connect(
                move || {
                    store::reset::<Idle>();
                    store::reset::<Elevate>();
                    state.sync();
                },
                move || undone.sync(),
            );
        }

        root.append(&group);
        root.append(&night_group);
        if host.presence || host.face {
            root.append(&lock);
        }
        if host.face || host.sudo_card {
            root.append(&admin);
        }
        root.append(&footer);
        state.sync();

        IdlePane { root, state }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    pub fn refresh(&self) {
        self.state.sync();
    }
}

// ── Search ──────────────────────────────────────────────────────────────

use posture_settings_kit::search::{Entry, row};

/// This tab's rows as the launcher finds them (`search.rs`). A row added
/// to the tab gets a line here; the test there fails until it does.
#[rustfmt::skip]
pub const SEARCH: &[Entry] = &[
    row("Idle timers", "", "Timers from the last input; closing the lid is not one of them", &["lid", "laptop lid", "close lid"]),
    row("Idle timers", "Dim after", "Dim the backlight when idle", &["dim", "screen dim", "idle", "backlight", "inactivity"]).keys(&["idle.dim_after_s"]),
    row("Idle timers", "Lock after", "Lock the session when idle", &["auto lock", "autolock", "screen lock", "lock screen", "timeout", "idle", "screensaver", "screen saver"]).keys(&["idle.lock_after_s"]),
    row("Idle timers", "Dim while locked", "Dim the backlight while the lock screen is up", &["lock dim", "dim", "screen dim", "lock screen", "oled", "burn-in", "backlight", "idle"]).keys(&["idle.lock_dim_after_s"]),
    row("Idle timers", "Screen off after", "Turn the screens off while locked", &["screen timeout", "display off", "monitor off", "screen off", "blank", "dpms", "timeout", "screensaver"]).keys(&["idle.blank_after_s"]),
    row("Idle timers", "Screen off on battery", "A shorter screen-off while locked on battery", &["battery", "screen timeout", "display off", "screen off", "blank", "dpms", "power saving", "unplugged"]).keys(&["idle.battery_blank_after_s"]),
    row("Idle timers", "Suspend after", "Sleep on battery when idle", &["sleep", "suspend", "hibernate", "battery", "standby"]).keys(&["idle.suspend_after_s"]),
    row("Idle timers", "Dim to", "How far the dim tier turns the backlight down", &["dim level", "brightness", "backlight"]).keys(&["idle.dim_level"]),
    row("Night window", "Use a night window", "Shorter timers for the night", &["night window", "night timers", "schedule", "bedtime"]).keys(&["idle.night"]),
    row("Night window", "From", "When the night timers start", &["night start", "start", "evening", "bedtime"]).keys(&["idle.night_from_h", "idle.night_from_m"]),
    row("Night window", "Until", "When the day timers come back", &["night end", "end", "morning"]).keys(&["idle.night_to_h", "idle.night_to_m"]),
    row("Night window", "Dim after", "The dim timer at night", &["night dim", "dim", "backlight"]).keys(&["idle.night_dim_after_s"]),
    row("Night window", "Lock after", "The lock timer at night", &["night lock", "auto lock", "timeout"]).keys(&["idle.night_lock_after_s"]),
    row("Night window", "Screen off after", "The screen-off timer at night", &["screen timeout", "display off", "timeout"]).keys(&["idle.night_blank_after_s"]),
    row("Lock", "Lock when I walk away", "The presence sensor locks when you leave", &["walk away", "presence", "proximity", "away", "leave", "sensor"]).keys(&["idle.walk_away_lock"]),
    row("Lock", "Face unlock", "The camera unlocks the lock screen", &["face", "camera", "howdy", "face id", "biometric", "ir camera", "unlock", "fingerprint"]).keys(&["idle.face_unlock"]),
    row("Administrator access", "Face for administrator access", "The camera for sudo and pkexec", &["sudo", "pkexec", "polkit", "admin", "root", "elevate", "face", "camera"]).keys(&["elevate.face"]),
    row("Administrator access", "Card for terminal sudo", "A password card for sudo in a terminal", &["sudo", "terminal", "polkit", "password", "prompt"]).keys(&["elevate.terminal_card"]),
    row("Administrator access", "Pill under the lens", "Says what the camera sees", &["camera", "face", "caption", "status"]).keys(&["elevate.cue"]),
    row("Administrator access", "Typing ends the face check", "A keystroke stops the camera", &["typing", "keyboard", "camera", "password"]).keys(&["elevate.typing_abandons_face"]),
];

/// [`SEARCH`] without the rows `host` does not have.
pub fn search(host: Host) -> &'static [Entry] {
    posture_settings_kit::search::only(SEARCH, |e| on_host(e.title, host))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_without_camera_or_sensor_is_offered_neither() {
        let titles = |host| -> Vec<&str> { search(host).iter().map(|e| e.title).collect() };
        assert_eq!(search(Host::FULL).len(), SEARCH.len());
        let bare = titles(Host::BARE);
        assert_eq!(bare.len(), SEARCH.len() - 6);
        for part in ["Lock", "Administrator access"] {
            assert!(search(Host::BARE).iter().all(|e| e.group != part), "{part}");
        }
        let sensor = titles(Host {
            presence: true,
            ..Host::BARE
        });
        assert!(sensor.contains(&"Lock when I walk away") && !sensor.contains(&"Face unlock"));
    }

    #[test]
    fn every_ladder_starts_at_never_and_climbs() {
        for timer in TIMERS.iter().chain(&NIGHT_TIMERS) {
            assert_eq!(timer.ladder[0], 0, "{}", timer.label);
            assert!(
                timer.ladder.windows(2).all(|w| w[0] < w[1]),
                "{}",
                timer.label
            );
        }
    }

    #[test]
    fn the_defaults_are_rungs_so_a_fresh_pane_has_a_selection() {
        let idle = Idle::default();
        for timer in TIMERS.iter().chain(&NIGHT_TIMERS) {
            assert!(
                timer.ladder.contains(&(timer.get)(&idle)),
                "{} default {} is not on its ladder",
                timer.label,
                (timer.get)(&idle)
            );
        }
        assert_eq!(idle.dim_level % 5, 0);
    }

    #[test]
    fn every_access_switch_moves_exactly_one_field() {
        let base = Elevate::default();
        let mut seen = Vec::new();
        for toggle in &ELEVATE {
            let mut e = base;
            (toggle.set)(&mut e, false);
            assert!(!(toggle.get)(&e), "{}", toggle.label);
            let fields = [
                ("face", e.face != base.face),
                ("terminal_card", e.terminal_card != base.terminal_card),
                ("cue", e.cue != base.cue),
                (
                    "typing_abandons_face",
                    e.typing_abandons_face != base.typing_abandons_face,
                ),
            ];
            let changed: Vec<&str> = fields.iter().filter(|(_, c)| *c).map(|(n, _)| *n).collect();
            assert_eq!(changed.len(), 1, "{} moved {changed:?}", toggle.label);
            seen.push(changed[0]);
        }
        seen.sort_unstable();
        assert_eq!(
            seen,
            ["cue", "face", "terminal_card", "typing_abandons_face"]
        );
    }

    #[test]
    fn every_lock_switch_moves_its_own_field() {
        let changed = |entry: &LockSwitch| {
            let mut i = Idle::default();
            let was = (entry.get)(&i);
            (entry.set)(&mut i, !was);
            assert_eq!((entry.get)(&i), !was, "{}", entry.label);
            let base = Idle::default();
            (
                i.walk_away_lock != base.walk_away_lock,
                i.face_unlock != base.face_unlock,
            )
        };
        assert_eq!(changed(&LOCK[0]), (true, false));
        assert_eq!(changed(&LOCK[1]), (false, true));
    }

    /// Which field a `Timer` moved, or every field it moved if it moved
    /// more than one. The night tiers double the number of look-alike
    /// fields, which is exactly when a copied `set` closure goes unnoticed.
    fn moved(base: &Idle, t: &Idle) -> Vec<&'static str> {
        [
            ("dim_after_s", t.dim_after_s != base.dim_after_s),
            ("lock_after_s", t.lock_after_s != base.lock_after_s),
            (
                "lock_dim_after_s",
                t.lock_dim_after_s != base.lock_dim_after_s,
            ),
            ("blank_after_s", t.blank_after_s != base.blank_after_s),
            (
                "battery_blank_after_s",
                t.battery_blank_after_s != base.battery_blank_after_s,
            ),
            ("suspend_after_s", t.suspend_after_s != base.suspend_after_s),
            ("dim_level", t.dim_level != base.dim_level),
            ("walk_away_lock", t.walk_away_lock != base.walk_away_lock),
            ("face_unlock", t.face_unlock != base.face_unlock),
            ("night", t.night != base.night),
            ("night_from_h", t.night_from_h != base.night_from_h),
            ("night_from_m", t.night_from_m != base.night_from_m),
            ("night_to_h", t.night_to_h != base.night_to_h),
            ("night_to_m", t.night_to_m != base.night_to_m),
            (
                "night_dim_after_s",
                t.night_dim_after_s != base.night_dim_after_s,
            ),
            (
                "night_lock_after_s",
                t.night_lock_after_s != base.night_lock_after_s,
            ),
            (
                "night_blank_after_s",
                t.night_blank_after_s != base.night_blank_after_s,
            ),
        ]
        .iter()
        .filter(|(_, c)| *c)
        .map(|(n, _)| *n)
        .collect()
    }

    #[test]
    fn every_timer_moves_exactly_one_field() {
        let base = Idle::default();
        let mut seen = Vec::new();
        for timer in &TIMERS {
            let mut t = base;
            (timer.set)(&mut t, 7);
            let changed = moved(&base, &t);
            assert_eq!(changed.len(), 1, "{} moved {changed:?}", timer.label);
            assert_eq!((timer.get)(&t), 7);
            seen.push(changed[0]);
        }
        seen.sort_unstable();
        assert_eq!(
            seen,
            [
                "battery_blank_after_s",
                "blank_after_s",
                "dim_after_s",
                "lock_after_s",
                "lock_dim_after_s",
                "suspend_after_s"
            ]
        );
    }

    #[test]
    fn every_night_timer_moves_exactly_one_night_field() {
        let base = Idle::default();
        let mut seen = Vec::new();
        for timer in &NIGHT_TIMERS {
            let mut t = base;
            (timer.set)(&mut t, 7);
            let changed = moved(&base, &t);
            assert_eq!(changed.len(), 1, "night {} moved {changed:?}", timer.label);
            assert_eq!((timer.get)(&t), 7);
            seen.push(changed[0]);
        }
        seen.sort_unstable();
        assert_eq!(
            seen,
            [
                "night_blank_after_s",
                "night_dim_after_s",
                "night_lock_after_s"
            ]
        );
    }
}

#[cfg(test)]
mod search_anchors {
    /// Every entry of `SEARCH` names a row this pane builds, and every row
    /// it builds has an entry.
    #[test]
    fn the_search_table_matches_the_rows() {
        posture_settings_kit::search::anchors::check(
            "idle",
            super::SEARCH,
            &[include_str!("idle.rs")],
            &[],
        );
    }
}
