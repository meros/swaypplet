//! Fyr segment: the host's `fyr.service` (the fyrd agent daemon) as one
//! glyph on the instrument track. A click starts the daemon when it is down
//! and stops it when it is up. A stop ends every running agent turn.
//!
//! The unit is the host's (the system manager), so starting and stopping it
//! needs the polkit grant in `hosts/nixos/example-laptop/default.nix` (nixos
//! repo). A host that has no such unit shows nothing: the segment is hidden
//! and asks systemd nothing (`posture_host::Host`).
//!
//! State is established, not assumed. A click runs the verb, waits for the
//! job, then reads the unit back, so a refused stop leaves the glyph as it
//! was and puts the reason in the tooltip. The unit can also change without
//! this bar (`systemctl`, a crash, `nx` restarting it), so a slow poll reads
//! it every [`POLL_SECONDS`] while the segment can be seen: switched on and
//! the session unlocked. glib batches second-granularity timers with the
//! others, and the read is one `systemctl show`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use posture_base_core::spawn::{Timeout, spawn_work};
use posture_host::{Host, fyr, fyr::State};
use posture_model::store;
use posture_ui::ui;

const POLL_SECONDS: u32 = 10;

// Nerd Font: md-server / md-server-off.
const ICON_UP: &str = "\u{f048b}";
const ICON_DOWN: &str = "\u{f048f}";

fn icon(state: State) -> &'static str {
    match state {
        State::Up => ICON_UP,
        _ => ICON_DOWN,
    }
}

/// Running is muted (harmonised with the other resting instruments so
/// the clock stays the track's anchor; hover brings it up to ink) and
/// stopped is faint. A failed unit is the one amber state.
fn tone(state: State) -> ui::Tone {
    match state {
        State::Up => ui::Tone::Muted,
        State::Failed => ui::Tone::Warning,
        State::Down | State::Absent | State::Unknown => ui::Tone::Faint,
    }
}

fn tooltip(state: State) -> &'static str {
    match state {
        State::Up => "Fyr runs. Click to stop it and every agent turn.",
        State::Down => "Fyr is stopped. Click to start it.",
        State::Failed => "Fyr failed. Click to start it again.",
        State::Unknown => "Fyr: systemctl did not answer.",
        State::Absent => "",
    }
}

/// The Bar tab's switch for this segment.
fn wanted() -> bool {
    store::with(|s| s.bar().fyr)
}

pub fn build() -> gtk4::Button {
    let glyph = gtk4::Label::new(Some(ICON_DOWN));
    let btn = gtk4::Button::builder()
        .child(&glyph)
        .css_classes(["bar-seg"])
        .visible(false)
        .build();
    ui::segment::adopt(&btn, false);

    let state = Rc::new(RefCell::new(State::Absent));
    // A start or stop is in flight: a second click would queue the opposite
    // verb behind it.
    let busy = Rc::new(Cell::new(false));
    // The last refusal, shown in the tooltip until the next read agrees.
    let error = Rc::new(RefCell::new(None::<String>));

    let show = {
        let (btn, glyph, state, error) = (
            btn.downgrade(),
            glyph.downgrade(),
            state.clone(),
            error.clone(),
        );
        Rc::new(move |next: State| {
            let (Some(btn), Some(glyph)) = (btn.upgrade(), glyph.upgrade()) else {
                return;
            };
            btn.set_visible(wanted() && next != State::Absent);
            glyph.set_label(icon(next));
            ui::set_tone(&glyph, tone(next));
            let tip = match error.borrow().as_deref() {
                Some(e) => format!("{}\n{e}", tooltip(next)),
                None => tooltip(next).to_string(),
            };
            btn.set_tooltip_text(Some(&tip));
            state.replace(next);
        })
    };

    let refresh = {
        let (show, busy) = (show.clone(), busy.clone());
        Rc::new(move || {
            if busy.get() {
                return;
            }
            let show = show.clone();
            spawn_work(fyr::read, move |next| show(next));
        })
    };

    {
        let (state, busy, error, show) = (state.clone(), busy.clone(), error.clone(), show.clone());
        btn.connect_clicked(move |_| {
            let Some(verb) = state.borrow().click() else {
                return;
            };
            if busy.replace(true) {
                return;
            }
            let (busy, error, show) = (busy.clone(), error.clone(), show.clone());
            spawn_work(
                move || {
                    let result = fyr::run(verb);
                    (result, fyr::read())
                },
                move |(result, next)| {
                    busy.set(false);
                    error.replace(result.err());
                    show(next);
                },
            );
        });
    }

    // The segment follows the Bar tab's switch itself, as the tray does:
    // `follow_setting` would show it on a host that has no such unit.
    {
        let state = state.clone();
        store::watch(&btn, move |btn| {
            btn.set_visible(wanted() && *state.borrow() != State::Absent);
        });
    }

    // The poll runs while someone can see the segment: the host has the unit,
    // it is shown in the Bar tab and the session is unlocked. A host without
    // the unit runs no timer and no process; a unit installed later is found
    // at the next unlock. Each read is a `systemctl` process, so a
    // locked night was thousands of them for nobody. Coming back reads at
    // once, and the slot goes with the button.
    let poll = Rc::new(Timeout::new());
    let follow = {
        let poll = poll.clone();
        move || {
            let want = wanted() && !posture_base_core::locked::is_locked() && Host::here().fyr;
            if want == poll.is_armed() {
                return;
            }
            if want {
                refresh();
                let refresh = refresh.clone();
                poll.every_seconds(POLL_SECONDS, move || {
                    refresh();
                    glib::ControlFlow::Continue
                });
            } else {
                poll.cancel();
            }
        }
    };
    posture_base_core::locked::follow();
    let follow = Rc::new(follow);
    {
        let follow = follow.clone();
        posture_base_core::locked::watch(&btn, move |_| follow());
    }
    {
        let follow = follow.clone();
        store::watch(&btn, move |_| follow());
    }
    follow();

    btn
}
