//! The Quality tab: the problem reports and crashes on this computer
//! (`posture_screenshot::quality::store`), each to open, to copy the path of
//! (for an agent on this machine) or to delete.
//!
//! The folder is read when the tab maps and every two seconds while it is
//! on screen, and the list is built again only when what is there changed.
//! Nothing here asks anything of the network.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;

use posture_base_core::fmt::{Ago, ago};
use posture_screenshot::quality::{
    report,
    store::{self, Entry, Kind, Saved},
};
use posture_settings_kit::{form, form::section_box};
use posture_ui::{
    ui,
    ui::{Text, Tone},
};

/// How often the folder is read while the tab is open.
const TICK: Duration = Duration::from_secs(2);

fn status_of(kind: Kind) -> (ui::Status, &'static str) {
    match kind {
        Kind::Report => (ui::Status::Neutral, "Report"),
        Kind::Crash => (ui::Status::Danger, "Crash"),
        Kind::Leak => (ui::Status::Danger, "Leak"),
    }
}

/// "5 h ago · seen 3 times · revision abc123".
fn facts(entry: &Entry, now: i64) -> String {
    let mut facts = vec![ago((now - entry.last).max(0) as u64, Ago::Floored)];
    if entry.seen > 1 {
        facts.push(format!("seen {} times", entry.seen));
    }
    facts.push(format!("revision {}", entry.rev));
    facts.join(" \u{00b7} ")
}

struct State {
    list: gtk4::Box,
    status: gtk4::Label,
    /// What the list shows; `None` before the first read.
    shown: RefCell<Option<Vec<Saved>>>,
    tick: posture_base_core::spawn::Timeout,
}

pub struct QualityPane {
    root: gtk4::Box,
    state: Rc<State>,
}

impl QualityPane {
    pub fn new() -> Self {
        let root = form::pane();
        let group = section_box(
            "Reports",
            "Problems you reported, and crashes. They are saved on this computer only, and nothing is sent. Look through one before you share it: it can hold a picture of your screen.",
        );
        let list = ui::vbox(0);
        form::text_line(&list);
        group.append(&list);

        let new = form::action_button(
            "Report a problem",
            "Close settings and start a report, as the key binding does.",
        );
        let (footer, status) = form::footer(&[&new]);
        root.append(&group);
        root.append(&footer);

        let state = Rc::new(State {
            list,
            status,
            shown: RefCell::new(None),
            tick: posture_base_core::spawn::Timeout::new(),
        });

        new.connect_clicked(|_| {
            // Out of the way first (SIGUSR1 is the panel's own toggle, and
            // the panel is open), then the report the way the binding
            // starts it, once the panel has faded and cannot be in the shot.
            // SAFETY: raising a signal this process handles (app.rs).
            unsafe {
                libc::raise(libc::SIGUSR1);
            }
            glib::timeout_add_local_once(Duration::from_millis(400), || {
                let exe = std::env::current_exe().unwrap_or_else(|_| "posture".into());
                if let Err(e) = std::process::Command::new(exe).arg("report").spawn() {
                    log::warn!("quality: could not start a report: {e}");
                }
            });
        });

        {
            let state = state.clone();
            root.connect_map(move |_| {
                read(&state);
                let s = state.clone();
                state.tick.every(TICK, move || {
                    read(&s);
                    glib::ControlFlow::Continue
                });
            });
        }
        {
            let state = state.clone();
            root.connect_unmap(move |_| state.tick.cancel());
        }
        QualityPane { root, state }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    /// Nothing to re-read from the settings file: the list follows the
    /// folder while mapped.
    pub fn refresh(&self) {
        read(&self.state);
    }
}

fn read(state: &Rc<State>) {
    let reports = store::list(&store::root());
    if state.shown.borrow().as_ref() != Some(&reports) {
        fill(state, reports);
    }
}

fn say(state: &State, text: &str, fine: bool) {
    state.status.set_text(text);
    form::mark_source(&state.status, fine);
}

fn fill(state: &Rc<State>, reports: Vec<Saved>) {
    ui::clear_children(&state.list);
    let count = match reports.len() {
        1 => "1 report on this computer".to_string(),
        n => format!("{n} reports on this computer"),
    };
    say(state, &count, true);
    if reports.is_empty() {
        state.list.append(&caption(
            "No reports. Report a problem, and it shows here.",
            Tone::Faint,
        ));
    }
    let now = glib::DateTime::now_utc().map_or(0, |t| t.to_unix());
    for (i, saved) in reports.iter().enumerate() {
        if i > 0 {
            state
                .list
                .append(&ui::separator(gtk4::Orientation::Horizontal));
        }
        state.list.append(&row(state, saved, now));
    }
    state.shown.replace(Some(reports));
}

fn caption(text: &str, tone: Tone) -> gtk4::Label {
    let l = ui::text(text, Text::Caption, tone);
    l.set_xalign(0.0);
    l
}

fn row(state: &Rc<State>, saved: &Saved, now: i64) -> gtk4::Box {
    let b = ui::vbox(2);
    b.add_css_class("quality-entry");

    let head = ui::hbox(3);
    let (status, word) = status_of(saved.entry.kind);
    let chip = ui::status(status, word);
    // On the title's baseline: the chip's type is smaller and bolder.
    chip.set_valign(gtk4::Align::BaselineCenter);
    head.append(&chip);
    let title = ui::text(&saved.entry.title, Text::Body, Tone::Fg);
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title.set_tooltip_text(Some(&saved.entry.title));
    title.set_valign(gtk4::Align::BaselineCenter);
    head.append(&title);
    b.append(&head);

    let meta = caption(&facts(&saved.entry, now), Tone::Muted);
    meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    b.append(&meta);

    let actions = ui::hbox(3);
    actions.set_halign(gtk4::Align::Start);
    let open = ui::button("Open", ui::Kind::Secondary);
    open.set_tooltip_text(Some("Show the report's folder"));
    let copy = ui::button("Copy path", ui::Kind::Secondary);
    copy.set_tooltip_text(Some("Copy the path of the report's folder"));
    let delete = ui::button("Delete", ui::Kind::Secondary);
    delete.set_tooltip_text(Some("Delete the report, its picture and its log"));
    for button in [&open, &copy, &delete] {
        actions.append(button);
    }
    b.append(&actions);

    // Weak: the state holds the list, and the list these buttons.
    {
        let (state, dir) = (Rc::downgrade(state), saved.dir.clone());
        open.connect_clicked(move |_| {
            if let (Err(e), Some(state)) = (report::open(&dir), state.upgrade()) {
                log::warn!("quality: {e}");
                say(&state, &e, false);
            }
        });
    }
    {
        let (state, dir) = (Rc::downgrade(state), saved.dir.clone());
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&dir.to_string_lossy());
            if let Some(state) = state.upgrade() {
                say(&state, "Path copied", true);
            }
        });
    }
    {
        let (state, dir) = (Rc::downgrade(state), saved.dir.clone());
        ui::arm(&delete, "Delete it?", move |_| {
            let deleted = store::delete(&dir);
            let Some(state) = state.upgrade() else {
                return;
            };
            match deleted {
                // From the loop: the list this button is in is built again.
                Ok(()) => {
                    glib::idle_add_local_once(move || read(&state));
                }
                Err(e) => {
                    log::warn!("quality: could not delete {}: {e}", dir.display());
                    say(&state, &format!("Not deleted: {e}"), false);
                }
            }
        });
    }
    b
}

/// The tab in the settings search (`search.rs`): its groups, which have no
/// settings rows of their own.
#[rustfmt::skip]
pub const SEARCH: &[posture_settings_kit::search::Entry] = &[
    posture_settings_kit::search::row("Reports", "", "Problem reports and crashes, saved on this computer only", &["bug", "report", "crash", "leak", "problem", "issue", "log", "quality", "agent"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str, seen: u32) -> Saved {
        Saved {
            dir: name.into(),
            entry: Entry {
                kind: Kind::Crash,
                title: "SIGSEGV in bar".into(),
                rev: "abc123".into(),
                first: 100,
                last: 100,
                seen,
            },
        }
    }

    #[test]
    fn the_facts_count_only_what_came_back() {
        assert_eq!(
            facts(&saved("a", 1).entry, 7300),
            "2 h ago \u{00b7} revision abc123"
        );
        assert_eq!(
            facts(&saved("a", 3).entry, 50),
            "just now \u{00b7} seen 3 times \u{00b7} revision abc123"
        );
    }

    /// The list is built again whenever the folder changes: the rows it
    /// replaces go.
    #[test]
    fn refilled_rows_are_freed() {
        posture_ui::gtk_test::run("quality rows freed", || {
            let pane = QualityPane::new();
            let state = pane.state.clone();
            fill(&state, vec![saved("a", 1), saved("b", 1)]);
            let rows = posture_ui::gtk_test::watch_children(&state.list);
            assert!(!rows.is_empty());
            fill(&state, vec![saved("a", 2)]);
            rows.assert_gone("replaced report rows");
        });
    }
}

#[cfg(test)]
mod search_anchors {
    /// Every entry of `SEARCH` names a row this pane builds, and every row
    /// it builds has an entry.
    #[test]
    fn the_search_table_matches_the_rows() {
        posture_settings_kit::search::anchors::check(
            "quality",
            super::SEARCH,
            &[include_str!("quality.rs")],
            &[],
        );
    }
}
