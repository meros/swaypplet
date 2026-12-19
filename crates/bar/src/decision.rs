//! Decision slot — the bar's center occupant (docs/BAR_VISION.md,
//! increment 4).
//!
//! Empty at nominal, and empty means "nobody needs you". One occupant at
//! a time behind a GtkRevealer, priority-muxed: battery critical (red,
//! stand-down on charger connect) over the oldest unacknowledged waiting
//! session (task-hue dot + full 40-char settask description + age chip,
//! `+N` when more wait; stand-down on focus-ack, which TaskStateService
//! already computes) over nothing. Handover between occupants: the
//! outgoing collapses over the 200 ms structural scale, then the incoming
//! reveals — never a hard swap mid-air.
//!
//! Cadence: renders only on TaskStateService change (file/sway
//! transitions plus its 1/min waiting-age tick) and on the battery
//! segment's existing 30 s poll, which feeds this slot through
//! `set_battery` — no poll of its own. Charger connect therefore clears
//! within one battery poll; sysfs has no edge to subscribe to here.
//!
//! The one transient tenant (increment 5): volume/brightness OSD
//! interjections. `interject` overlays the standing occupant on a
//! crossfaded Stack page — never destroying it — with icon + eased
//! hairline + value, the hairline filling left-to-right off a full-width
//! track exactly like the standalone OSD's ProgressBar (`swaypplet_osd`);
//! repeated keypresses retarget the ease so they read as one continuous
//! sweep, and 1.5 s after the last press the slot yields back to
//! whatever the mux holds.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk4::prelude::*;

use crate::battery::CRITICAL_PCT;
use crate::board::{chip_label, session_age};
use swaypplet_system::task_state::{Activity, SessionState, TaskSnapshot, TaskStateService};
use swaypplet_system::{power, power::BatteryState};
use swaypplet_ui::anim;
use swaypplet_ui::ui;

/// settask caps descriptions at 40 chars; the slot shows all of them
/// (vision P5's one sanctioned exception) but never more.
const DESC_MAX_CHARS: i32 = 40;

/// OSD interjection: decay after the last keypress (matches the center
/// card's `OSD_TIMEOUT_MS`) and the per-press hairline ease.
const OSD_DECAY_MS: u64 = 1500;
const HAIRLINE_WIDTH: i32 = 64;

// ── View model ──────────────────────────────────────────────────────────

/// Battery reduced to what the mux needs, so the priority logic tests
/// without constructing a sysfs-backed `BatteryState`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BatteryView {
    critical: bool,
    /// "13% · 1h 5m" — % + time-to-empty per the vision's occupant 1.
    text: String,
}

impl BatteryView {
    fn read(bat: &BatteryState) -> Self {
        Self {
            critical: bat.capacity <= CRITICAL_PCT && !bat.charging,
            text: match power::time_to_empty_text(bat) {
                Some(t) => format!("{}% · {t}", bat.capacity),
                None => format!("{}%", bat.capacity),
            },
        }
    }
}

/// Who holds the slot. Comparable so a no-op refresh never re-animates,
/// and keyed so an in-place update (age tick) is distinguishable from a
/// handover (different occupant).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Occ {
    Battery {
        text: String,
    },
    Waiting {
        pid: i32,
        task: u8,
        desc: String,
        /// Workspace holding the waiting session, for click-to-jump.
        workspace: String,
        /// Halted on a permission prompt rather than finished. Swaps the
        /// dot for the board's `!` marker; nothing else differs, because
        /// the slot's job is the description either way.
        blocked: bool,
        /// Age chip and/or "+N more wait" suffix.
        meta: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OccKey {
    Battery,
    Waiting(i32),
}

impl Occ {
    fn key(&self) -> OccKey {
        match self {
            Occ::Battery { .. } => OccKey::Battery,
            Occ::Waiting { pid, .. } => OccKey::Waiting(*pid),
        }
    }
}

/// The priority mux: battery critical, then the oldest unacknowledged
/// waiting session, then empty. Acked and non-waiting sessions never
/// occupy the slot — the board already shows them.
fn occupant(battery: Option<&BatteryView>, snap: &TaskSnapshot, now: SystemTime) -> Option<Occ> {
    if let Some(b) = battery.filter(|b| b.critical) {
        return Some(Occ::Battery {
            text: b.text.clone(),
        });
    }
    let waiting: Vec<(u8, &SessionState)> = snap
        .tasks
        .iter()
        .enumerate()
        .flat_map(|(i, t)| t.sessions.iter().map(move |s| (i as u8 + 1, s)))
        .filter(|(_, s)| s.activity.wants_owner() && !s.acked)
        .collect();
    // Blocked first: a permission prompt has the session stopped dead,
    // while a finished turn is waiting at the owner's pace. Within a
    // tier, oldest = earliest status mtime; a missing or future mtime
    // (suspend skew) counts as age zero, matching the service's age
    // rule. Pid tie-breaks for a stable pick.
    let (task, oldest) = waiting.iter().copied().min_by_key(|(_, s)| {
        (
            s.activity != Activity::Blocked,
            s.status_mtime.map_or(now, |m| m.min(now)),
            s.pid,
        )
    })?;
    let chip = chip_label(session_age(oldest, now));
    let more = (waiting.len() > 1).then(|| format!("+{}", waiting.len() - 1));
    Some(Occ::Waiting {
        pid: oldest.pid,
        task,
        desc: oldest.desc.clone(),
        workspace: oldest.workspace.clone(),
        blocked: oldest.activity == Activity::Blocked,
        meta: match (chip, more) {
            (Some(c), Some(m)) => Some(format!("{c} {m}")),
            (c, m) => c.or(m),
        },
    })
}

// ── Widget ──────────────────────────────────────────────────────────────

struct Inner {
    revealer: gtk4::Revealer,
    /// Occupant page under the interjection page; crossfade between them.
    stack: gtk4::Stack,
    root: gtk4::Box,
    dot: gtk4::Box,
    marker: gtk4::Label,
    text: gtk4::Label,
    meta: gtk4::Label,
    /// Workspace of the currently rendered waiting occupant, for click-to-jump.
    target_ws: RefCell<Option<String>>,
    /// The tasks' state, read on every refresh.
    tasks: Box<dyn Fn() -> TaskSnapshot>,
    battery: RefCell<Option<BatteryView>>,
    /// Occupant currently rendered in the slot (`None` = collapsed).
    shown: RefCell<Option<OccKey>>,
    /// Latest computed occupant; what the slot converges toward.
    desired: RefCell<Option<Occ>>,
    /// A collapse is in flight; its timeout applies `desired` when done.
    swapping: Cell<bool>,
    // ── OSD interjection (transient tenant) ─────────────────────────────
    osd_page: gtk4::Box,
    osd_icon: gtk4::Label,
    osd_text: gtk4::Label,
    hairline: gtk4::DrawingArea,
    /// Fraction the draw func paints; eased toward the latest keypress.
    hair_shown: anim::Tween,
    interjecting: Cell<bool>,
    decay: swaypplet_base_core::spawn::Timeout,
}

/// Cheap handle, owned by the bar window. The TaskStateService observer
/// is tied to the slot's widget and holds the slot weakly: the slot holds
/// that widget, so a strong hold would keep both for good.
#[derive(Clone)]
pub struct DecisionSlot {
    inner: Rc<Inner>,
}

impl DecisionSlot {
    pub fn build(tasks: &Rc<TaskStateService>) -> Self {
        let read = {
            let tasks = tasks.clone();
            move || tasks.snapshot()
        };
        let slot = Self::new(Box::new(read));
        let observer = slot.observer();
        tasks.changes().watch(slot.widget(), move |_| observer());
        slot
    }

    /// What the tasks' observer calls on a change.
    fn observer(&self) -> impl Fn() + 'static {
        let inner = Rc::downgrade(&self.inner);
        move || {
            if let Some(inner) = inner.upgrade() {
                DecisionSlot { inner }.refresh();
            }
        }
    }

    fn new(tasks: Box<dyn Fn() -> TaskSnapshot>) -> Self {
        // Precision 6 px geometric pip for waiting tasks; glyph marker for
        // blocked (`!`) and critical battery (`󰂃`).
        let dot = ui::dot(1);
        dot.set_visible(false);
        let marker = gtk4::Label::builder().visible(false).build();
        ui::set_weight(&marker, ui::Weight::Strong);
        let text = gtk4::Label::builder()
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .max_width_chars(DESC_MAX_CHARS)
            .build();
        // Waiting age + "+N more wait" suffix, centred vertically as an 18 px
        // tabular micro-pill inside the 28 px decision capsule.
        let meta = ui::badge("", ui::BadgeTone::Neutral);
        meta.set_valign(gtk4::Align::Center);
        ui::set_numeric(&meta, true);
        meta.set_visible(false);
        let root = ui::hbox(3);
        ui::segment::adopt_elevated(&root);
        root.add_css_class("bar-decision");
        root.append(&dot);
        root.append(&marker);
        root.append(&text);
        root.append(&meta);

        let target_ws: RefCell<Option<String>> = RefCell::new(None);

        // OSD interjection page: icon + pill-rounded hairline + value.
        // The same segment as the occupant, so the crossfade only swaps
        // content, not the pill.
        let osd_icon = gtk4::Label::builder()
            .css_classes(["bar-decision-osd-icon"])
            .build();
        let osd_text = gtk4::Label::builder()
            .css_classes(["bar-decision-osd-text"])
            .build();
        ui::set_text_style(&osd_text, ui::Text::Label, ui::Tone::Muted);
        swaypplet_ui::ui::set_numeric(&osd_text, true);
        let hair_shown = anim::Tween::default();
        let hairline = gtk4::DrawingArea::builder()
            .content_width(HAIRLINE_WIDTH)
            .content_height(4)
            .valign(gtk4::Align::Center)
            .build();
        // The draw func paints the pill-rounded track (a quarter of it) and
        // the fill from the meter's colour, the accent.
        ui::meter::adopt(&hairline);
        {
            let shown = hair_shown.clone();
            hairline.set_draw_func(move |area, cr, w, h| {
                let c = area.color();
                let (w, h) = (f64::from(w), f64::from(h));
                let r = h / 2.0;
                let pill = |cr: &gtk4::cairo::Context, len: f64| {
                    let len = len.max(h);
                    cr.new_sub_path();
                    cr.arc(
                        len - r,
                        r,
                        r,
                        -std::f64::consts::FRAC_PI_2,
                        std::f64::consts::FRAC_PI_2,
                    );
                    cr.arc(
                        r,
                        r,
                        r,
                        std::f64::consts::FRAC_PI_2,
                        3.0 * std::f64::consts::FRAC_PI_2,
                    );
                    cr.close_path();
                };
                // Dim full-width track under the fill.
                cr.set_source_rgba(
                    c.red().into(),
                    c.green().into(),
                    c.blue().into(),
                    f64::from(c.alpha()) * 0.25,
                );
                pill(cr, w);
                let _ = cr.fill();
                let f = shown.value().clamp(0.0, 1.0);
                if f <= 0.0 {
                    return;
                }
                // Left-anchored, like every other progress readout in the
                // codebase: the fill is a value on a track, and a value
                // that grows out of the middle reads as a meter, not a
                // level (the OSD uses a plain GtkProgressBar for this).
                cr.set_source_rgba(
                    c.red().into(),
                    c.green().into(),
                    c.blue().into(),
                    c.alpha().into(),
                );
                pill(cr, w * f);
                let _ = cr.fill();
            });
        }
        let osd_page = ui::hbox(3);
        ui::segment::adopt_elevated(&osd_page);
        osd_page.add_css_class("bar-decision");
        osd_page.append(&osd_icon);
        osd_page.append(&hairline);
        osd_page.append(&osd_text);

        // The interjection overlays the occupant without destroying it: a
        // Stack keeps both pages alive and crossfades at the 150 ms
        // sub-threshold scale.
        let stack = ui::page_stack(
            gtk4::StackTransitionType::Crossfade,
            swaypplet_tokens::motion::STATE,
        );
        stack.set_hhomogeneous(false);
        stack.add_child(&root);
        stack.add_child(&osd_page);

        // Crossfade, not a slide: the slot is the CenterBox's center
        // child, so its width change moves nothing beside it, and the
        // horizontal unfurl only drew attention to the OSD pill
        // assembling itself. Opacity in, opacity out.
        let revealer = ui::revealer(
            gtk4::RevealerTransitionType::Crossfade,
            swaypplet_tokens::motion::EXPAND,
        );
        revealer.set_child(Some(&stack));

        let slot = Self {
            inner: Rc::new(Inner {
                revealer,
                stack,
                root,
                dot,
                marker,
                text,
                meta,
                target_ws,
                tasks,
                battery: RefCell::new(None),
                shown: RefCell::new(None),
                desired: RefCell::new(None),
                swapping: Cell::new(false),
                osd_page,
                osd_icon,
                osd_text,
                hairline,
                hair_shown,
                interjecting: Cell::new(false),
                decay: swaypplet_base_core::spawn::Timeout::new(),
            }),
        };

        // Clicking a waiting occupant jumps straight to its workspace (the
        // same path the task popover and keybindings take). Weak hold so the
        // widget tree never keeps Inner alive.
        {
            let weak = Rc::downgrade(&slot.inner);
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                if let Some(inner) = weak.upgrade()
                    && let Some(ws) = inner.target_ws.borrow().as_deref()
                {
                    swaypplet_base_core::sway::ipc::run_command(&super::popover::focus_command(ws));
                }
            });
            slot.inner.root.add_controller(click);
        }

        slot.refresh();
        slot
    }

    pub fn widget(&self) -> &gtk4::Revealer {
        &self.inner.revealer
    }

    /// Battery input, fed from the battery segment's existing 30 s poll
    /// (`battery.rs`) — the slot adds no poll of its own.
    pub fn set_battery(&self, bat: &BatteryState) {
        *self.inner.battery.borrow_mut() = Some(BatteryView::read(bat));
        self.refresh();
    }

    fn refresh(&self) {
        let snap = (self.inner.tasks)();
        let occ = occupant(
            self.inner.battery.borrow().as_ref(),
            &snap,
            SystemTime::now(),
        );
        self.apply(occ);
    }

    fn apply(&self, occ: Option<Occ>) {
        let inner = &self.inner;
        let same = occ.as_ref().map(Occ::key) == *inner.shown.borrow();
        if same {
            // Same occupant: update in place (age tick, battery %) — no
            // handover motion for a sub-threshold change.
            if let Some(o) = &occ {
                self.render(o);
            }
            *inner.desired.borrow_mut() = occ;
            return;
        }
        *inner.desired.borrow_mut() = occ;
        if inner.interjecting.get() {
            // The transient tenant holds the slot; the handover runs at
            // yield time instead.
            return;
        }
        self.begin_swap();
    }

    /// OSD interjection (occupant 3, the only transient tenant): show
    /// icon + hairline + value over the standing occupant, retargeting
    /// the eased fraction on every keypress, and arm the 1.5 s decay.
    pub fn interject(&self, icon: &str, fraction: f64, text: &str) {
        let inner = &self.inner;
        inner.osd_icon.set_text(icon);
        inner.osd_text.set_text(text);
        self.animate_hairline(fraction);
        if !inner.interjecting.get() {
            inner.interjecting.set(true);
            inner.stack.set_visible_child(&inner.osd_page);
        }
        inner.revealer.set_reveal_child(true);
        let slot = self.clone();
        inner
            .decay
            .arm(Duration::from_millis(OSD_DECAY_MS), move || {
                slot.yield_back()
            });
    }

    /// Decay: hand the slot back to whatever the mux holds. The standing
    /// occupant was never destroyed, so yielding is a crossfade back (or
    /// a collapse when nobody needs the owner).
    fn yield_back(&self) {
        let inner = &self.inner;
        inner.interjecting.set(false);
        inner.stack.set_visible_child(&inner.root);
        let desired_key = inner.desired.borrow().as_ref().map(Occ::key);
        if desired_key == *inner.shown.borrow() {
            if desired_key.is_none() && !inner.swapping.get() {
                inner.revealer.set_reveal_child(false);
            }
        } else {
            // An occupant change arrived mid-interjection; run the
            // deferred handover now.
            self.begin_swap();
        }
    }

    /// Ease the hairline toward `target` over 150 ms so repeated
    /// keypresses read as one continuous sweep; reduced motion jumps.
    fn animate_hairline(&self, target: f64) {
        let hairline = self.inner.hairline.clone();
        self.inner
            .hair_shown
            .to(target, swaypplet_tokens::motion::STATE, move || {
                hairline.queue_draw()
            });
    }

    /// Handover: collapse the outgoing occupant over the structural
    /// 200 ms, then reveal whatever `desired` holds by the time the
    /// collapse ends (refreshes during the swap just retarget it).
    fn begin_swap(&self) {
        let inner = &self.inner;
        if inner.swapping.get() {
            return;
        }
        if inner.shown.borrow().is_none() {
            // Nothing on screen to collapse — reveal directly.
            self.finish_swap();
            return;
        }
        inner.swapping.set(true);
        inner.revealer.set_reveal_child(false);
        // The revealer's own length (motion: expand), as this session plays
        // it: Look → Motion and reduced motion shorten both together.
        let delay = anim::ms(swaypplet_tokens::motion::EXPAND) as u64;
        let slot = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(delay), move || {
            slot.inner.swapping.set(false);
            slot.finish_swap();
        });
    }

    fn finish_swap(&self) {
        let inner = &self.inner;
        let desired = inner.desired.borrow().clone();
        *inner.shown.borrow_mut() = desired.as_ref().map(Occ::key);
        if let Some(o) = &desired {
            self.render(o);
            inner.revealer.set_reveal_child(true);
        }
        // None: the slot stays collapsed — empty means "nobody needs you".
    }

    fn render(&self, occ: &Occ) {
        let inner = &self.inner;
        match occ {
            // Battery critical owns the slot in red: the one "act now".
            Occ::Battery { text } => {
                ui::set_danger(&inner.root, true);
                inner.root.set_cursor_from_name(None);
                *inner.target_ws.borrow_mut() = None;
                inner.dot.set_visible(false);
                ui::set_category(&inner.marker, 0);
                inner.marker.set_text("󰂃");
                inner.marker.set_visible(true);
                inner.text.set_text(text);
                inner.meta.set_visible(false);
            }
            Occ::Waiting {
                task,
                desc,
                workspace,
                blocked,
                meta,
                ..
            } => {
                ui::set_danger(&inner.root, false);
                let clickable = !workspace.is_empty();
                inner
                    .root
                    .set_cursor_from_name(clickable.then_some("pointer"));
                *inner.target_ws.borrow_mut() = clickable.then(|| workspace.clone());
                // Same marker vocabulary as the board bay, so the two
                // surfaces never disagree about what a glyph means.
                if *blocked {
                    inner.dot.set_visible(false);
                    inner.marker.set_text("!");
                    ui::set_category(&inner.marker, *task as usize);
                    inner.marker.set_visible(true);
                } else {
                    inner.marker.set_visible(false);
                    ui::set_dot_category(&inner.dot, *task as usize);
                    inner.dot.set_visible(true);
                }
                inner.text.set_text(desc);
                match meta {
                    Some(m) => {
                        inner.meta.set_text(m);
                        inner.meta.set_visible(true);
                    }
                    None => inner.meta.set_visible(false),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The task service outlives a bar unplugged with its output and keeps
    /// the slot's observer: that must not keep the slot's widgets.
    #[test]
    fn a_dropped_slot_is_freed_while_its_observer_lives_on() {
        swaypplet_ui::gtk_test::run("decision slot freed", || {
            let now = SystemTime::now();
            let mut snap = TaskSnapshot::default();
            snap.tasks[0].sessions = vec![waiting(1, false, Some(Duration::from_secs(60)), now)];
            let (widget, observer) = {
                let slot = DecisionSlot::new(Box::new(move || snap.clone()));
                (slot.widget().clone(), slot.observer())
            };
            swaypplet_ui::gtk_test::assert_freed("decision slot", widget);
            observer();
        });
    }

    fn waiting(pid: i32, acked: bool, age: Option<Duration>, now: SystemTime) -> SessionState {
        SessionState {
            pid,
            desc: format!("task for {pid}"),
            activity: Activity::Waiting,
            progress: None,
            workspace: "5:t2a".into(),
            status_mtime: age.map(|a| now - a),
            acked,
        }
    }

    fn battery(critical: bool) -> BatteryView {
        BatteryView {
            critical,
            text: "13% · 1h 5m".into(),
        }
    }

    #[test]
    fn a_dropped_slot_leaves_the_tasks_as_it_found_them() {
        swaypplet_ui::gtk_test::run("decision slot subscriptions", || {
            let sway = swaypplet_base_core::sway::ipc::SwayService::fixture(Default::default());
            let tasks = TaskStateService::fixture(&sway, TaskSnapshot::default());
            let widget = DecisionSlot::build(&tasks).widget().clone();
            assert_eq!(tasks.changes().len(), 1);
            swaypplet_ui::gtk_test::assert_freed("decision slot", widget);
            assert_eq!(tasks.changes().len(), 0);
        });
    }

    #[test]
    fn empty_when_nothing_needs_the_owner() {
        let now = SystemTime::now();
        assert_eq!(occupant(None, &TaskSnapshot::default(), now), None);
        // A healthy battery is not an occupant.
        assert_eq!(
            occupant(Some(&battery(false)), &TaskSnapshot::default(), now),
            None
        );
    }

    #[test]
    fn battery_critical_outranks_waiting() {
        let now = SystemTime::now();
        let mut snap = TaskSnapshot::default();
        snap.tasks[0].sessions = vec![waiting(1, false, Some(Duration::ZERO), now)];
        assert_eq!(
            occupant(Some(&battery(true)), &snap, now),
            Some(Occ::Battery {
                text: "13% · 1h 5m".into()
            })
        );
        // Charger connect (no longer critical) stands the battery down and
        // the waiting session takes the slot.
        assert!(matches!(
            occupant(Some(&battery(false)), &snap, now),
            Some(Occ::Waiting { pid: 1, .. })
        ));
    }

    #[test]
    fn oldest_unacked_wait_holds_the_slot_with_a_more_suffix() {
        let now = SystemTime::now();
        let mut snap = TaskSnapshot::default();
        snap.tasks[0].sessions = vec![waiting(1, false, Some(Duration::from_secs(60)), now)];
        snap.tasks[2].sessions = vec![
            waiting(2, false, Some(Duration::from_secs(12 * 60)), now),
            waiting(3, false, None, now), // no mtime = age zero, never oldest
        ];
        let occ = occupant(None, &snap, now).unwrap();
        assert_eq!(
            occ,
            Occ::Waiting {
                pid: 2,
                task: 3,
                desc: "task for 2".into(),
                workspace: "5:t2a".into(),
                blocked: false,
                meta: Some("12m +2".into()),
            }
        );
    }

    #[test]
    fn a_blocked_session_takes_the_slot_from_an_older_wait() {
        let now = SystemTime::now();
        let mut snap = TaskSnapshot::default();
        // An hour-old finished turn loses to a permission prompt that
        // landed seconds ago: one is stopped dead, the other is not.
        snap.tasks[0].sessions = vec![waiting(1, false, Some(Duration::from_secs(60 * 60)), now)];
        let mut prompt = waiting(2, false, Some(Duration::from_secs(5)), now);
        prompt.activity = Activity::Blocked;
        snap.tasks[1].sessions = vec![prompt];
        assert!(matches!(
            occupant(None, &snap, now),
            Some(Occ::Waiting {
                pid: 2,
                blocked: true,
                ..
            })
        ));
        // Battery critical still outranks it: nothing beats the machine
        // dying (priority 1, stand-down table).
        assert!(matches!(
            occupant(Some(&battery(true)), &snap, now),
            Some(Occ::Battery { .. })
        ));
    }

    #[test]
    fn meta_is_chip_or_suffix_alone_when_the_other_is_absent() {
        let now = SystemTime::now();
        // Young wait (< 2 min chip threshold), alone: no meta at all.
        let mut snap = TaskSnapshot::default();
        snap.tasks[0].sessions = vec![waiting(1, false, Some(Duration::from_secs(30)), now)];
        assert!(matches!(
            occupant(None, &snap, now),
            Some(Occ::Waiting { meta: None, .. })
        ));
        // Young wait with company: suffix only.
        snap.tasks[1].sessions = vec![waiting(2, false, Some(Duration::from_secs(10)), now)];
        assert!(matches!(
            occupant(None, &snap, now),
            Some(Occ::Waiting { meta: Some(m), .. }) if m == "+1"
        ));
    }

    #[test]
    fn acked_sessions_never_occupy_the_slot() {
        let now = SystemTime::now();
        let mut snap = TaskSnapshot::default();
        snap.tasks[0].sessions = vec![waiting(1, true, Some(Duration::from_secs(12 * 60)), now)];
        assert_eq!(occupant(None, &snap, now), None);

        // Two waiting, oldest acked: the younger unacked one owns the
        // slot with no suffix (the suffix counts unacked waits only).
        snap.tasks[1].sessions = vec![waiting(2, false, Some(Duration::from_secs(60)), now)];
        assert!(matches!(
            occupant(None, &snap, now),
            Some(Occ::Waiting {
                pid: 2,
                meta: None,
                ..
            })
        ));
    }

    #[test]
    fn future_mtime_counts_as_age_zero_for_oldest_pick() {
        let now = SystemTime::now();
        let mut snap = TaskSnapshot::default();
        let mut skewed = waiting(1, false, None, now);
        skewed.status_mtime = Some(now + Duration::from_secs(3600)); // suspend skew
        snap.tasks[0].sessions = vec![
            skewed,
            waiting(2, false, Some(Duration::from_secs(60)), now),
        ];
        assert!(matches!(
            occupant(None, &snap, now),
            Some(Occ::Waiting { pid: 2, .. })
        ));
    }
}
