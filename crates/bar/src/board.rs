//! The board — four-bay cross-task instrument, middle segment of the
//! bar's right track (docs/BAR_VISION.md, increment 3).
//!
//! Replaces the per-output task pill: one fixed bay per task 1-4,
//! identical on every output, so the whole cross-task picture is one
//! glance. Position encodes task, each bay draws its numeral, hue only
//! reinforces (vision P3) — every state stays distinct under grayscale:
//! socket = the lowest fill, working = mid fill, waiting = bright hue fill,
//! stopped = near-off dot, stale = amber hollow OFF-flag. Motion is
//! onset-only (P2): one SlideBin nudge when a bay turns unacked-waiting,
//! then static rest; escalation at 10 min is a static luminance step.
//!
//! Hidden by default since 2026-08-12: the bays were not earning their
//! width. The widget is still built, so nothing else in the bar had to
//! change; the Bar tab's Task board switch (`bar.board`, followed in
//! `lib.rs`) shows it. The accent ripple it
//! used to stamp is gone with the bar's task hue.
//!
//! Bay click opens the read-layer task popover (`popover.rs`, vision
//! increment 8); the old direct task-find/task-rename click bindings live
//! there as footer actions.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk4::prelude::*;

use super::popover::TaskPopover;
use swaypplet_base_core::sway::ipc::SwayService;
use swaypplet_system::task_state::{
    Activity, SessionState, TaskSnapshot, TaskState, TaskStateService, task_of_name,
};
use swaypplet_ui::ui;
use swaypplet_ui::{anim, anim::SlideBin};

/// Age chip appears once a wait is no longer a blip.
const CHIP_AFTER: Duration = Duration::from_secs(2 * 60);
/// Unacked past this earns the static luminance tier step (owner
/// decision 1: never a loop).
const OVERDUE_AFTER: Duration = Duration::from_secs(10 * 60);

// ── View model ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum BayState {
    #[default]
    Socket,
    Working,
    /// Halted on a permission prompt: the top of the ladder, because it
    /// is the only state where the session cannot continue without the
    /// owner and the answer takes two seconds.
    Blocked,
    Waiting {
        acked: bool,
        overdue: bool,
    },
    Stopped,
    Stale,
}

/// Everything one bay shows, comparable so no-op refreshes (sway fires
/// per keystroke on title changes) skip the widget update — and so the
/// unacked *onset* is a detectable edge for the nudge.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct BayView {
    state: BayState,
    /// Age chip text; `None` below the 2 min threshold.
    chip: Option<String>,
    /// `N/M` fraction for the bottom fill; single-session tasks only.
    fill: Option<(u32, u32)>,
    /// This output's visible workspace belongs to this bay's task.
    local: bool,
    tooltip: String,
}

impl BayView {
    /// Drives the onset nudge: both states that want the owner qualify,
    /// and a blocked bay always does (a permission prompt has no acked
    /// tier — answering it is the acknowledgment).
    fn is_unacked(&self) -> bool {
        matches!(
            self.state,
            BayState::Blocked | BayState::Waiting { acked: false, .. }
        )
    }
}

/// The bay component's state (`ui::bay`). Blocked rides the same
/// solid-hue fill as an unacked wait; the marker glyph is what separates
/// them, per the shape rule below.
fn ui_state(state: BayState) -> ui::BayState {
    match state {
        BayState::Socket => ui::BayState::Socket,
        BayState::Working => ui::BayState::Working,
        BayState::Blocked => ui::BayState::Blocked,
        BayState::Waiting { acked, overdue } => ui::BayState::Waiting { acked, overdue },
        BayState::Stopped => ui::BayState::Stopped,
        BayState::Stale => ui::BayState::Stale,
    }
}

#[cfg(test)]
fn state_classes(state: BayState) -> &'static [&'static str] {
    ui_state(state).classes()
}

/// Shape channel beside the numeral: states whose CSS box (border/fill)
/// alone would not survive grayscale get a glyph. Stale's hollow ring
/// marks "data invalid", never a live filled state (P9).
fn state_marker(state: BayState) -> &'static str {
    match state {
        BayState::Blocked => "!",
        BayState::Stopped => "·",
        BayState::Stale => "○",
        _ => "",
    }
}

/// Collapse a task's sessions into one bay: waiting outranks everything
/// (that is the state that needs the owner), then stale (a lying bay is
/// worse than a busy one, P9), then working, then stopped.
fn bay_view(n: u8, task: &TaskState, local: bool, now: SystemTime) -> BayView {
    // Blocked and waiting share the chip and the fill: both are "wants
    // you", and the age of a stuck permission prompt is as worth knowing
    // as the age of a finished turn.
    let waiting: Vec<&SessionState> = task
        .sessions
        .iter()
        .filter(|s| s.activity.wants_owner())
        .collect();
    let any = |a: Activity| task.sessions.iter().any(|s| s.activity == a);
    let state = if any(Activity::Blocked) {
        BayState::Blocked
    } else if !waiting.is_empty() {
        BayState::Waiting {
            acked: waiting.iter().all(|s| s.acked),
            overdue: waiting
                .iter()
                .filter(|s| !s.acked)
                .map(|s| session_age(s, now))
                .max()
                .is_some_and(|age| age >= OVERDUE_AFTER),
        }
    } else if any(Activity::Stale) {
        BayState::Stale
    } else if any(Activity::Working) {
        BayState::Working
    } else if !task.sessions.is_empty() {
        BayState::Stopped
    } else {
        BayState::Socket
    };
    BayView {
        state,
        // Oldest wait owns the chip; it stays after ack (stand-down table).
        chip: waiting
            .iter()
            .map(|s| session_age(s, now))
            .max()
            .and_then(chip_label),
        fill: match task.sessions.as_slice() {
            [s] => s.progress.as_ref().and_then(|p| p.fraction),
            _ => None,
        },
        local,
        tooltip: tooltip(n, task),
    }
}

/// A missing or future mtime (suspend skew) counts as age zero, matching
/// the service's age-timer rule. Shared with the decision slot.
pub(crate) fn session_age(s: &SessionState, now: SystemTime) -> Duration {
    s.status_mtime
        .and_then(|m| now.duration_since(m).ok())
        .unwrap_or(Duration::ZERO)
}

/// `None` below the 2 min threshold. Shared with the decision slot.
pub(crate) fn chip_label(age: Duration) -> Option<String> {
    (age >= CHIP_AFTER)
        .then(|| swaypplet_base_core::fmt::hm(age.as_secs(), swaypplet_base_core::fmt::Hm::Largest))
}

fn tooltip(n: u8, task: &TaskState) -> String {
    let mut lines = vec![match &task.manual {
        Some(manual) => format!("Task {n} · {manual}"),
        None => format!("Task {n}"),
    }];
    for s in &task.sessions {
        lines.push(match &s.progress {
            Some(p) => format!("{} · {}", s.desc, p.raw),
            None => s.desc.clone(),
        });
    }
    lines.join("\n")
}

// ── Widgets ─────────────────────────────────────────────────────────────

/// `output` is this bar's sway output name (gdk connector); `bar_root`
/// receives the bar-taskN accent class.
pub fn build(
    sway: &Rc<SwayService>,
    tasks: &Rc<TaskStateService>,
    output: Option<String>,
    bar_root: &impl IsA<gtk4::Widget>,
) -> gtk4::Box {
    let read: Read = {
        let tasks = tasks.clone();
        Rc::new(move || (tasks.snapshot(), tasks.skew_boundary()))
    };
    let local = {
        let sway = sway.clone();
        move || local_task(output.as_deref(), &sway)
    };
    let (board, refresh) = bays_board(read, local, bar_root);
    {
        let refresh = refresh.clone();
        sway.changes().watch(&board, move |_| refresh());
    }
    tasks.changes().watch(&board, move |_| refresh());
    board
}

/// The tasks' state, and the suspend boundary their ages are read against.
type Read = Rc<dyn Fn() -> (TaskSnapshot, Option<SystemTime>)>;

/// The bays, and what brings them up to date: the caller calls it on every
/// change. `local` says which task this screen shows.
fn bays_board(
    read: Read,
    local: impl Fn() -> Option<u8> + 'static,
    bar_root: &impl IsA<gtk4::Widget>,
) -> (gtk4::Box, Rc<dyn Fn()>) {
    let board = ui::hbox(1);
    board.add_css_class("bar-board");
    board.add_css_class("bar-seg");
    ui::segment::adopt(&board, false);
    let bays: Vec<Bay> = (1..=4).map(Bay::new).collect();
    for (i, bay) in bays.iter().enumerate() {
        board.append(&bay.button);
        let n = i as u8 + 1;
        let read = read.clone();
        let popover = bay.popover.clone();
        bay.button.connect_clicked(move |_| {
            let (snapshot, skew) = read();
            popover.open(snapshot.task(n), skew);
        });
    }
    // The services' slots hold the refresh until the board is disposed (a
    // test holds it longer), so it holds the bays weakly; the board owns
    // them, through a handler of its own.
    let bays = Rc::new(RefCell::new(bays));
    {
        let bays = bays.clone();
        board.connect_destroy(move |_| bays.borrow_mut().clear());
    }

    let refresh: Rc<dyn Fn()> = {
        let bays = Rc::downgrade(&bays);
        let root = bar_root.upcast_ref::<gtk4::Widget>().downgrade();
        Rc::new(move || {
            let Some(bays) = bays.upgrade() else {
                return;
            };
            let local = local();
            if let Some(root) = root.upgrade() {
                apply_accent(&root, local);
            }
            let (snapshot, skew) = read();
            let now = SystemTime::now();
            for (i, bay) in bays.borrow().iter().enumerate() {
                let n = i as u8 + 1;
                bay.apply(bay_view(n, snapshot.task(n), local == Some(n), now));
                bay.popover.refresh_if_open(snapshot.task(n), skew);
            }
        })
    };

    refresh();
    (board, refresh)
}

/// 1–4 when this output's visible workspace belongs to a task.
fn local_task(output: Option<&str>, sway: &SwayService) -> Option<u8> {
    output
        .and_then(|out| {
            sway.snapshot()
                .workspaces
                .into_iter()
                .find(|w| w.visible && w.output == out)
        })
        .and_then(|w| task_of_name(&w.name))
}

/// Was the accent ripple: stamped bar-task1..4 on the bar root so the right
/// track's band lane took the local task's hue. The hue was removed from the
/// bar on 2026-08-12 and style.css no longer defines those selectors, so this
/// is a no-op kept only to leave the call sites and the local-task plumbing
/// intact while the board is hidden.
fn apply_accent(_root: &gtk4::Widget, _task: Option<u8>) {}

struct Bay {
    button: gtk4::Button,
    popover: TaskPopover,
    slide: SlideBin,
    marker: gtk4::Label,
    chip_reveal: gtk4::Revealer,
    chip: gtk4::Label,
    fill: gtk4::DrawingArea,
    /// Fraction the draw func paints; eased toward the model's value.
    fill_shown: anim::Tween,
    /// `None` until the first apply, so startup styling never reads as an
    /// onset (no nudge for a wait that predates the bar).
    cache: RefCell<Option<BayView>>,
}

impl Bay {
    fn new(n: u8) -> Self {
        let marker = gtk4::Label::builder()
            .css_classes(["bar-bay-marker"])
            .visible(false)
            .build();
        ui::set_text_style(&marker, ui::Text::Caption, ui::Tone::Fg);
        let numeral = gtk4::Label::new(Some(&n.to_string()));
        // Waiting-age chip: revealed at the 2 min threshold, ticks 1/min
        // while a session waits (boundary-aimed timer in task_state.rs).
        let chip = ui::bay_chip();
        ui::set_numeric(&chip, true);
        chip.add_css_class("bar-bay-chip");
        let chip_reveal = ui::revealer(
            gtk4::RevealerTransitionType::Crossfade,
            swaypplet_tokens::motion::EXPAND,
        );
        chip_reveal.set_child(Some(&chip));
        let content = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .halign(gtk4::Align::Center)
            .build();
        content.append(&marker);
        content.append(&numeral);
        content.append(&chip_reveal);

        let fill_shown = anim::Tween::default();
        // Bottom 2 px N/M progress track, inset clear of any local ring.
        let fill = gtk4::DrawingArea::builder()
            .content_height(2)
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::End)
            .css_classes(["bar-bay-fill"])
            .visible(false)
            .build();
        ui::set_tone(&fill, ui::Tone::Faint);
        {
            let shown = fill_shown.clone();
            fill.set_draw_func(move |area, cr, w, h| {
                let f = shown.value().clamp(0.0, 1.0);
                if f <= 0.0 {
                    return;
                }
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
                let c = area.color();
                // Faint full-width track under the filled fraction so N/M
                // reads immediately as progress rather than a stray underline.
                cr.set_source_rgba(
                    c.red().into(),
                    c.green().into(),
                    c.blue().into(),
                    f64::from(c.alpha()) * 0.30,
                );
                pill(cr, w);
                let _ = cr.fill();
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

        let overlay = gtk4::Overlay::builder().child(&content).build();
        overlay.add_overlay(&fill);
        let slide = SlideBin::new();
        slide.set_child(&overlay);

        let button = ui::bay(&slide, n as usize);
        button.add_css_class("bar-bay");
        let popover = TaskPopover::new(&button, n);

        Self {
            button,
            popover,
            slide,
            marker,
            chip_reveal,
            chip,
            fill,
            fill_shown,
            cache: RefCell::new(None),
        }
    }

    fn apply(&self, view: BayView) {
        let mut cache = self.cache.borrow_mut();
        if cache.as_ref() == Some(&view) {
            return;
        }
        let onset = matches!(&*cache, Some(prev) if view.is_unacked() && !prev.is_unacked());

        ui::set_bay_state(&self.button, ui_state(view.state), view.local);

        let marker = state_marker(view.state);
        self.marker.set_text(marker);
        self.marker.set_visible(!marker.is_empty());

        if let Some(text) = &view.chip {
            self.chip.set_text(text);
        }
        self.chip_reveal.set_reveal_child(view.chip.is_some());

        self.fill.set_visible(view.fill.is_some());
        let target = view
            .fill
            .map_or(0.0, |(n, m)| f64::from(n) / f64::from(m).max(1.0));
        self.animate_fill(target);

        self.button.set_tooltip_text(Some(&view.tooltip));
        if onset {
            anim::nudge(&self.slide);
        }
        *cache = Some(view);
    }

    /// Ease the drawn fraction toward `target` over the move token; reduced
    /// motion jumps (all states are statically distinct).
    fn animate_fill(&self, target: f64) {
        let fill = self.fill.clone();
        self.fill_shown
            .to(target, swaypplet_tokens::motion::MOVE, move || {
                fill.queue_draw()
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(
        activity: Activity,
        acked: bool,
        age: Option<Duration>,
        now: SystemTime,
    ) -> SessionState {
        SessionState {
            pid: 1,
            desc: "fix flaky auth retry".into(),
            activity,
            progress: None,
            workspace: "5:t2a".into(),
            status_mtime: age.map(|a| now - a),
            acked,
        }
    }

    fn task_of(sessions: Vec<SessionState>) -> TaskState {
        TaskState {
            sessions,
            manual: None,
        }
    }

    /// The services outlive a bar unplugged with its output and keep its
    /// refresh: that must not keep the bays.
    #[test]
    fn a_dropped_board_is_freed_while_its_refresh_lives_on() {
        swaypplet_ui::gtk_test::run("board freed", || {
            let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            let now = SystemTime::now();
            let mut snapshot = TaskSnapshot::default();
            snapshot.tasks[1] = task_of(vec![session(
                Activity::Waiting,
                false,
                Some(Duration::from_secs(300)),
                now,
            )]);
            let (board, refresh) =
                bays_board(Rc::new(move || (snapshot.clone(), None)), || Some(2), &root);
            refresh();
            swaypplet_ui::gtk_test::assert_freed("board", board);
            refresh();
        });
    }

    /// The board built from the services, as each bar builds it: dropped,
    /// it takes its subscriptions to them along.
    #[test]
    fn a_dropped_board_leaves_the_services_as_it_found_them() {
        swaypplet_ui::gtk_test::run("board subscriptions", || {
            let sway = SwayService::fixture(Default::default());
            let tasks = TaskStateService::fixture(&sway, TaskSnapshot::default());
            let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            let board = build(&sway, &tasks, Some("eDP-1".into()), &root);
            assert_eq!((sway.changes().len(), tasks.changes().len()), (1, 1));
            swaypplet_ui::gtk_test::assert_freed("board", board);
            assert_eq!((sway.changes().len(), tasks.changes().len()), (0, 0));
            sway.changes().fire();
            tasks.changes().fire();
        });
    }

    #[test]
    fn empty_bay_is_a_socket() {
        let now = SystemTime::now();
        let view = bay_view(1, &TaskState::default(), false, now);
        assert_eq!(view.state, BayState::Socket);
        assert_eq!(view.chip, None);
        assert_eq!(view.fill, None);
    }

    #[test]
    fn blocked_outranks_every_other_state_and_carries_the_marker() {
        let now = SystemTime::now();
        let task = task_of(vec![
            session(Activity::Working, false, None, now),
            session(Activity::Waiting, false, Some(Duration::from_secs(60)), now),
            session(Activity::Blocked, false, Some(Duration::ZERO), now),
        ]);
        let view = bay_view(1, &task, false, now);
        assert_eq!(view.state, BayState::Blocked);
        // Rides the unacked fill, separated by shape, and nudges on onset.
        assert_eq!(state_classes(view.state), ["waiting", "unacked", "blocked"]);
        assert_eq!(state_marker(view.state), "!");
        assert!(view.is_unacked());
    }

    #[test]
    fn a_blocked_session_still_earns_an_age_chip() {
        let now = SystemTime::now();
        let task = task_of(vec![session(
            Activity::Blocked,
            false,
            Some(Duration::from_secs(5 * 60)),
            now,
        )]);
        assert_eq!(bay_view(1, &task, false, now).chip, Some("5m".into()));
    }

    #[test]
    fn waiting_outranks_working_and_stale_outranks_stopped() {
        let now = SystemTime::now();
        let task = task_of(vec![
            session(Activity::Working, false, None, now),
            session(Activity::Waiting, false, Some(Duration::ZERO), now),
        ]);
        assert!(matches!(
            bay_view(1, &task, false, now).state,
            BayState::Waiting { acked: false, .. }
        ));

        let task = task_of(vec![
            session(Activity::Stopped, false, None, now),
            session(Activity::Stale, false, None, now),
        ]);
        assert_eq!(bay_view(1, &task, false, now).state, BayState::Stale);
        let task = task_of(vec![session(Activity::Stopped, false, None, now)]);
        assert_eq!(bay_view(1, &task, false, now).state, BayState::Stopped);
    }

    #[test]
    fn ack_needs_every_waiting_session() {
        let now = SystemTime::now();
        let task = task_of(vec![
            session(Activity::Waiting, true, Some(Duration::ZERO), now),
            session(Activity::Waiting, false, Some(Duration::ZERO), now),
        ]);
        assert!(bay_view(1, &task, false, now).is_unacked());
        let task = task_of(vec![session(
            Activity::Waiting,
            true,
            Some(Duration::ZERO),
            now,
        )]);
        assert!(!bay_view(1, &task, false, now).is_unacked());
    }

    #[test]
    fn overdue_steps_at_ten_minutes_unacked_only() {
        let now = SystemTime::now();
        let old = Some(Duration::from_secs(11 * 60));
        let task = task_of(vec![session(Activity::Waiting, false, old, now)]);
        assert_eq!(
            bay_view(1, &task, false, now).state,
            BayState::Waiting {
                acked: false,
                overdue: true
            }
        );
        // Ack drops the escalation with the luminance.
        let task = task_of(vec![session(Activity::Waiting, true, old, now)]);
        assert_eq!(
            bay_view(1, &task, false, now).state,
            BayState::Waiting {
                acked: true,
                overdue: false
            }
        );
    }

    #[test]
    fn chip_appears_at_two_minutes_and_survives_ack() {
        assert_eq!(chip_label(Duration::from_secs(90)), None);
        assert_eq!(chip_label(Duration::from_secs(12 * 60)), Some("12m".into()));
        assert_eq!(chip_label(Duration::from_secs(61 * 60)), Some("1h".into()));

        let now = SystemTime::now();
        let age = Some(Duration::from_secs(12 * 60));
        let task = task_of(vec![session(Activity::Waiting, true, age, now)]);
        assert_eq!(bay_view(1, &task, false, now).chip, Some("12m".into()));
    }

    #[test]
    fn fill_draws_only_for_single_session_tasks() {
        let now = SystemTime::now();
        let with_progress = |acked| {
            let mut s = session(Activity::Working, acked, None, now);
            s.progress = Some(swaypplet_system::task_state::Progress {
                raw: "1/5 ETA ~15m".into(),
                fraction: Some((1, 5)),
            });
            s
        };
        let task = task_of(vec![with_progress(false)]);
        assert_eq!(bay_view(1, &task, false, now).fill, Some((1, 5)));
        let task = task_of(vec![with_progress(false), with_progress(false)]);
        assert_eq!(bay_view(1, &task, false, now).fill, None);
    }

    #[test]
    fn every_state_keeps_a_grayscale_shape() {
        // Stopped and stale have no fill/border luminance of their own, so
        // they carry the shape glyph; stale is hollow, never filled (P9).
        assert_eq!(state_marker(BayState::Stopped), "·");
        assert_eq!(state_marker(BayState::Stale), "○");
        assert_eq!(state_marker(BayState::Socket), "");
        assert_eq!(
            state_classes(BayState::Waiting {
                acked: false,
                overdue: true
            }),
            &["waiting", "unacked", "overdue"]
        );
        assert_eq!(
            state_classes(BayState::Waiting {
                acked: true,
                overdue: false
            }),
            &["waiting"]
        );
    }
}
