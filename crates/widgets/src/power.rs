//! The panel's power section: the battery, its limits, and the power
//! profile, from `swaypplet_system::battery` (UPower's change signals) and
//! `swaypplet_system::power` (the profile, read when the section opens). Nothing
//! here runs on a timer.
//!
//! `SWAYPPLET_PREVIEW_POWER=charging|low|saver|degraded` draws a fixture
//! instead of this machine, for the render harness: it reads nothing and
//! can change nothing.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_system::{
    power,
    power::{BatteryState, ChargeState, Profile, battery_icon, battery_summary_text},
    session::Session,
};
use swaypplet_ui::ui;

/// The widgets that follow the battery.
struct BatteryView {
    /// "74 % · 5h 10m remaining", over the bar: the section's summary is
    /// hidden in page mode, and the bar alone says no number.
    charge: gtk4::Label,
    level: gtk4::ProgressBar,
    draw: ui::Row,
    health: ui::Row,
    limit: ui::Row,
}

impl BatteryView {
    fn apply(&self, bat: &BatteryState) {
        self.charge.set_label(&battery_summary_text(bat));
        self.level.set_fraction(f64::from(bat.capacity) / 100.0);
        ui::set_progress_status(&self.level, charge_status(bat));
        match power::watts_text(bat) {
            Some(w) => {
                self.draw.title.set_label(&w);
                set_subtitle(
                    &self.draw,
                    match bat.state {
                        ChargeState::Charging => "Charging at",
                        _ => "Drawing now",
                    },
                );
                self.draw.root.set_visible(true);
            }
            None => self.draw.root.set_visible(false),
        }
        match power::health_text(bat) {
            Some(h) => {
                self.health.title.set_label(&h);
                self.health.root.set_visible(true);
            }
            None => self.health.root.set_visible(false),
        }
        self.limit.title.set_label(
            &power::charge_limit_text(bat).unwrap_or_else(|| "Charges to full".to_string()),
        );
    }
}

/// The profile row and, when the daemon lets it be set, the choice.
struct ProfileView {
    row: ui::Row,
    choices: gtk4::Box,
    busy: Cell<bool>,
}

pub struct PowerSection {
    section: ui::Section,
    profile: Rc<ProfileView>,
    fixture: Option<Fixture>,
}

/// A state to draw instead of the machine's, for the harness.
#[derive(Clone, Copy)]
enum Fixture {
    Charging,
    Low,
    Saver,
    Degraded,
}

impl Fixture {
    fn from_env() -> Option<Fixture> {
        match std::env::var("SWAYPPLET_PREVIEW_POWER").ok()?.as_str() {
            "charging" => Some(Fixture::Charging),
            "low" => Some(Fixture::Low),
            "saver" => Some(Fixture::Saver),
            "degraded" => Some(Fixture::Degraded),
            _ => None,
        }
    }

    fn battery(self) -> BatteryState {
        let (capacity, state, to_empty, to_full, watts) = match self {
            Fixture::Charging => (62, ChargeState::Charging, None, Some(48 * 60), 31.0),
            Fixture::Low => (9, ChargeState::Discharging, Some(22 * 60), None, 7.4),
            Fixture::Saver | Fixture::Degraded => (
                74,
                ChargeState::Discharging,
                Some(5 * 3600 + 10 * 60),
                None,
                5.2,
            ),
        };
        BatteryState::fixture(capacity, state, watts, to_empty, to_full)
    }

    fn profile(self) -> Profile {
        let choices = vec![
            "power-saver".into(),
            "balanced".into(),
            "performance".into(),
        ];
        match self {
            Fixture::Saver | Fixture::Low => Profile::Daemon {
                active: "power-saver".into(),
                choices,
                degraded: None,
                holds: vec![],
            },
            Fixture::Degraded => Profile::Daemon {
                active: "performance".into(),
                choices,
                degraded: Some("high-operating-temperature".into()),
                holds: vec![],
            },
            Fixture::Charging => Profile::Firmware {
                platform: Some("balanced".into()),
                epp: Some("balance_performance".into()),
                governor: Some("powersave".into()),
                owner: Some("auto-cpufreq"),
            },
        }
    }
}

impl PowerSection {
    pub fn new() -> Self {
        let fixture = Fixture::from_env();
        let has_battery = fixture.is_some() || swaypplet_system::battery::start();
        let bat = fixture
            .map(Fixture::battery)
            .or_else(swaypplet_system::battery::current);

        let (icon, summary) = match &bat {
            Some(b) => (
                battery_icon(b.capacity, b.charging).to_owned(),
                battery_summary_text(b),
            ),
            None => ("󰻠".to_owned(), "Power".to_owned()),
        };
        let section = ui::section(&icon, "Power", &summary);
        ui::glyph::adopt(&section.icon, ui::Text::Title, ui::Tone::Fg);
        let body = ui::vbox(2);

        let battery = has_battery.then(|| {
            let charge = ui::text("", ui::Text::Body, ui::Tone::Fg);
            charge.set_xalign(0.0);
            ui::set_weight(&charge, ui::Weight::Strong);
            body.append(&charge);
            let level = ui::progress(0.0);
            body.append(&level);
            let rows = ui::list();
            let draw = ui::row("󱐋", "", "");
            let health = ui::row("󰁹", "", "Of the capacity it was built with");
            let limit = ui::row("󰂄", "", "Set in the firmware");
            for r in [&draw, &health, &limit] {
                rows.append(&r.root);
            }
            body.append(&rows);
            Rc::new(BatteryView {
                charge,
                level,
                draw,
                health,
                limit,
            })
        });

        // The choice sits under the row, not beside it: beside it, the row's
        // reason ("Performance held back: …") was the part that got cut.
        let profile_row = ui::row("󰓅", "…", "");
        let choices = ui::pill_group(1);
        choices.set_halign(gtk4::Align::Start);
        body.append(&profile_row.root);
        body.append(&choices);
        let profile = Rc::new(ProfileView {
            row: profile_row,
            choices,
            busy: Cell::new(false),
        });

        section.body.append(&body);

        if let (Some(view), Some(b)) = (&battery, &bat) {
            view.apply(b);
        }
        // The battery follows UPower; the fixture stands still.
        if fixture.is_none() && battery.is_some() {
            let view = battery.clone().expect("checked");
            let icon = section.icon.clone();
            let summary = section.summary.clone();
            // Tied to the section's root; holds widgets inside it only.
            swaypplet_system::battery::watch(&section.root, move |_| {
                if let Some(b) = swaypplet_system::battery::current() {
                    view.apply(&b);
                    icon.set_label(battery_icon(b.capacity, b.charging));
                    summary.set_label(&battery_summary_text(&b));
                }
            });
        }

        let me = Self {
            section,
            profile,
            fixture,
        };
        me.refresh();
        me
    }

    /// Read the profile again: when the section opens (the panel calls this
    /// after its enter transition), and after a change made here.
    pub fn refresh(&self) {
        if let Some(f) = self.fixture {
            show_profile(&self.profile, &f.profile(), true);
            return;
        }
        load_profile(&self.profile);
    }

    /// Switch into page mode: reveal detail immediately, hide the summary
    /// toggle row.
    pub fn expand_for_page(&self) {
        self.section.show_as_page();
    }

    /// The page's default (spec §4.2): the power-mode choice, if the
    /// daemon lets it be set; else nothing, and focus stays in the field.
    /// A mode never changes on Enter.
    pub fn mode_choice(&self) -> Option<gtk4::Widget> {
        let choices = &self.profile.choices;
        if !choices.is_visible() {
            return None;
        }
        let mut c = choices.first_child();
        while let Some(w) = c {
            if w.is_visible() && w.is_focusable() && w.is_sensitive() {
                return Some(w);
            }
            c = w.next_sibling();
        }
        None
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.section.root
    }
}

fn load_profile(view: &Rc<ProfileView>) {
    let weak = Rc::downgrade(view);
    swaypplet_base_core::spawn::spawn_work(power::read_profile, move |p| {
        if let Some(view) = weak.upgrade() {
            show_profile(&view, &p, false);
        }
    });
}

/// Draw `p`. The choice exists only when the daemon owns the profile; a
/// fixture's choice is drawn but inert.
fn show_profile(view: &Rc<ProfileView>, p: &Profile, inert: bool) {
    view.row.title.set_label(&p.name());
    set_subtitle(&view.row, &p.detail());
    ui::set_status(
        &view.row.subtitle,
        match p {
            Profile::Daemon {
                degraded: Some(_), ..
            } => ui::Status::Warning,
            _ => ui::Status::Neutral,
        },
    );
    ui::clear_children(&view.choices);
    let Profile::Daemon {
        active, choices, ..
    } = p
    else {
        view.choices.set_visible(false);
        return;
    };
    view.choices.set_visible(true);
    let mut group: Option<gtk4::ToggleButton> = None;
    for choice in choices {
        let label = match choice.as_str() {
            "power-saver" => "Saver",
            "balanced" => "Balanced",
            "performance" => "Performance",
            other => other,
        };
        let b = ui::toggle_button(ui::Face::Label(label), ui::Kind::Flat, ui::Size::Small);
        b.set_active(choice == active);
        if let Some(g) = &group {
            b.set_group(Some(g));
        } else {
            group = Some(b.clone());
        }
        if !inert {
            // Weak: the view owns the box this button sits in.
            let weak = Rc::downgrade(view);
            let choice = choice.clone();
            b.connect_toggled(move |b| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                if !b.is_active() || view.busy.replace(true) {
                    return;
                }
                let weak = weak.clone();
                let choice = choice.clone();
                let asked = choice.clone();
                swaypplet_base_core::spawn::spawn_work(
                    move || power::set_profile(&asked),
                    move |ok| {
                        if !ok {
                            log::warn!("power: the daemon refused {choice}");
                        }
                        if let Some(view) = weak.upgrade() {
                            view.busy.set(false);
                            load_profile(&view);
                        }
                    },
                );
            });
        }
        view.choices.append(&b);
    }
}

/// A row's subtitle, shown: a row built with an empty one hides it.
fn set_subtitle(row: &ui::Row, text: &str) {
    row.subtitle.set_label(text);
    row.subtitle.set_visible(!text.is_empty());
}

/// The level bar's status: charging is healthy, under 20 % is not, and
/// anything between is just a level.
fn charge_status(bat: &BatteryState) -> Option<ui::Status> {
    if bat.charging {
        Some(ui::Status::Success)
    } else if bat.capacity < 20 {
        Some(ui::Status::Danger)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Standalone helpers
// ---------------------------------------------------------------------------

/// Walk up the widget hierarchy to find the containing `gtk4::Window` and
/// hide it. Used by Lock and Suspend to close the panel before acting.
pub(crate) fn hide_panel_for_widget(widget: &gtk4::Widget) {
    if let Some(root) = widget.root()
        && let Ok(window) = root.downcast::<gtk4::Window>()
    {
        window.set_visible(false);
    }
}

// ---------------------------------------------------------------------------
// Session rail — icon-only Lock / Suspend / Logout / Reboot / Shutdown
// ---------------------------------------------------------------------------

/// The Power page's session row (spec §4.2): Suspend, Log out, Restart,
/// Shut down, neutral at rest. Suspend acts at once and hides the Helm in
/// one frame (§7.4); the other three ask first (`ui::arm`, 3 s), and while
/// one asks, the line under them names the apps with windows open, the
/// one thing that is lost.
pub fn build_session_enders() -> gtk4::Box {
    let column = ui::vbox(2);
    let row = ui::hbox(2);
    row.set_homogeneous(true);
    let warning = ui::text("", ui::Text::Label, ui::Tone::Muted);
    warning.set_xalign(0.0);
    warning.set_wrap(true);
    warning.set_visible(false);

    let suspend = ui::button("Suspend", ui::Kind::Secondary);
    suspend.connect_clicked(|b| {
        hide_panel_for_widget(b.upcast_ref());
        Session::Suspend.run();
    });
    row.append(&suspend);

    for (label, question, session) in [
        ("Log out", "Log out now? · Press again", Session::Logout),
        ("Restart", "Restart now? · Press again", Session::Reboot),
        (
            "Shut down",
            "Shut down now? · Press again",
            Session::Poweroff,
        ),
    ] {
        let b = ui::button(label, ui::Kind::Secondary);
        let w = warning.clone();
        ui::arm_watched(
            &b,
            question,
            move |armed| {
                w.set_visible(armed);
                if armed {
                    let w = w.downgrade();
                    swaypplet_base_core::spawn::spawn_work(open_apps, move |apps: Vec<String>| {
                        let Some(w) = w.upgrade() else { return };
                        w.set_label(&if apps.is_empty() {
                            "No apps have windows open.".to_string()
                        } else {
                            format!("Open windows close: {}.", apps.join(", "))
                        });
                    });
                }
            },
            move |_| session.run(),
        );
        row.append(&b);
    }
    column.append(&row);
    column.append(&warning);
    column
}

/// The apps with windows open, by name, once each: what logging out,
/// restarting or shutting down would close.
fn open_apps() -> Vec<String> {
    let Ok(tree) = swaypplet_base_core::sway::ipc::connect().and_then(|mut c| c.get_tree()) else {
        return Vec::new();
    };
    let mut apps: Vec<String> = Vec::new();
    swaypplet_base_core::sway::tree::for_each(&tree, |n, _| {
        let name = n
            .app_id
            .clone()
            .or_else(|| n.window_properties.as_ref().and_then(|p| p.class.clone()));
        if let Some(name) = name
            && n.pid.is_some()
            && !name.starts_with("swaypplet")
            && !apps.contains(&name)
        {
            apps.push(name);
        }
    });
    apps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daemon(active: &str) -> Profile {
        Profile::Daemon {
            active: active.into(),
            choices: vec![
                "power-saver".into(),
                "balanced".into(),
                "performance".into(),
            ],
            degraded: None,
            holds: vec![],
        }
    }

    /// The mode buttons are rebuilt on every read of the profile: the old
    /// ones must be freed, and the choice with its view once the section
    /// lets go of it (a button's handler held the view that owns the box it
    /// sits in).
    #[test]
    fn the_profile_choice_is_freed() {
        swaypplet_ui::gtk_test::run("profile choice freed", || {
            let view = Rc::new(ProfileView {
                row: ui::row("", "…", ""),
                choices: ui::pill_group(1),
                busy: Cell::new(false),
            });
            show_profile(&view, &daemon("balanced"), false);
            let first =
                swaypplet_ui::gtk_test::watch(&view.choices.first_child().expect("a button"));
            show_profile(&view, &daemon("performance"), false);
            first.assert_gone("the mode button the redraw let go of");
            let choices = view.choices.clone();
            drop(view);
            swaypplet_ui::gtk_test::assert_freed("profile choice", choices);
        });
    }

    #[test]
    fn the_session_enders_are_freed() {
        swaypplet_ui::gtk_test::run("session enders freed", || {
            swaypplet_ui::gtk_test::assert_freed("session enders", build_session_enders());
        });
    }
}
