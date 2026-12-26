//! The actions the search offers beside results: switches, inhibitors, screenshots
//! and ending the session.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use posture_launcher::{LauncherView, Ran};
use posture_notifyd::store::NotificationStore;
use posture_ui::ui;
use posture_widgets::tiles;

use super::OnSettings;
use super::search_sheet::QuickHost;
use super::sections::{Sections, state_line_str};

fn inhibitor_of(spec: &tiles::TileSpec) -> Option<posture_system::inhibit::Inhibitor> {
    posture_system::inhibit::Inhibitor::ALL
        .into_iter()
        .find(|w| w.label() == spec.label)
}

fn synonyms(label: &str) -> &'static [&'static str] {
    match label {
        "Night Light" => &["night shift", "warm", "blue light", "gamma"],
        "No Sleep" => &["caffeine", "keep awake", "awake", "inhibit"],
        "No Lock" => &["presentation", "keep unlocked", "inhibit"],
        _ => &[],
    }
}

/// Whether `query` explicitly mentions a timed duration (e.g. `"no sleep for 1 hour"`,
/// `"no sleep 30m"`, `"caffeine 2h"`). Plain `"no sleep"` / `"caffeine"` / `"no lock"`
/// queries keep a single switch row whose durations live in the Docked Context Tray.
pub(crate) fn query_mentions_duration(query: &str) -> bool {
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .any(|w| {
            matches!(
                w,
                "for"
                    | "min"
                    | "mins"
                    | "minute"
                    | "minutes"
                    | "h"
                    | "hr"
                    | "hrs"
                    | "hour"
                    | "hours"
            ) || w.starts_with(|c: char| c.is_ascii_digit())
        })
}

fn duration_shorthand(minutes: u32) -> &'static str {
    match minutes {
        30 => "30m",
        60 => "1h",
        120 => "2h",
        240 => "4h",
        _ => "",
    }
}

pub(super) fn deck_actions(sections: &Sections, query: &str) -> Vec<posture_launcher::Action> {
    use posture_launcher::Action;
    let emit_durations = query_mentions_duration(query);
    let mut out = Vec::new();
    for sw in &sections.switches {
        let status = sw.status.borrow();
        out.push(Action::new(
            &format!("tile:{}", sw.spec.label),
            sw.spec.label,
            &state_line_str(sw.active.get(), &status),
            synonyms(sw.spec.label),
        ));
        if emit_durations && inhibitor_of(&sw.spec).is_some() {
            for (label, minutes) in tiles::DURATIONS {
                let Some(m) = minutes else { continue };
                let short = duration_shorthand(m);
                let mut syns: Vec<&str> = synonyms(sw.spec.label).to_vec();
                if !short.is_empty() {
                    syns.push(short);
                }
                out.push(Action::new(
                    &format!("for:{}:{m}", sw.spec.label),
                    &format!("{} for {label}", sw.spec.label),
                    "Then off by itself",
                    &syns,
                ));
            }
        }
    }
    let (dnd_on, dnd_text) = tiles::dnd_view(&sections.store.borrow());
    out.push(Action::new(
        "dnd",
        "Quiet",
        &state_line_str(dnd_on, &dnd_text),
        &["dnd", "do not disturb", "silence", "notifications"],
    ));
    out.extend([
        Action::new(
            "shot:region",
            "Screenshot a region",
            "Drag a rectangle; a click takes the screen",
            &["capture", "snip", "print"],
        ),
        Action::new(
            "shot:window",
            "Screenshot a window",
            "Pick one from a live grid",
            &["capture", "print"],
        ),
        Action::new(
            "shot:pick",
            "Pick a colour",
            "The colour under the pointer",
            &["color", "picker", "eyedropper", "loupe"],
        ),
        Action::new(
            "shot:record",
            "Record the screen",
            "A region, as video",
            &["screencast", "video", "capture"],
        ),
        Action::new(
            "session:lock",
            "Lock",
            "Lock the screen now",
            &["lock screen"],
        ),
        Action::new(
            "session:suspend",
            "Suspend",
            "Sleep now; the session stays",
            &["sleep"],
        ),
        Action::new(
            "session:logout",
            "Log out",
            confirm_line(sections, "session:logout", "log out"),
            &["logout", "sign out", "exit"],
        )
        .whole_words(),
        Action::new(
            "session:reboot",
            "Restart",
            confirm_line(sections, "session:reboot", "restart"),
            &["reboot"],
        )
        .whole_words(),
        Action::new(
            "session:poweroff",
            "Shut down",
            confirm_line(sections, "session:poweroff", "shut down"),
            &["shutdown", "power off", "poweroff"],
        )
        .whole_words(),
    ]);
    out
}

pub(super) fn is_armed(sections: &Sections, id: &str) -> bool {
    sections
        .armed
        .get()
        .is_some_and(|(armed, until)| armed == id && std::time::Instant::now() < until)
}

fn confirm_line(sections: &Sections, id: &str, verb: &str) -> &'static str {
    confirm_text(is_armed(sections, id), verb)
}

pub(super) fn confirm_text(armed: bool, verb: &str) -> &'static str {
    match (armed, verb) {
        (true, "restart") => "Press Enter again to restart now",
        (true, "log out") => "Press Enter again to log out",
        (true, _) => "Press Enter again to shut down now",
        (false, _) => "Enter, then Enter again to confirm",
    }
}

pub(super) fn run_deck_action(
    sections: &Sections,
    window: &gtk4::Window,
    store: &Rc<RefCell<NotificationStore>>,
    launcher: &Rc<LauncherView>,
    id: &str,
) -> Ran {
    use posture_system::session::Session;
    log::debug!("helm: action {id}");
    if let Some(label) = id.strip_prefix("tile:") {
        if let Some(sw) = sections.switches.iter().find(|s| s.spec.label == label) {
            sw.toggle();
        }
        return Ran::Hide;
    }
    if let Some((label, minutes)) = id.strip_prefix("for:").and_then(|r| r.rsplit_once(':')) {
        let which = posture_system::inhibit::Inhibitor::ALL
            .into_iter()
            .find(|w| w.label() == label);
        if let (Some(which), Ok(m)) = (which, minutes.parse::<u32>()) {
            posture_base_core::spawn::spawn_work(move || which.arm_for(true, Some(m)), |_| {});
        }
        return Ran::Hide;
    }
    let shot_of = |kind| {
        shot(window, store, kind);
        Ran::Away
    };
    let confirmed = |id: &'static str, session: Session| {
        if is_armed(sections, id) {
            sections.armed.set(None);
            session.run();
            return Ran::Hide;
        }
        sections
            .armed
            .set(Some((id, std::time::Instant::now() + ui::ARMED)));
        let entry = launcher.entry().clone();
        glib::timeout_add_local_once(ui::ARMED, move || {
            entry.emit_by_name::<()>("search-changed", &[]);
        });
        Ran::Stay
    };
    match id {
        "dnd" => {
            let mut st = store.borrow_mut();
            let now = st.is_dnd();
            st.set_dnd(!now);
            Ran::Hide
        }
        "shot:region" => shot_of(posture_screenshot::screenshot::Shot::Region),
        "shot:window" => shot_of(posture_screenshot::screenshot::Shot::Window),
        "shot:pick" => shot_of(posture_screenshot::screenshot::Shot::Pick),
        "shot:record" => shot_of(posture_screenshot::screenshot::Shot::Record),
        "session:lock" => {
            Session::Lock.run();
            Ran::Hide
        }
        "session:suspend" => {
            Session::Suspend.run();
            Ran::Hide
        }
        "session:logout" => confirmed("session:logout", Session::Logout),
        "session:reboot" => confirmed("session:reboot", Session::Reboot),
        "session:poweroff" => confirmed("session:poweroff", Session::Poweroff),
        _ => {
            log::warn!("helm: no action {id}");
            Ran::Hide
        }
    }
}

pub(super) fn shot(
    window: &gtk4::Window,
    store: &Rc<RefCell<NotificationStore>>,
    shot: posture_screenshot::screenshot::Shot,
) {
    let Some(app) = window.application() else {
        return;
    };
    window.set_visible(false);
    let store = store.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
        posture_screenshot::screenshot::take(&app, &store, shot);
    });
}

/// What a row of the search sheet may ask of the switches.
pub(super) fn quick_host(
    sections: &Rc<Sections>,
    hide: Rc<dyn Fn()>,
    on_settings: OnSettings,
) -> QuickHost {
    let weak = Rc::downgrade(sections);
    let find =
        |s: &Sections, label: &str| s.switches.iter().find(|sw| sw.spec.label == label).cloned();
    QuickHost {
        switch_state: {
            let sections = weak.clone();
            Rc::new(move |id: &str| {
                let s = sections.upgrade()?;
                if id == "dnd" {
                    let (on, text) = tiles::dnd_view(&s.store.borrow());
                    return Some((on, "󰂛", state_line_str(on, &text)));
                }
                let sw = find(&s, id.strip_prefix("tile:")?)?;
                let on = sw.active.get();
                Some((on, sw.spec.icon, state_line_str(on, &sw.status.borrow())))
            })
        },
        toggle_switch: {
            let sections = weak.clone();
            Rc::new(move |id: &str| {
                let s = sections.upgrade()?;
                if id == "dnd" {
                    let mut st = s.store.borrow_mut();
                    let next = !st.is_dnd();
                    st.set_dnd(next);
                    let (on, text) = tiles::dnd_view(&st);
                    return Some((on, state_line_str(on, &text)));
                }
                let sw = find(&s, id.strip_prefix("tile:")?)?;
                sw.toggle();
                let on = sw.active.get();
                let sub = state_line_str(on, &sw.status.borrow());
                Some((on, sub))
            })
        },
        arm_inhibitor: {
            let sections = weak.clone();
            Rc::new(move |label: &str, minutes: Option<u32>| {
                let which = posture_system::inhibit::Inhibitor::ALL
                    .into_iter()
                    .find(|w| w.label() == label);
                if let Some(which) = which {
                    if let Some(sw) = sections.upgrade().and_then(|s| find(&s, label)) {
                        sw.active.set(true);
                    }
                    posture_base_core::spawn::spawn_work(
                        move || which.arm_for(true, minutes),
                        |_| {},
                    );
                }
                hide();
            })
        },
        is_armed: Rc::new(move |id: &str| weak.upgrade().is_some_and(|s| is_armed(&s, id))),
        on_settings,
    }
}

/// Offer the switches and the session actions beside the search's results.
pub(super) fn offer(
    launcher: &Rc<LauncherView>,
    sections: &Rc<Sections>,
    window: &gtk4::Window,
    store: &Rc<RefCell<NotificationStore>>,
) {
    let list = {
        let sections = Rc::downgrade(sections);
        let entry = launcher.entry().downgrade();
        move || {
            let query = entry
                .upgrade()
                .map(|e| e.text().to_string())
                .unwrap_or_default();
            sections
                .upgrade()
                .map(|s| deck_actions(&s, &query))
                .unwrap_or_default()
        }
    };
    let run = {
        let sections = Rc::downgrade(sections);
        let weak = Rc::downgrade(launcher);
        let window = window.clone();
        let store = store.clone();
        move |id: &str| match (sections.upgrade(), weak.upgrade()) {
            (Some(s), Some(l)) => run_deck_action(&s, &window, &store, &l, id),
            _ => Ran::Hide,
        }
    };
    launcher.set_actions(list, run);
}
