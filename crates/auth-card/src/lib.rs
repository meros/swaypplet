//! The auth card's surfaces — one per monitor, all mirroring the same state —
//! for the lock screen and the greeter alike.
//!
//! `SurfaceSet` owns the per-monitor widget handles and broadcasts every
//! state change (status text, verifying, shake, fingerprint pill) to all of
//! them, so whichever screen the user looks at tells the same story. Windows
//! deregister themselves on destroy (the compositor unmaps/destroys lock
//! surfaces when a monitor is unplugged or the session unlocks).
//!
//! Its own crate so the greeter can draw the card without linking the lock's
//! PAM and session-lock code.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;

use swaypplet_switch_user as switch_user;
use swaypplet_system::power::ChargeState;
use swaypplet_system::status::{Severity, StatusItem};
use swaypplet_system::{battery, inhibit, inhibit::Inhibitor};
use swaypplet_ui::anim::animations_enabled;
use swaypplet_ui::auth_field::{
    AuthField, Caption, Tone, caps_lock_on, on_caps_lock_change_forever,
};
use swaypplet_ui::ui;
use swaypplet_ui::ui::icons;

/// Data for one user chip. Sourced from [`swaypplet_switch_user::list`] when
/// available (avatar + presence), otherwise just a name.
///
/// Greeter-only. The chip is an answer to "who are you", and only the greeter
/// asks that; the lock screen already knows, and its one switching affordance
/// is the button that hands the seat to a greeter so the question can be asked
/// where it can be answered.
#[derive(Clone, PartialEq, Eq)]
pub struct UserChip {
    pub user: String,
    pub logged_in: bool,
    pub icon: Option<String>,
}

impl UserChip {
    /// A bare-name chip (no avatar image, no presence) for the
    /// SWAYPPLET_GREET_USERS fallback.
    pub fn plain(user: &str) -> Self {
        Self {
            user: user.to_string(),
            logged_in: false,
            icon: None,
        }
    }
}

/// Avatar diameter in the greeter's user row.
const CHIP_AVATAR_SIZE: i32 = 24;

/// What the commit pixel paints when it only needs *a* commit, never a
/// visible pixel: drawn at 1–2/255 alpha so GSK sees a changed node and
/// nobody sees anything. Two 255ths of black is far under the compositor's
/// discard line, so it never becomes glass.
const INVISIBLE_INK: swaypplet_tokens::Rgb = swaypplet_tokens::Rgb::BLACK;

/// The shade behind the lock's clock, in logical pixels: wide enough that its
/// cubic fade disappears completely into even bright pastel skies with zero
/// perceptible oval edge. The card sits anchored in the lower third, far from
/// this shade so it never alters the glass fill key.
const SHADE_SIZE: (i32, i32) = (1200, 340);

/// The soft atmospheric scrim behind the lock's clock and date: `SHADE_PEAK`
/// at its centre (0.13, paired with the deeper text shadow on `.ui-on-shade`),
/// fading along `(1 - t²)³` so its boundary is completely imperceptible.
fn clock_shade() -> gtk4::DrawingArea {
    let area = gtk4::DrawingArea::new();
    area.set_content_width(SHADE_SIZE.0);
    area.set_content_height(SHADE_SIZE.1);
    area.set_can_target(false);
    area.set_can_focus(false);
    area.set_draw_func(|_, cr, w, h| {
        let (w, h) = (f64::from(w), f64::from(h));
        let ink = swaypplet_tokens::Rgb::BLACK;
        cr.translate(w / 2.0, h / 2.0);
        cr.scale(w / 2.0, h / 2.0);
        let shade = gtk4::cairo::RadialGradient::new(0.0, 0.0, 0.0, 0.0, 0.0, 1.0);
        for i in 0..=24 {
            let t = f64::from(i) / 24.0;
            let u = 1.0 - t * t;
            let fall = u * u * u;
            shade.add_color_stop_rgba(t, ink.0, ink.1, ink.2, swaypplet_tokens::SHADE_PEAK * fall);
        }
        let _ = cr.set_source(&shade);
        cr.arc(0.0, 0.0, 1.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    });
    area
}

/// How long [`SurfaceSet::begin_handoff`] runs before the caller actually
/// switches: the picker's exit (`--motion-exit`, the same token the chips
/// and the card leave on in the stylesheet). Long enough to read as a
/// deliberate handoff, short enough that the machine still feels instant.
pub fn handoff() -> Duration {
    swaypplet_ui::anim::span(swaypplet_tokens::motion::EXIT)
}

/// How long after the switch fires before [`SurfaceSet::end_handoff`] puts the
/// card back. Both surfaces that play the handoff outlive it: the greeter is
/// the machine's one idle greeter, handed back to whoever returns to that VT,
/// and the locker keeps running behind the session it just locked. Neither can
/// be left as a bare wallpaper with no card on it. Generous enough that a slow
/// `loginctl activate` still cuts away first.
const HANDOFF_RECOVER: Duration = Duration::from_secs(2);

/// How long the armed field breathes after the reader arms, or after the
/// last key or pointer movement on any surface, before it holds still.
///
/// A whole number of `ui-field-armed` periods (2 s, field.css), counted from
/// the moment the loop starts, so the hold lands on the frame the still state
/// draws and the stop cannot be seen. Long enough that someone who sat down
/// sees the field ask for a finger; short of the idle manager's 30 s dim, so
/// the screen it dims is already still. Before this the loop ran for the
/// whole lock: a frame on every output at the refresh rate, about 250 wakeups
/// a second on two outputs, for a screen nobody was looking at.
const ARMED_BREATHES: Duration = Duration::from_secs(10);

/// The armed pulse's idle state, shared by every surface.
#[derive(Default)]
struct Breath {
    /// Holding still now.
    still: Cell<bool>,
    /// Input arrived during the current breathing window.
    input: Cell<bool>,
    /// The window's end, while breathing.
    timer: RefCell<Option<glib::SourceId>>,
}

impl Breath {
    fn cancel(&self) {
        if let Some(id) = self.timer.borrow_mut().take() {
            id.remove();
        }
    }
}

/// Breathe for one window from now on every surface, and keep breathing for
/// as long as each window saw input.
fn breathe(inner: &Rc<RefCell<Vec<Surface>>>, breath: &Rc<Breath>) {
    breath.cancel();
    breath.input.set(false);
    if breath.still.replace(false) {
        for s in inner.borrow().iter() {
            s.field.set_fp_still(false);
        }
    }
    let (inner, weak) = (Rc::downgrade(inner), Rc::downgrade(breath));
    let id = glib::timeout_add_local(ARMED_BREATHES, move || {
        let (Some(inner), Some(breath)) = (inner.upgrade(), weak.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        // Whole windows only, so the hold stays on a cycle boundary.
        if breath.input.replace(false) {
            return glib::ControlFlow::Continue;
        }
        breath.timer.borrow_mut().take();
        breath.still.set(true);
        for s in inner.borrow().iter() {
            s.field.set_fp_still(true);
        }
        glib::ControlFlow::Break
    });
    *breath.timer.borrow_mut() = Some(id);
}

/// Someone touched a key or moved the pointer: wake a still pulse, or mark
/// the running window as seen.
fn breath_input(inner: &std::rc::Weak<RefCell<Vec<Surface>>>, breath: &Rc<Breath>) {
    if !breath.still.get() {
        breath.input.set(true);
    } else if let Some(inner) = inner.upgrade() {
        breathe(&inner, breath);
    }
}

/// What a user chip's click does, set once the surface knows.
type OnUserSelect = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

/// Runs `SWAYPPLET_LOCK_WAKE_CMD` (throttled) on any key or pointer activity.
/// The lock script blanks outputs after locking, and swayidle resume events
/// only fire for timeouts that already expired — right after a manual lock
/// none has, so without this the first keypress can't re-power the screen.
struct WakeCmd {
    cmd: Option<String>,
    last: Cell<Option<Instant>>,
}

impl Default for WakeCmd {
    fn default() -> Self {
        Self {
            cmd: std::env::var("SWAYPPLET_LOCK_WAKE_CMD")
                .ok()
                .filter(|c| !c.is_empty()),
            last: Cell::new(None),
        }
    }
}

impl WakeCmd {
    fn poke(&self) {
        let Some(cmd) = &self.cmd else { return };
        if self
            .last
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.last.set(Some(Instant::now()));
        let cmd = cmd.clone();
        swaypplet_base_core::spawn::spawn_work(
            move || std::process::Command::new("sh").args(["-c", &cmd]).status(),
            |result| {
                if !matches!(&result, Ok(s) if s.success()) {
                    log::warn!("wake command failed: {result:?}");
                }
            },
        );
    }
}

/// Whether a pointer motion is someone moving the mouse.
///
/// GTK sends a motion at the pointer's last place whenever the layout under
/// it changes, to refresh hover state: the clock does that every minute and
/// the sessions line whenever it changes. The compositor also sends one after
/// `enter`. Neither is a person, and counting them as input powered the
/// blanked screens back on a minute after they went off, and kept the
/// fingerprint pulse breathing (and the compositor drawing) all night.
#[derive(Default)]
struct PointerMoved {
    last: Cell<Option<(f64, f64)>>,
}

impl PointerMoved {
    /// Less than this in both directions is the same place.
    const SAME: f64 = 0.5;

    fn entered(&self, x: f64, y: f64) {
        self.last.set(Some((x, y)));
    }

    fn left(&self) {
        self.last.set(None);
    }

    /// Records the place and says whether the pointer got there by moving.
    fn check(&self, x: f64, y: f64) -> bool {
        let moved = self
            .last
            .get()
            .is_none_or(|(lx, ly)| (x - lx).abs() >= Self::SAME || (y - ly).abs() >= Self::SAME);
        self.last.set(Some((x, y)));
        moved
    }
}

struct Surface {
    /// This surface is on the built-in panel, the one with the camera above
    /// it. The face indicator appears here and nowhere else.
    internal: bool,
    /// The one pixel that gives this surface something to commit.
    commit_pixel: gtk4::DrawingArea,
    /// Wrapper carrying the pill's entrance animation, kept off the pill so
    /// state changes cannot replay it.
    face_wrap: gtk4::Box,
    window: gtk4::Window,
    card: gtk4::Box,
    /// The lock's switch-user glass capsule, kept so handoff fades it out
    /// alongside the card. `None` in greeter mode or on single-user machines.
    switch_row: Option<gtk4::Box>,
    /// The greeter's user capsule and its segmented track, kept so
    /// `set_user_chips` can refill the track once the async session/enrollment
    /// query resolves. `None` in lock mode, which has no picker at all.
    chip_row: Option<gtk4::Box>,
    chip_track: Option<gtk4::Box>,
    user_chips: Vec<(String, gtk4::Button, gtk4::Widget)>,
    entry: gtk4::PasswordEntry,
    /// The password field, chrome and marks included. See
    /// [`swaypplet_ui::auth_field`] and docs/AUTH_CARD.md: everything the card used
    /// to say in rows under the entry, it now says on or below this one box.
    field: AuthField,
    /// Face unlock indicator. Pinned to the top of the screen rather than
    /// placed in the card, so it sits under the camera and does not move
    /// between the lock screen and the elevate prompt. A fixed position is
    /// the point: the eye learns one place to look, and looking there aims
    /// the face on-axis to the lens, which is worth real match accuracy on a
    /// sensor with no depth channel.
    face_pill: gtk4::Box,
    face_ring: gtk4::Box,
    face_label: gtk4::Label,
    /// Two reserved lines that are never empty. The resting sentence is the
    /// floor; errors, the Caps Lock edge and fingerprint hints take the line
    /// in that order and hand it back.
    caption: Caption,
    clock: gtk4::Label,
    date: gtk4::Label,
    /// The Claude Code line under the clock (`set_sessions`).
    sessions: SessionLine,
    /// Quiet top-right telemetry capsule (keyboard layout, active inhibitors,
    /// laptop battery). Hidden completely when nothing is present to report.
    status_pill: StatusPill,
}

/// Snapshot of what the top-right battery indicator displays.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BatteryReadout {
    pub capacity: u8,
    pub charge: ChargeState,
}

const BATTERY_WARN_PCT: u8 = 30;
const BATTERY_CRIT_PCT: u8 = 15;
const ICON_CHARGING: &str = "\u{f0084}";
const ICON_PLUGGED: &str = "\u{f06a5}";

/// Top-right quiet thin-glass telemetry capsule: keyboard layout (multi-layout
/// only, clickable to cycle), active session inhibitors, and laptop battery.
#[derive(Clone)]
struct StatusPill {
    root: gtk4::Box,
    layout_btn: gtk4::Button,
    layout_label: gtk4::Label,
    sep_after_layout: gtk4::Label,
    inhibitors: gtk4::Box,
    sep_after_inh: gtk4::Label,
    has_inhibitors: Rc<Cell<bool>>,
    battery_box: gtk4::Box,
    battery_icon: gtk4::Label,
    battery_pct: gtk4::Label,
    has_layout: Cell<bool>,
    has_battery: Cell<bool>,
}

impl StatusPill {
    fn new() -> Self {
        let root = ui::hbox(3);
        root.set_halign(gtk4::Align::End);
        root.set_valign(gtk4::Align::Start);
        ui::card::adopt(&root, ui::Card::Thin);
        root.add_css_class("lock-status-pill");
        root.set_visible(false);

        let sep = || {
            let s = ui::text("\u{00B7}", ui::Text::Label, ui::Tone::Faint);
            s.set_can_focus(false);
            s.set_can_target(false);
            s.set_visible(false);
            s
        };
        let sep_after_layout = sep();
        let sep_after_inh = sep();

        // Clickable active keyboard layout chip (hidden on single-layout setups).
        let layout_label = ui::text("", ui::Text::Label, ui::Tone::Fg);
        ui::set_weight(&layout_label, ui::Weight::Strong);
        let layout_btn = ui::button_with(
            ui::Face::Child(layout_label.upcast_ref()),
            ui::Kind::Flat,
            ui::Size::Small,
        );
        layout_btn.set_can_focus(false);
        layout_btn.add_css_class("lock-status-layout");
        layout_btn.set_tooltip_text(Some("Switch keyboard layout"));
        layout_btn.set_visible(false);
        layout_btn.connect_clicked(|_| {
            swaypplet_base_core::sway::ipc::next_keyboard_layout();
        });

        // Active inhibitors (No Sleep, No Lock), observed live.
        let has_inhibitors = Rc::new(Cell::new(false));
        let inhibitors = ui::hbox(2);
        inhibitors.set_valign(gtk4::Align::Center);
        inhibitors.set_can_focus(false);
        inhibitors.set_can_target(false);
        inhibitors.set_visible(false);
        let glyphs: Vec<(Inhibitor, gtk4::Label)> = Inhibitor::ALL
            .into_iter()
            .map(|which| {
                let glyph = ui::text(which.icon(), ui::Text::Body, ui::Tone::Muted);
                ui::glyph::adopt(&glyph, ui::Text::Body, ui::Tone::Muted);
                glyph.set_can_focus(false);
                inhibitors.append(&glyph);
                (which, glyph)
            })
            .collect();

        // Battery glyph + tabular percentage (hidden on desktops without battery).
        let battery_box = ui::hbox(2);
        battery_box.set_valign(gtk4::Align::Center);
        battery_box.set_can_focus(false);
        battery_box.set_can_target(false);
        battery_box.set_visible(false);
        let battery_icon = ui::text("", ui::Text::TitleSm, ui::Tone::Muted);
        ui::glyph::adopt(&battery_icon, ui::Text::TitleSm, ui::Tone::Muted);
        let battery_pct = ui::text("", ui::Text::Label, ui::Tone::Muted);
        ui::set_numeric(&battery_pct, true);
        ui::set_weight(&battery_pct, ui::Weight::Strong);
        battery_box.append(&battery_icon);
        battery_box.append(&battery_pct);

        root.append(&layout_btn);
        root.append(&sep_after_layout);
        root.append(&inhibitors);
        root.append(&sep_after_inh);
        root.append(&battery_box);

        let pill = Self {
            root,
            layout_btn,
            layout_label,
            sep_after_layout,
            inhibitors,
            sep_after_inh,
            has_inhibitors: has_inhibitors.clone(),
            battery_box,
            battery_icon,
            battery_pct,
            has_layout: Cell::new(false),
            has_battery: Cell::new(false),
        };

        let pill_for_inh = pill.clone();
        let sync_inhibitors = Rc::new(move || {
            let mut any = false;
            for (which, glyph) in &glyphs {
                let armed = inhibit::observed(*which, |c| c.with(|a| *a));
                glyph.set_visible(armed);
                any |= armed;
            }
            pill_for_inh.inhibitors.set_visible(any);
            pill_for_inh.has_inhibitors.set(any);
            pill_for_inh.sync_visibility();
        });
        for which in Inhibitor::ALL {
            let sync = sync_inhibitors.clone();
            inhibit::observed(which, |cell| cell.watch(&pill.root, move |_| sync()));
        }
        sync_inhibitors();
        pill
    }

    fn set_layout(&self, code: Option<&str>) {
        match code {
            Some(c) if !c.is_empty() => {
                self.layout_label.set_label(c);
                self.layout_btn.set_visible(true);
                self.has_layout.set(true);
            }
            _ => {
                self.layout_btn.set_visible(false);
                self.has_layout.set(false);
            }
        }
        self.sync_visibility();
    }

    fn set_battery(&self, reading: Option<BatteryReadout>) {
        match reading {
            Some(b) => {
                let plugged = matches!(
                    b.charge,
                    ChargeState::Charging | ChargeState::Full | ChargeState::Idle
                );
                let glyph = match b.charge {
                    ChargeState::Charging => ICON_CHARGING,
                    ChargeState::Full | ChargeState::Idle => ICON_PLUGGED,
                    ChargeState::Discharging | ChargeState::Unknown => icons::battery(b.capacity),
                };
                let tone = if plugged {
                    ui::Tone::Muted
                } else if b.capacity <= BATTERY_CRIT_PCT {
                    ui::Tone::Danger
                } else if b.capacity <= BATTERY_WARN_PCT {
                    ui::Tone::Warning
                } else {
                    ui::Tone::Muted
                };
                self.battery_icon.set_label(glyph);
                self.battery_pct.set_label(&format!("{}%", b.capacity));
                ui::set_tone(&self.battery_icon, tone);
                ui::set_tone(&self.battery_pct, tone);
                self.battery_box.set_visible(true);
                self.has_battery.set(true);
            }
            None => {
                self.battery_box.set_visible(false);
                self.has_battery.set(false);
            }
        }
        self.sync_visibility();
    }

    fn sync_visibility(&self) {
        let l = self.has_layout.get();
        let i = self.has_inhibitors.get();
        let b = self.has_battery.get();
        self.sep_after_layout.set_visible(l && (i || b));
        self.sep_after_inh.set_visible(i && b);
        self.root.set_visible(l || i || b);
    }
}

/// "1 waiting for you · 2 working" in a thin liquid-glass pill below the
/// clock: how many Claude Code sessions want the owner and how many work,
/// never what they are called. Anyone at the machine can read the lock screen,
/// and a task label can name a customer or an issue.
///
/// Hosted in a fixed-height transparent lane outside `clock_shade`, so the
/// pill gets real compositor liquid glass (never darkened by the shade) and
/// toggling it never shifts the clock or the auth card.
#[derive(Clone)]
struct SessionLine {
    lane: gtk4::Box,
    pill: gtk4::Box,
    dot: gtk4::Label,
    text: gtk4::Label,
}

impl SessionLine {
    fn new() -> Self {
        let lane = ui::vbox(0);
        lane.set_halign(gtk4::Align::Center);
        lane.set_valign(gtk4::Align::Center);
        lane.set_can_focus(false);
        lane.set_can_target(false);
        lane.add_css_class("lock-sessions-lane");

        let pill = ui::hbox(3);
        pill.set_halign(gtk4::Align::Center);
        pill.set_valign(gtk4::Align::Center);
        pill.set_can_focus(false);
        pill.set_can_target(false);
        ui::card::adopt(&pill, ui::Card::Thin);
        pill.add_css_class("lock-sessions");

        let dot = ui::text("\u{25CF}", ui::Text::Caption, ui::Tone::Warning);
        let text = ui::text("", ui::Text::Label, ui::Tone::Fg);
        ui::set_weight(&text, ui::Weight::Strong);
        pill.append(&dot);
        pill.append(&text);
        lane.append(&pill);

        let line = Self {
            lane,
            pill,
            dot,
            text,
        };
        line.show(None);
        line
    }

    fn show(&self, line: Option<&(bool, String)>) {
        match line {
            Some((attention, words)) => {
                self.dot.set_visible(*attention);
                self.text.set_label(words);
                self.pill.set_visible(true);
            }
            None => {
                self.dot.set_visible(false);
                self.pill.set_visible(false);
            }
        }
    }
}

/// What the session line says for `items`, or `None` when no session wants
/// the owner or works. Idle sessions are not counted: they ask for nothing.
pub fn session_line(items: &[StatusItem]) -> Option<(bool, String)> {
    let count = |severity| items.iter().filter(|i| i.severity == severity).count();
    let (waiting, working) = (count(Severity::Attention), count(Severity::Active));
    let parts: Vec<String> = [
        (waiting > 0).then(|| format!("{waiting} waiting for you")),
        (working > 0).then(|| format!("{working} working")),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| (waiting > 0, parts.join(" \u{00B7} ")))
}

#[derive(Clone, Default)]
pub struct SurfaceSet {
    inner: Rc<RefCell<Vec<Surface>>>,
    wake: Rc<WakeCmd>,
    /// Greeter mode: the card asks for `active_user`'s password and the user
    /// row stands under it. Off, the card is the lock's, for the session's
    /// own user, who is never named.
    greeter: Rc<Cell<bool>>,
    /// The user the greeter's card is for, whose button reads as selected.
    active_user: Rc<RefCell<String>>,
    /// Known users, one button each under the card (only when more than
    /// one).
    users: Rc<RefCell<Vec<UserChip>>>,
    on_user_select: OnUserSelect,
    /// The compositor is cross-fading the whole surface, so the surfaces must
    /// not also animate themselves in.
    crossfade: Rc<Cell<bool>>,
    /// Whether the reader is armed right now. The caption's resting sentence
    /// is computed from this and nothing else, which is the honesty rule:
    /// the card names a method only while that method is accepting input.
    fp_armed: Rc<Cell<bool>>,
    /// The armed pulse stops when nobody is there (`ARMED_BREATHES`).
    breath: Rc<Breath>,
    /// Caps Lock, so a rejection can compose the warning onto its own line
    /// rather than needing a second row for it.
    caps: Rc<Cell<bool>>,
    /// Which of the two colours every surface's commit pixel is drawing.
    pulse: Rc<Cell<u32>>,
    /// The session line as last set, for a surface built after it.
    sessions: Rc<RefCell<Option<(bool, String)>>>,
    /// Active keyboard layout (multi-layout only), mirrored to every surface.
    layout: Rc<RefCell<Option<String>>>,
    /// Laptop battery readout, mirrored to every surface.
    battery: Rc<Cell<Option<BatteryReadout>>>,
}

impl SurfaceSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call before any `build_surface`. With the compositor fading the whole
    /// surface, the card's own `auth-card-enter` would multiply into it (the
    /// card's opacity becomes css x surface, quadratic) and the card would
    /// visibly lag the wallpaper it sits on. One motion, not two.
    pub fn set_crossfade(&self, on: bool) {
        self.crossfade.set(on);
    }

    /// Build a lock window for one monitor and register it in the set.
    /// `on_submit` receives the entry text on Enter.
    ///
    /// `monitor` is the output this surface will be assigned to, needed only
    /// so the face indicator can tell the built-in panel from an external
    /// one — the camera is over exactly one of them.
    pub fn build_surface(
        &self,
        on_submit: Rc<dyn Fn(String)>,
        monitor: Option<&gdk4::Monitor>,
    ) -> gtk4::Window {
        // Transparent, like every other swaypplet window, on the lock and on
        // the greeter alike: the compositor draws the wallpaper and puts the
        // glass on it, so an opaque fill here would hide both.
        let window = gtk4::Window::new();
        let internal = monitor.is_some_and(swaypplet_ui::shell::layer::is_internal);
        let content = self.build_content(&window, on_submit, internal);
        window.set_child(Some(&content));
        window
    }

    /// The full-screen lock content. Public so `--preview lock` can host it
    /// in a plain window for visual iteration.
    pub fn build_content(
        &self,
        window: &gtk4::Window,
        on_submit: Rc<dyn Fn(String)>,
        internal: bool,
    ) -> gtk4::Widget {
        let overlay = gtk4::Overlay::new();
        ui::surface::adopt(&overlay);

        // Nothing full-screen: the wallpaper stands as it is. On both
        // surfaces this builds, the wallpaper and the glass behind the cards
        // are the compositor's: the lock reads `layer_effects "session-lock"`
        // and draws the wallpaper into the lock's own scene tree, and the
        // greeter gets the same material keyed on its layer-shell namespace,
        // `swaypplet-greeter`, over its compositor's `output * bg`. A picture
        // here would cover the very pixels the material refracts.
        //
        // There used to be a 0.20 black scrim here, and on the lock the
        // compositor also blurred and dimmed the wallpaper under it. Both
        // tinted the whole picture to make the clock readable; the clock sits
        // on its own glass plate now (below), so the wallpaper stays sharp
        // and at full brightness everywhere else, and every card paints the
        // plain key.
        let ground = ui::vbox(0);
        ground.set_hexpand(true);
        ground.set_vexpand(true);
        overlay.set_child(Some(&ground));

        // One pixel that changes on demand, so the surface has something to
        // commit. See `pulse` for why a lock screen needs that.
        let commit_pixel = gtk4::DrawingArea::new();
        commit_pixel.set_content_width(1);
        commit_pixel.set_content_height(1);
        commit_pixel.set_halign(gtk4::Align::Start);
        commit_pixel.set_valign(gtk4::Align::Start);
        commit_pixel.set_can_target(false);
        commit_pixel.set_can_focus(false);
        {
            let phase = self.pulse.clone();
            commit_pixel.set_draw_func(move |_, cr, _, _| {
                // Two alphas one 255th apart: different enough that GSK sees
                // a changed node and damages it, far too close to be seen.
                let a = f64::from(1 + phase.get() % 2) / 255.0;
                let ink = INVISIBLE_INK;
                cr.set_source_rgba(ink.0, ink.1, ink.2, a);
                let _ = cr.paint();
            });
        }

        // ── Poised full-height stage: upper-third timepiece, open horizon,
        //    lower-third authentication anchor ──────────────────────────
        // A 1 : 3 : 1 flexible vertical distribution places the timepiece in
        // the upper third (clear of the top camera pill) and the auth card in
        // the lower third across every display aspect ratio, letting the
        // wallpaper's horizon breathe across the centre of the canvas.
        let stage = ui::vbox(0);
        stage.set_hexpand(true);
        stage.set_vexpand(true);
        let spacer = || {
            let s = ui::vbox(0);
            s.set_vexpand(true);
            s.set_can_target(false);
            s.set_can_focus(false);
            s
        };

        // The eyebrow date and hero clock stand on the wallpaper over a soft
        // atmospheric shade (`clock_shade`). The date crowns the numerals like
        // a watch dial, leaving the underside clean for ambient session and
        // inhibitor indicators.
        let greet_mode = self.greeter.get();
        let date = ui::text("", ui::Text::Title, ui::Tone::Fg);
        date.set_xalign(0.5);
        ui::hero_date::adopt(&date);
        date.add_css_class("lock-date");
        ui::on_shade::adopt(&date);
        let clock = ui::text("", ui::Text::Hero, ui::Tone::Fg);
        clock.set_xalign(0.5);
        swaypplet_ui::ui::set_numeric(&clock, true);
        ui::on_shade::adopt(&clock);
        let stamp = ui::vbox(0);
        stamp.set_halign(gtk4::Align::Center);
        stamp.set_valign(gtk4::Align::Center);
        stamp.append(&date);
        stamp.append(&clock);
        let plate = gtk4::Overlay::new();
        plate.set_halign(gtk4::Align::Center);
        plate.add_css_class("lock-stamp");
        plate.set_child(Some(&clock_shade()));
        plate.add_overlay(&stamp);

        let sessions = SessionLine::new();
        sessions.show(self.sessions.borrow().as_ref());

        // spacing 0: every gap below is an explicit margin in 10-lock.css,
        // because the gaps are deliberately unequal and a GtkBox has exactly
        // one spacing to give.
        let card = ui::vbox(0);
        card.set_width_request(360);
        // The card is what makes the glass: it paints the key, above the compositor's mask threshold, so the material is
        // stencilled to exactly this box. The card used to be hosted in a
        // GlassPane that drew a blurred copy of the wallpaper behind it and
        // ramped its sigma in; the compositor owns that now, and it has the
        // material up before this surface's first frame rather than a few
        // frames after it.
        ui::card::adopt(&card, ui::Card::Floating);
        card.add_css_class("lock-card");
        // The shade is wider than the card, and the column is as wide as
        // its widest child.
        card.set_halign(gtk4::Align::Center);

        if self.crossfade.get() {
            window.add_css_class("lock-crossfade");
        }

        // The user picker, greeter only, and outside the card: the card is
        // the lock's, field and caption and nothing else, on both surfaces.
        // A greeter is asked "who are you", so every account it knows is a
        // segment inside a thin glass capsule under the card, using the same
        // segmented track and glass material as the bar. A lock screen gets
        // no row: the session behind it belongs to one person.
        //
        // The row is created whenever it *could* be filled, so the async
        // refill (`set_user_chips`) never has to invent one that isn't
        // there. It stays hidden until there is more than one face to pick.
        let users = self.users.borrow().clone();
        let mut user_chips: Vec<(String, gtk4::Button, gtk4::Widget)> = Vec::new();
        let (chip_row, chip_track) = if greet_mode {
            let capsule = ui::hbox(0);
            capsule.set_halign(gtk4::Align::Center);
            ui::card::adopt(&capsule, ui::Card::Thin);
            capsule.add_css_class("lock-user-row");
            let track = ui::segmented();
            let active = self.active_user.borrow().clone();
            user_chips = fill_chip_row(&track, &users, &active, &self.on_user_select);
            capsule.append(&track);
            // One face is no choice at all. Only a real picker earns the
            // vertical space, and this is the only moment that judgement may
            // be made: from here on the column's height is fixed.
            capsule.set_visible(users.len() > 1);
            (Some(capsule), Some(track))
        } else {
            (None, None)
        };

        // The lock's whole switching affordance: one thin glass capsule under
        // the card (matching the greeter's user capsule in the same slot) so it
        // stays APCA-legible over every wallpaper in both dark and light mode.
        let switch_row =
            (!greet_mode && switch_user::available()).then(|| build_switch_capsule(self));

        let entry = gtk4::PasswordEntry::builder()
            .show_peek_icon(false)
            .placeholder_text(placeholder(greet_mode, &self.active_user.borrow()))
            .hexpand(true)
            .build();
        let field = {
            let entry_for_btn = entry.clone();
            let submit_for_btn = on_submit.clone();
            AuthField::new_with_submit(&entry, move || {
                let secret = entry_for_btn.text().to_string();
                entry_for_btn.set_text("");
                submit_for_btn(secret);
            })
        };

        let caption = Caption::new(40);
        caption.set_centered(true);

        card.append(field.widget());
        card.append(caption.widget());

        let auth_dock = ui::vbox(0);
        auth_dock.set_halign(gtk4::Align::Center);
        auth_dock.append(&card);
        // Outside the card, deliberately. Inside it, the button bounded the
        // caption's reserved second line on both sides and turned it back
        // into the hole this design exists to remove; below the glass it
        // leaves the caption as the card's last element, so that slack falls
        // against the bottom padding and reads as margin.
        if let Some(row) = &switch_row {
            auth_dock.append(row);
        }
        if let Some(row) = &chip_row {
            auth_dock.append(row);
        }

        stage.append(&spacer());
        stage.append(&plate);
        stage.append(&sessions.lane);
        stage.append(&spacer());
        stage.append(&spacer());
        stage.append(&spacer());
        stage.append(&auth_dock);
        stage.append(&spacer());
        overlay.add_overlay(&commit_pixel);

        // Face unlock indicator, pinned top-centre under the camera.
        // Built like the fingerprint pill and for the same reason: the ring
        // is what the eye tracks, so it is pinned to the left edge and the
        // wording changes underneath a shape that does not. `.face-pill`
        // carries a fixed width in the stylesheet, shared with the elevate
        // cue, so "Looking for you" and "Didn't recognise you" occupy exactly
        // the same box. The face in the ring (`ui::face_ring`) glances while
        // looking, stills when found, smiles on a match and frowns on a miss.
        //
        // The entrance rides on the wrapper rather than on the pill.
        // `animation` is a single property, so an entrance on the pill would
        // be rewritten by every state class -- and every looking -> face edge
        // would replay the arrival, dropping the pill mid-check. Two nodes,
        // two independent animations.
        //
        // Frosted like everything else, and by the same route as the card: it
        // paints the plain key, and the compositor draws the material there.
        // Before that it carried a client-side glass pane.
        let ui::FacePill {
            wrap: face_wrap,
            pill: face_pill,
            ring: face_ring,
            label: face_label,
        } = ui::face_pill(32);
        face_pill.add_css_class("face-pill");
        face_pill.set_visible(false);

        let status_pill = StatusPill::new();
        status_pill.set_layout(self.layout.borrow().as_deref());
        status_pill.set_battery(self.battery.get());

        overlay.add_overlay(&stage);
        overlay.add_overlay(&face_wrap);
        overlay.add_overlay(&status_pill.root);

        // An error holds until the next keystroke. A keystroke means the user
        // has chosen the password path and no longer needs telling what went
        // wrong with the last one; holding it longer would sit on top of the
        // resting sentence for no reason. Also drive the inline submit arrow's
        // visibility purely from whether the entry has text.
        {
            let caption = caption.clone();
            let field = field.clone();
            entry.connect_changed(move |e| {
                caption.clear_status();
                field.set_has_text(!e.text().is_empty());
            });
        }
        // Only the focused surface receives keys, so the other monitors
        // would show an empty field while the user types. Copy the text to
        // every other entry; `set_text` on equal text is skipped, which ends
        // the echo between two entries. `try_borrow` skips the copy while the
        // set is being mutated, and a surface that registers later starts empty.
        {
            let set = self.inner.clone();
            entry.connect_changed(move |changed| {
                let Ok(surfaces) = set.try_borrow() else {
                    return;
                };
                let text = changed.text();
                for s in surfaces.iter().filter(|s| &s.entry != changed) {
                    if s.entry.text() != text {
                        s.entry.set_text(&text);
                        s.entry.set_position(-1);
                    }
                }
            });
        }
        // The secret leaves the widget the moment Enter takes it. Clearing it
        // later, on the reject path in `set_verifying(false)`, left it sitting
        // in the field on every path that never gets there: a greeter jump to
        // a running session, whose surface comes back re-enabled with the
        // password still in it, and a parked submit waiting on greetd.
        entry.connect_activate(move |e| {
            let secret = e.text().to_string();
            e.set_text("");
            on_submit(secret);
        });

        // Keyboard focus lands in the entry as soon as the surface maps;
        // a click anywhere pulls it back (e.g. after unplugging a monitor).
        let e = entry.clone();
        window.connect_map(move |_| {
            e.grab_focus();
        });
        let click = gtk4::GestureClick::new();
        let e = entry.clone();
        click.connect_pressed(move |_, _, _, _| {
            e.grab_focus();
        });
        window.add_controller(click);

        // Any input re-powers blanked outputs (capture phase so the entry
        // still receives the key afterwards).
        // The same input wakes a still armed pulse.
        let key = gtk4::EventControllerKey::new();
        key.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let wake = self.wake.clone();
        let (inner, breath) = (Rc::downgrade(&self.inner), self.breath.clone());
        key.connect_key_pressed(move |_, _, _, _| {
            wake.poke();
            breath_input(&inner, &breath);
            glib::Propagation::Proceed
        });
        window.add_controller(key);
        // Only a pointer that really moved: see `PointerMoved`.
        let motion = gtk4::EventControllerMotion::new();
        let moved = Rc::new(PointerMoved::default());
        let m = moved.clone();
        motion.connect_enter(move |_, x, y| m.entered(x, y));
        let m = moved.clone();
        motion.connect_leave(move |_| m.left());
        let wake = self.wake.clone();
        let (inner, breath) = (Rc::downgrade(&self.inner), self.breath.clone());
        motion.connect_motion(move |_, x, y| {
            if moved.check(x, y) {
                wake.poke();
                breath_input(&inner, &breath);
            }
        });
        window.add_controller(motion);

        let surface = Surface {
            internal,
            commit_pixel,
            face_wrap,
            window: window.clone(),
            card,
            switch_row,
            chip_row,
            chip_track,
            user_chips,
            entry,
            field,
            face_pill,
            face_ring,
            face_label,
            caption,
            clock,
            date,
            sessions,
            status_pill,
        };
        self.update_surface_clock(&surface);
        surface.caption.set_resting(self.resting_text());
        surface.field.set_caps(self.caps.get());
        // A surface that arrives while the reader is armed (a monitor
        // plugged in mid-lock) says so too, in the same phase as the rest.
        if self.fp_armed.get() {
            surface.field.set_fp_armed(true);
            surface.field.set_fp_still(self.breath.still.get());
        }
        self.inner.borrow_mut().push(surface);

        // Deregister when the compositor destroys the surface (monitor
        // unplug / unlock) so broadcasts don't touch dead widgets.
        let set = self.inner.clone();
        let win = window.clone();
        window.connect_destroy(move |_| {
            set.borrow_mut().retain(|s| s.window != win);
        });

        overlay.upcast()
    }

    /// Repaint one pixel on every surface, so the frame GTK is about to
    /// draw carries a `wl_surface.commit`.
    ///
    /// The cross-fade lives in the surface's `wp_alpha_modifier` multiplier,
    /// which is double-buffered state: it reaches the compositor only on the
    /// surface's next commit. A lock surface may not be committed by hand —
    /// `null_buffer` and `dimensions_mismatch` are both fatal — so
    /// `lock/fade.rs` asks GTK for the commit with `queue_draw`, and GTK,
    /// finding a render node tree identical to the last one, produces no
    /// frame at all. Measured over one entrance: 38 multiplier values set,
    /// 11 commits, and a 185 ms stretch in the middle where the value went
    /// 0.22 to 0.97 with nothing reaching the compositor. That is a cross-
    /// fade that holds at a fifth opacity and then snaps to full.
    ///
    /// The exit never showed it because an unlock always follows an auth
    /// success, and the success flash repaints the card on every frame.
    pub fn pulse(&self) {
        self.pulse.set(self.pulse.get().wrapping_add(1));
        for s in self.inner.borrow().iter() {
            s.commit_pixel.queue_draw();
        }
    }

    /// The Claude Code line under the clock, on every surface.
    pub fn set_sessions(&self, items: &[StatusItem]) {
        let line = session_line(items);
        for s in self.inner.borrow().iter() {
            s.sessions.show(line.as_ref());
        }
        *self.sessions.borrow_mut() = line;
    }

    /// Active keyboard layout code (shown only on multi-layout setups).
    pub fn set_layout(&self, code: Option<&str>) {
        *self.layout.borrow_mut() = code.map(str::to_string);
        for s in self.inner.borrow().iter() {
            s.status_pill.set_layout(code);
        }
    }

    /// Laptop battery readout for the quiet top-right telemetry capsule.
    pub fn set_battery(&self, reading: Option<BatteryReadout>) {
        self.battery.set(reading);
        for s in self.inner.borrow().iter() {
            s.status_pill.set_battery(reading);
        }
    }

    /// Observe laptop battery (system UPower / sysfs, zero session D-Bus) and
    /// active sway keyboard layout (event-driven `input` subscription, zero
    /// polling). Call once after the surfaces map.
    pub fn follow_hardware(&self) {
        if battery::start() {
            let sync = {
                let set = self.clone();
                move || {
                    let reading = battery::current().map(|b| BatteryReadout {
                        capacity: b.capacity,
                        charge: b.state,
                    });
                    set.set_battery(reading);
                }
            };
            sync();
            battery::observe_forever(sync);
        }

        let rx = swaypplet_base_core::sway::ipc::watch_keyboard_layout();
        let set = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(code) = rx.recv().await {
                set.set_layout(code.as_deref());
            }
        });
    }

    /// Tick: clock and date on every surface.
    pub fn tick(&self) {
        for s in self.inner.borrow().iter() {
            self.update_surface_clock(s);
        }
    }

    /// Follow Caps Lock from here on, for the rest of the process: its state
    /// now, then every change the keyboard reports. Call once, when the card
    /// should start saying so; a key already latched at that moment counts
    /// as an edge.
    pub fn follow_caps_lock(&self) {
        self.caps_changed(caps_lock_on());
        let set = self.clone();
        on_caps_lock_change_forever(move |on| set.caps_changed(on));
    }

    fn caps_changed(&self, on: bool) {
        let changed = self.caps.replace(on) != on;
        for s in self.inner.borrow().iter() {
            s.field.set_caps(on);
        }
        if !changed || !on {
            return;
        }
        // The words mark the edge and then give the line back while the field's
        // persistent CAPS pill stays lit for as long as the key is latched.
        for s in self.inner.borrow().iter() {
            s.caption.caps_edge();
        }
    }

    fn update_surface_clock(&self, s: &Surface) {
        if let Ok(now) = glib::DateTime::now_local() {
            if let (Ok(h), Ok(m)) = (now.format("%H"), now.format("%M")) {
                // Optically centre the colon between lining figures: on the
                // baseline a display colon sits visibly low. Pango `rise` is
                // in 1/1024ths of a point (~15 pt at 136 px).
                let markup = format!(
                    "{}<span rise=\"15360\">:</span>{}",
                    glib::markup_escape_text(&h),
                    glib::markup_escape_text(&m),
                );
                s.clock.set_markup(&markup);
            }
            if let Ok(d) = now.format("%A %e %B") {
                // Collapse any double space from `%e` on single-digit days
                // and sentence-case the leading weekday (e.g. Swedish
                // "måndag" → "Måndag").
                let collapsed = d.split_whitespace().collect::<Vec<_>>().join(" ");
                s.date.set_label(&sentence_case(&collapsed));
            }
        }
    }

    /// Greeter mode: the card asks for `user`'s password, and the user row
    /// stands under it. Call before any `build_surface`.
    pub fn enable_greeter(&self, user: &str) {
        self.greeter.set(true);
        *self.active_user.borrow_mut() = user.to_string();
    }

    /// Show one button per user under the card. Call before any
    /// `build_surface`; `set_user_chips` handles later arrivals.
    pub fn enable_user_chips(&self, users: &[UserChip], on_select: Rc<dyn Fn(String)>) {
        *self.users.borrow_mut() = users.to_vec();
        *self.on_user_select.borrow_mut() = Some(on_select);
    }

    /// Refill the chip rows once the session/enrollment query resolves,
    /// upgrading the greeter's env-name chips to avatars + presence. The
    /// surface was on screen long before this landed. No-op for surfaces
    /// built without a chip row, which is every lock surface.
    ///
    /// Contents only. Whether the row is on screen was settled when the card
    /// was built, and stays settled: a picker that materialised here would
    /// push the whole card down at a moment when the user is already typing
    /// into it.
    pub fn set_user_chips(&self, users: &[UserChip]) {
        if *self.users.borrow() == users {
            return;
        }
        *self.users.borrow_mut() = users.to_vec();
        let active = self.active_user.borrow().clone();
        for s in self.inner.borrow_mut().iter_mut() {
            let Some(track) = s.chip_track.clone() else {
                continue;
            };
            s.user_chips = fill_chip_row(&track, users, &active, &self.on_user_select);
        }
    }

    /// Greeter mode: switch every surface to `user` (the field's
    /// placeholder, the selected button, what new surfaces start from) and
    /// put focus in the password entry.
    pub fn set_username(&self, user: &str) {
        *self.active_user.borrow_mut() = user.to_string();
        let hint = placeholder(self.greeter.get(), user);
        for s in self.inner.borrow().iter() {
            s.entry.set_placeholder_text(Some(&hint));
            for (name, chip, avatar) in &s.user_chips {
                let active = name == user;
                ui::set_selection(
                    chip,
                    if active {
                        ui::Selection::Focused
                    } else {
                        ui::Selection::Idle
                    },
                );
                ui::set_avatar_active(avatar, active);
            }
            s.entry.grab_focus();
        }
    }

    /// The user the greeter's card is for; `None` on the lock.
    pub fn username(&self) -> Option<String> {
        let user = self.active_user.borrow();
        (self.greeter.get() && !user.is_empty()).then(|| user.clone())
    }

    /// What the card has to say about the last attempt. Empty clears it,
    /// dropping the caption back to its resting sentence.
    pub fn set_status(&self, text: &str, tone: Tone) {
        let caps = self.caps.get();
        for s in self.inner.borrow().iter() {
            s.caption.status(text, tone, caps);
        }
    }

    /// The sentence under everything else: what the user may do right now.
    ///
    /// The honesty rule in one function. It names the reader only while the
    /// reader is armed — not while fprintd is enumerating, not while the
    /// device is claimed elsewhere, not on a machine that has none.
    fn resting_text(&self) -> &'static str {
        if self.fp_armed.get() {
            "Touch the reader or enter your password"
        } else {
            "Enter your password"
        }
    }

    fn refresh_resting(&self) {
        let text = self.resting_text();
        for s in self.inner.borrow().iter() {
            s.caption.set_resting(text);
        }
    }

    /// Grey out input while PAM is working; re-enable (and clear) after.
    pub fn set_verifying(&self, verifying: bool) {
        for s in self.inner.borrow().iter() {
            s.entry.set_sensitive(!verifying);
            if verifying {
                s.caption.status("Checking\u{2026}", Tone::Info, false);
            }
            s.field.set_busy(verifying);
            if !verifying {
                s.entry.set_text("");
            }
        }
        if !verifying {
            self.focus_entry();
        }
    }

    /// The beat between asking for another session and landing in it: the
    /// picked chip blooms, everything else dissolves back to bare wallpaper.
    /// The surface on the far side of the VT fades its card up from that
    /// same frame, so the cut happens inside one continuous move instead of
    /// between two unrelated screens.
    ///
    /// `picked` is the chip that blooms; `None` on the lock screen, which has
    /// no picker to bloom and only the card to dissolve.
    ///
    /// Returns the delay the caller should wait before switching. Zero when
    /// the user has animations off — then nothing is drawn and nothing is
    /// worth waiting for.
    pub fn begin_handoff(&self, picked: Option<&str>) -> Duration {
        if !animations_enabled() {
            return Duration::ZERO;
        }
        for s in self.inner.borrow().iter() {
            // The card's fade also dissolves the glass, with no second ramp to
            // keep in step: the material is stencilled to the card's alpha, so
            // as `.lock-handoff` fades the fill past the compositor's mask
            // threshold the material goes with it, and the wallpaper is bare
            // when the VT cut lands.
            s.card.add_css_class("lock-handoff");
            s.status_pill.root.add_css_class("lock-handoff");
            s.sessions.pill.add_css_class("lock-handoff");
            if let Some(row) = &s.switch_row {
                row.add_css_class("lock-handoff");
            }
            if let Some(row) = &s.chip_row {
                row.add_css_class("lock-handoff");
            }
            for (name, chip, _) in &s.user_chips {
                ui::set_handoff(
                    chip,
                    Some(if Some(name.as_str()) == picked {
                        ui::Handoff::Picked
                    } else {
                        ui::Handoff::Dropped
                    }),
                );
            }
            // Nothing typed from here on lands anywhere useful.
            s.entry.set_sensitive(false);
        }
        // The switch is fire-and-forget: it can fail, and even when it works
        // this surface is still here afterwards. Arm the way back now, while
        // we know we faded something out.
        let restore = self.clone();
        glib::timeout_add_local_once(handoff() + HANDOFF_RECOVER, move || restore.end_handoff());
        handoff()
    }

    /// Undo [`begin_handoff`]: card back, chips back, typing allowed again.
    /// Fires on a timer rather than on the switch failing, because the common
    /// case isn't failure — it's the surface being returned to later.
    pub fn end_handoff(&self) {
        for s in self.inner.borrow().iter() {
            s.card.remove_css_class("lock-handoff");
            s.status_pill.root.remove_css_class("lock-handoff");
            s.sessions.pill.remove_css_class("lock-handoff");
            if let Some(row) = &s.switch_row {
                row.remove_css_class("lock-handoff");
            }
            if let Some(row) = &s.chip_row {
                row.remove_css_class("lock-handoff");
            }
            for (_, chip, _) in &s.user_chips {
                ui::set_handoff(chip, None);
            }
            s.entry.set_sensitive(true);
        }
        self.set_status("", Tone::Info);
        // Desensitizing dropped the caret; nothing would take typing otherwise.
        self.focus_entry();
    }

    /// Wrong password: shake every card (CSS keyframe re-trigger).
    pub fn shake(&self) {
        for s in self.inner.borrow().iter() {
            s.field.flash_reject();
            ui::shake(&s.card);
        }
    }

    /// Auth accepted — green flash while the unlock request goes out.
    pub fn flash_success(&self) {
        for s in self.inner.borrow().iter() {
            ui::set_success(&s.card, true);
            s.entry.set_sensitive(false);
        }
    }

    /// Drive the face indicator on every surface.
    ///
    /// `state` is a CSS class rather than an enum of drawing instructions, so
    /// the whole visual vocabulary lives in the stylesheet and this stays a
    /// state broadcast.
    /// Shown on the built-in panel only. The camera is above that screen and
    /// no other, so a pill on an external monitor asks the user to look away
    /// from the sensor reading their face. On a machine with no internal
    /// panel there is nothing to prefer, so every surface gets it.
    pub fn show_face(&self, state: Option<ui::FaceState>, label: &str) {
        let visible = state.is_some();
        let surfaces = self.inner.borrow();
        let has_internal = surfaces.iter().any(|s| s.internal);
        for s in surfaces.iter() {
            if has_internal && !s.internal {
                s.face_pill.set_visible(false);
                continue;
            }
            let arriving = visible && !s.face_pill.is_visible();
            s.face_pill.set_visible(visible);
            if !visible {
                ui::set_face_enter(&s.face_wrap, false);
                continue;
            }
            if arriving {
                // Re-added on the next main-loop turn so the style actually
                // recomputes between removal and addition; adding it back in
                // the same frame would not restart the animation.
                ui::set_face_enter(&s.face_wrap, false);
                let wrap = s.face_wrap.clone();
                glib::idle_add_local_once(move || {
                    ui::set_face_enter(&wrap, true);
                });
            }
            s.face_label.set_label(label);
            ui::set_face_state(&s.face_ring, Some(&s.face_pill), state);
        }
    }

    /// The reader armed, or stood down.
    ///
    /// Lights the mark inside the field, starts the field's pulse, and swaps
    /// the caption's resting sentence for one that names the reader. Nothing
    /// here changes an allocation.
    pub fn set_fp_armed(&self, armed: bool) {
        if self.fp_armed.replace(armed) == armed {
            return;
        }
        for s in self.inner.borrow().iter() {
            s.field.set_fp_armed(armed);
        }
        if armed {
            breathe(&self.inner, &self.breath);
        } else {
            self.breath.cancel();
            if self.breath.still.replace(false) {
                for s in self.inner.borrow().iter() {
                    s.field.set_fp_still(false);
                }
            }
        }
        self.refresh_resting();
    }

    /// Something the reader said about the last touch. Holds the caption for
    /// a beat, then the resting sentence comes back on its own.
    pub fn fp_hint(&self, text: &str) {
        for s in self.inner.borrow().iter() {
            s.caption.hint(text);
        }
    }

    /// Preview helper: pre-populate the entry text so visual harnesses can
    /// inspect the typing state (password dots + inline submit arrow).
    pub fn set_entry_text(&self, text: &str) {
        for s in self.inner.borrow().iter() {
            s.entry.set_text(text);
            s.entry.set_position(-1);
        }
    }

    /// Put the caret back in the password entry — on the surface the
    /// compositor considers focused, if any.
    pub fn focus_entry(&self) {
        let surfaces = self.inner.borrow();
        // Prefer the window that actually has compositor focus.
        for s in surfaces.iter() {
            if s.window.is_active() {
                s.entry.grab_focus();
                return;
            }
        }
        if let Some(s) = surfaces.first() {
            s.entry.grab_focus();
        }
    }
}

/// Sentence-case a localised date string ("måndag 14 december" → "Måndag 14 december").
fn sentence_case(s: &str) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().collect();
    out.push_str(chars.as_str());
    out
}

/// What the password field says while it is empty: the lock's "Password",
/// or on the greeter whose it is, since the card itself names nobody.
fn placeholder(greeter: bool, user: &str) -> String {
    if greeter && !user.is_empty() {
        format!("Password for {user}")
    } else {
        "Password".to_string()
    }
}

/// Clear `row` and (re)build one greeter button per user, wiring each to the
/// shared select callback. Returns the (name, button) handles so the surface
/// can move the selection. Shared by the initial `build_content` and the
/// async `set_user_chips` refill.
///
/// Whether the row is on screen is decided once, by `build_content`, and is
/// deliberately not this function's business — see `set_user_chips`.
fn fill_chip_row(
    track: &gtk4::Box,
    users: &[UserChip],
    active: &str,
    on_select: &OnUserSelect,
) -> Vec<(String, gtk4::Button, gtk4::Widget)> {
    while let Some(child) = track.first_child() {
        track.remove(&child);
    }
    let mut chips = Vec::with_capacity(users.len());
    for u in users {
        let (chip, avatar) = user_button(u, u.user == active);
        let cb = on_select.clone();
        let name = u.user.clone();
        chip.connect_clicked(move |_| {
            if let Some(cb) = cb.borrow().clone() {
                cb(name.clone());
            }
        });
        track.append(&chip);
        chips.push((u.user.clone(), chip, avatar));
    }
    chips
}

/// One user segment inside the greeter's glass capsule: avatar (with active
/// ring and presence dot) and username. Uses the bar's segmented control so
/// selection reads as a quiet glass fill rather than a solid accent block.
fn user_button(u: &UserChip, active: bool) -> (gtk4::Button, gtk4::Widget) {
    let content = ui::hbox(2);
    content.set_valign(gtk4::Align::Center);
    let avatar = ui::avatar(&u.user, u.icon.as_deref(), CHIP_AVATAR_SIZE, u.logged_in);
    ui::set_avatar_active(&avatar, active);
    content.append(&avatar);
    content.append(&gtk4::Label::new(Some(&u.user)));
    let btn = gtk4::Button::builder().child(&content).build();
    ui::segment::adopt(&btn, true);
    btn.add_css_class("lock-user");
    if u.logged_in {
        btn.set_tooltip_text(Some("Signed in: resumes the running session"));
    }
    ui::set_selection(
        &btn,
        if active {
            ui::Selection::Focused
        } else {
            ui::Selection::Idle
        },
    );
    (btn, avatar)
}

/// Lock-mode "Switch user" glass capsule — jumps to a greeter instead of
/// offering direct user targets.
///
/// Hosted inside a thin liquid-glass capsule (`ui::Card::Thin`), matching the
/// greeter's user capsule in the same slot below the card. Uses a flat inner
/// button (transparent at rest, hover overlay on pointer) so the capsule reads
/// as one seamless piece of glass rather than a box inside a box.
fn build_switch_capsule(set: &SurfaceSet) -> gtk4::Box {
    let capsule = ui::hbox(0);
    capsule.set_halign(gtk4::Align::Center);
    ui::card::adopt(&capsule, ui::Card::Thin);
    capsule.add_css_class("lock-switch-user");
    let content = ui::hbox(3);
    content.set_valign(gtk4::Align::Center);
    let icon = ui::text(icons::SWITCH_USER, ui::Text::Label, ui::Tone::Muted);
    ui::glyph::adopt(&icon, ui::Text::Label, ui::Tone::Muted);
    let label = ui::text("Switch user", ui::Text::Label, ui::Tone::Fg);
    content.append(&icon);
    content.append(&label);
    let btn = ui::button_with(
        ui::Face::Child(content.upcast_ref()),
        ui::Kind::Flat,
        ui::Size::Small,
    );
    btn.add_css_class("lock-switch-btn");
    let set = set.clone();
    btn.connect_clicked(move |_| {
        set.set_status("Switching\u{2026}", Tone::Info);
        let delay = set.begin_handoff(None);
        glib::timeout_add_local_once(delay, switch_user::to_greeter);
    });
    capsule.append(&btn);
    capsule
}

#[cfg(test)]
mod tests {
    use super::*;

    // GTK re-sends a motion at the pointer's last place whenever the card's
    // layout changes (the clock at every minute, the sessions line): that is
    // not someone at the machine, and it used to power the blanked screens
    // back on and keep the fingerprint pulse breathing all night.
    #[test]
    fn a_motion_where_the_pointer_already_is_is_not_input() {
        let moved = PointerMoved::default();
        moved.entered(300.0, 300.0);
        assert!(
            !moved.check(300.0, 300.0),
            "the compositor's motion after enter"
        );
        assert!(!moved.check(300.0, 300.0), "GTK's motion after a relayout");
        assert!(!moved.check(300.3, 299.8), "less than half a pixel");
        assert!(moved.check(305.0, 300.0), "the mouse moved");
        assert!(!moved.check(305.0, 300.0), "and stopped");
        assert!(moved.check(305.0, 290.0));
    }

    #[test]
    fn the_first_motion_without_an_enter_counts() {
        let moved = PointerMoved::default();
        assert!(moved.check(10.0, 10.0));
        assert!(!moved.check(10.0, 10.0));
    }

    #[test]
    fn leaving_forgets_the_place() {
        let moved = PointerMoved::default();
        moved.entered(10.0, 10.0);
        moved.left();
        assert!(
            moved.check(10.0, 10.0),
            "back over the card at the same place"
        );
    }

    fn item(id: &str, severity: Severity) -> StatusItem {
        StatusItem {
            source: "claude",
            id: id.into(),
            severity,
            title: "[norban] a customer's name".into(),
            detail: None,
            since: None,
        }
    }

    #[test]
    fn the_line_counts_and_never_names() {
        let items = [
            item("1", Severity::Attention),
            item("2", Severity::Active),
            item("3", Severity::Active),
            item("4", Severity::Info),
        ];
        assert_eq!(
            session_line(&items),
            Some((true, "1 waiting for you \u{00B7} 2 working".into()))
        );
    }

    #[test]
    fn working_alone_has_no_dot() {
        assert_eq!(
            session_line(&[item("1", Severity::Active)]),
            Some((false, "1 working".into()))
        );
    }

    #[test]
    fn idle_sessions_leave_the_line_empty() {
        assert_eq!(session_line(&[item("1", Severity::Info)]), None);
        assert_eq!(session_line(&[]), None);
    }

    #[test]
    fn sentence_case_capitalises_leading_unicode_letter() {
        assert_eq!(sentence_case("måndag 14 december"), "Måndag 14 december");
        assert_eq!(sentence_case("ånd"), "Ånd");
        assert_eq!(sentence_case(""), "");
    }
}
