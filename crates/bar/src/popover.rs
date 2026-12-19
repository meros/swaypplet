//! The read layer — one popover chassis for every bar mark
//! (docs/BAR_VISION.md, increment 8).
//!
//! Ambient marks stay glyph-quiet (P5); prose lives here, opened by click
//! and only by click — nothing on the bar is hover-gated (P8). Board bays
//! open the task section: full description, raw `N/M ETA` text,
//! per-session rows with status_mtime-derived durations (ages straddling
//! a detected suspend read approximate, "~9h"), and row activation (click
//! or Enter) focusing the session's workspace over the same sway::ipc path
//! as the keybindings. The task-find/task-rename actions the bay click
//! used to fire directly live on as footer buttons; their sway
//! keybindings are independent and unaffected. A last-message row appears
//! per session once the nixos-side Stop hook writes last-<pid>; without
//! the hook the row is simply absent. Battery and media marks reuse the
//! chassis with their own sections (`battery.rs`, `media.rs`).
//!
//! Cadence: content renders at open and, for the task section, on
//! TaskStateService change while open — no timer of its own.

use std::rc::Rc;
use std::time::SystemTime;

use gtk4::prelude::*;

use super::board::session_age;
use swaypplet_base_core::fmt::{Hm, hm};
use swaypplet_base_core::spawn::spawn_work;
use swaypplet_base_core::sway::ipc;
use swaypplet_base_core::sway::workspace::switch_command;
use swaypplet_system::task_state::{Activity, SessionState, TaskState, first_line, state_dir};
use swaypplet_ui::ui;

/// The shared chassis: a top-anchored popover whose child is the card.
/// The card lives on the child, not the popover node: popup surfaces sit
/// outside swayfx's layer_effects list, so there is no frost behind them
/// and the card is the solid one (`Card::Solid`: the card's radius and
/// border, the raised fill).
pub fn chassis(parent: &impl IsA<gtk4::Widget>) -> (gtk4::Popover, gtk4::Box) {
    let body = ui::vbox(3);
    ui::card::adopt(&body, ui::Card::Solid);
    body.add_css_class("bar-popover-body");
    let popover = ui::popover(&body, gtk4::PositionType::Top);
    popover.set_parent(parent);
    // set_parent without a container: the popover must be unparented when
    // the parent dies or GTK warns about a finalized widget with children.
    let weak = popover.downgrade();
    parent.connect_destroy(move |_| {
        if let Some(popover) = weak.upgrade() {
            popover.unparent();
        }
    });
    (popover, body)
}

/// A popover's heading: small, tracked uppercase overline above what it names.
pub fn title(text: &str) -> gtk4::Label {
    ui::overline(text, ui::Tone::Muted)
}

// ── Task section (board bays) ───────────────────────────────────────────

/// Cheap handle, cloned into the bay's click handler.
#[derive(Clone)]
pub struct TaskPopover {
    inner: Rc<Inner>,
}

struct Inner {
    n: u8,
    popover: gtk4::Popover,
    body: gtk4::Box,
}

impl TaskPopover {
    pub fn new(parent: &impl IsA<gtk4::Widget>, n: u8) -> Self {
        let (popover, body) = chassis(parent);
        Self {
            inner: Rc::new(Inner { n, popover, body }),
        }
    }

    pub fn open(&self, task: &TaskState, skew: Option<SystemTime>) {
        self.render(task, skew);
        self.inner.popover.popup();
    }

    /// Live refresh while open (TaskStateService change, including its
    /// 1/min waiting-age tick); closed popovers cost nothing.
    pub fn refresh_if_open(&self, task: &TaskState, skew: Option<SystemTime>) {
        if self.inner.popover.is_visible() {
            self.render(task, skew);
        }
    }

    fn render(&self, task: &TaskState, skew: Option<SystemTime>) {
        let body = &self.inner.body;
        ui::clear_children(&body);

        let title = match &task.manual {
            Some(manual) => format!("TASK {} · {manual}", self.inner.n),
            None => format!("TASK {}", self.inner.n),
        };
        let header = ui::hbox(2);
        header.append(&ui::dot(self.inner.n as usize));
        header.append(&self::title(&title));
        body.append(&header);

        if task.sessions.is_empty() {
            body.append(&ui::text("No session", ui::Text::Label, ui::Tone::Muted));
        } else {
            let now = SystemTime::now();
            let list = ui::list();
            for session in &task.sessions {
                list.append(&session_row(session, now, skew));
            }
            // Row activation (click or Enter) focuses the session's
            // workspace — the same act that acks the wait (P10).
            // The card is found from the list, not held: a handler inside
            // the card holding it would keep it, and the bay, forever.
            let targets: Vec<String> = task.sessions.iter().map(|s| s.workspace.clone()).collect();
            list.connect_row_activated(move |list, row| {
                if let Some(workspace) = targets.get(row.index() as usize) {
                    ipc::run_command(&focus_command(workspace));
                    close_card(list);
                }
            });
            body.append(&list);
        }

        let actions = ui::hbox(3);
        for (label, cmd) in [("Find", "task-find"), ("Rename", "task-rename")] {
            let btn = ui::button_with(ui::Face::Label(label), ui::Kind::Secondary, ui::Size::Small);
            btn.connect_clicked(move |btn| {
                close_card(btn);
                run_task_command(cmd);
            });
            actions.append(&btn);
        }
        body.append(&actions);
    }
}

/// Close the popover `inside` sits in.
pub fn close_card(inside: &impl IsA<gtk4::Widget>) {
    if let Some(popover) = inside
        .ancestor(gtk4::Popover::static_type())
        .and_downcast::<gtk4::Popover>()
    {
        popover.popdown();
    }
}

/// Session rows: click or Enter focuses the session's workspace.
fn session_row(s: &SessionState, now: SystemTime, skew: Option<SystemTime>) -> gtk4::ListBoxRow {
    let col = ui::vbox(1);
    let desc = ui::text(&s.desc, ui::Text::Body, ui::Tone::Fg);
    desc.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    desc.set_max_width_chars(44);
    col.append(&desc);
    col.append(&ui::text(
        &meta_line(s, now, skew),
        ui::Text::Caption,
        ui::Tone::Muted,
    ));
    // The last assistant message: present once the nixos-side Stop hook
    // writes last-<pid>, absent (and unmissed) until then.
    if let Some(msg) = last_message(s.pid) {
        let last = ui::text(&msg, ui::Text::Caption, ui::Tone::Faint);
        last.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        last.set_max_width_chars(44);
        col.append(&last);
    }
    ui::list_row(&col)
}

/// First line of the last assistant message, written by the nixos-side
/// Stop hook (vision increment 9, other repo). Absent file = absent row.
///
/// Nothing sweeps `last-<PID>`, so the directory holds one per session the
/// machine has ever run, and PIDs come back around. A file written before
/// its process started belongs to whoever held the number last, and
/// showing it would attribute a dead session's words to a live one — the
/// same failure the comm gate closes for descriptions (task_state.rs).
/// An unreadable start time leaves the file trusted, which is where this
/// stood before.
fn last_message(pid: i32) -> Option<String> {
    let path = state_dir().join(format!("last-{pid}"));
    let written = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
    if swaypplet_system::task_state::proc_start_time(pid).is_some_and(|start| written < start) {
        return None;
    }
    first_line(&path)
}

/// task-find / task-rename come from the nixos config's PATH; a machine
/// without them just logs. `status()` runs on a worker so the picker the
/// script opens can't block the bar, and the child gets reaped.
fn run_task_command(cmd: &'static str) {
    spawn_work(
        move || {
            std::process::Command::new(cmd)
                .status()
                .map_err(|e| e.to_string())
        },
        move |result| {
            if let Err(e) = result {
                log::warn!("bar popover: `{cmd}`: {e}");
            }
        },
    );
}

// ── Pure helpers (unit-tested below) ────────────────────────────────────

/// Same target resolution as the workspace buttons: numbered workspaces
/// switch by number, so the row and the keybinding land identically.
pub(crate) fn focus_command(name: &str) -> String {
    let num = name
        .split(':')
        .next()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(-1);
    switch_command(num, name)
}

/// One row's state line: activity + status_mtime age, raw progress text
/// appended verbatim (the popover is the prose surface for `N/M ETA`).
fn meta_line(s: &SessionState, now: SystemTime, skew: Option<SystemTime>) -> String {
    let state = match s.activity {
        Activity::Working => format!("working {}", age_text(s, now, skew)),
        // Named for what it wants, since the popover is the one surface
        // with room to say it.
        Activity::Blocked => format!("needs permission {}", age_text(s, now, skew)),
        Activity::Waiting => format!("waiting {}", age_text(s, now, skew)),
        Activity::Stopped => format!("stopped {}", age_text(s, now, skew)),
        // No age for an invalid write — dating it would lend it
        // credibility (P9).
        Activity::Stale => "status unknown".to_string(),
    };
    match &s.progress {
        Some(p) => format!("{state} · {}", p.raw),
        None => state,
    }
}

/// "~" marks ages that straddle a detected suspend: the mtime is
/// wall-clock, so slept hours count as waited hours and only an
/// approximate reading is honest.
fn age_text(s: &SessionState, now: SystemTime, skew: Option<SystemTime>) -> String {
    let approx = matches!((s.status_mtime, skew), (Some(m), Some(b)) if m < b);
    format!(
        "{}{}",
        if approx { "~" } else { "" },
        hm(session_age(s, now).as_secs(), Hm::Compact)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use swaypplet_system::task_state::Progress;

    fn session(activity: Activity, age: Option<Duration>, now: SystemTime) -> SessionState {
        SessionState {
            pid: 7,
            desc: "fix flaky auth retry".into(),
            activity,
            progress: None,
            workspace: "5:t2a".into(),
            status_mtime: age.map(|a| now - a),
            acked: false,
        }
    }

    #[test]
    fn meta_line_carries_state_age_and_raw_progress() {
        let now = SystemTime::now();
        let mut s = session(Activity::Working, Some(Duration::from_secs(12 * 60)), now);
        s.progress = Some(Progress {
            raw: "1/5 ETA ~15m".into(),
            fraction: Some((1, 5)),
        });
        assert_eq!(meta_line(&s, now, None), "working 12m · 1/5 ETA ~15m");

        let s = session(Activity::Waiting, Some(Duration::from_secs(30)), now);
        assert_eq!(meta_line(&s, now, None), "waiting <1m");

        // Stale carries no age (P9): dating an invalid write dresses it up.
        let s = session(Activity::Stale, Some(Duration::from_secs(600)), now);
        assert_eq!(meta_line(&s, now, None), "status unknown");
    }

    #[test]
    fn suspend_skewed_ages_read_approximate() {
        let now = SystemTime::now();
        // Status written before the detected suspend: the age straddles it.
        let s = session(Activity::Waiting, Some(Duration::from_secs(9 * 3600)), now);
        let boundary = Some(now - Duration::from_secs(3600));
        assert_eq!(meta_line(&s, now, boundary), "waiting ~9h");
        // Written after the last suspend: the age is clean.
        let s = session(Activity::Waiting, Some(Duration::from_secs(60)), now);
        assert_eq!(meta_line(&s, now, boundary), "waiting 1m");
        // No suspend ever detected: never approximate.
        let s = session(Activity::Waiting, Some(Duration::from_secs(9 * 3600)), now);
        assert_eq!(meta_line(&s, now, None), "waiting 9h");
    }

    /// A bay dropped with its bar must take its task card along, after the
    /// card has rendered its rows and buttons.
    #[test]
    fn a_dropped_bay_frees_its_task_card() {
        swaypplet_ui::gtk_test::run("task card freed", || {
            let bay = gtk4::Button::new();
            {
                let card = TaskPopover::new(&bay, 2);
                let now = SystemTime::now();
                let task = TaskState {
                    sessions: vec![session(
                        Activity::Waiting,
                        Some(Duration::from_secs(60)),
                        now,
                    )],
                    manual: None,
                };
                card.render(&task, None);
                card.render(&task, None);
            }
            swaypplet_ui::gtk_test::assert_freed("bay with a task card", bay);
        });
    }

    #[test]
    fn focus_command_matches_the_keybinding_path() {
        assert_eq!(focus_command("5:t2a"), "workspace number 5");
        assert_eq!(focus_command("19:wb"), "workspace number 19");
        assert_eq!(focus_command("mail"), "workspace \"mail\"");
    }
}
