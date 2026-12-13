//! Battery module — left segment of the bar's right instrument track.
//!
//! Instrument quieting (docs/BAR_VISION.md, increment 6): a dim gray
//! glyph at rest — no %, no hue — and the charging bolt stays gray too.
//! At ≤30 % the segment turns amber and the % text Reveals in; at ≤15 %
//! it turns static red with one onset nudge (P2: onset-only, nothing
//! loops). CSS classes change on threshold edges only, so the 30 s poll
//! never restyles a resting instrument. The decision slot's
//! battery-critical occupant shares [`CRITICAL_PCT`] (`decision.rs`),
//! so slot escalation and the red tier fire on the same edge.
//!
//! Sysfs readers come from `widgets::power`; the icon table here is
//! waybar's 11-step ladder (power.rs keeps its own coarser 5-step icon
//! for the panel summary row). Click opens the read-layer chassis
//! (`popover.rs`) with the battery section: time-to-empty prose + the
//! present draw in watts, one fresh sysfs read per open.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;

use super::popover;
use swaypplet_system::{
    power,
    power::{BatteryState, ChargeState},
};
use swaypplet_ui::ui;
use swaypplet_ui::{anim, anim::SlideBin};

const WARNING_PCT: u8 = 30;
/// Shared with the decision slot's battery occupant (`decision.rs`).
pub(crate) const CRITICAL_PCT: u8 = 15;
const ICON_CHARGING: &str = "󰂄";
/// Plugged in with no current flowing: full, or holding at a charge
/// threshold. A plug reads as "on mains" without implying a direction,
/// which neither the bolt nor the discharge ladder can say.
const ICON_PLUGGED: &str = "󰚥";
// Waybar's format-icons: one glyph per 10 % bucket, 0–100.
const ICONS: [&str; 11] = ["󰂎", "󰁺", "󰁻", "󰁼", "󰁽", "󰁾", "󰁿", "󰁿", "󰂁", "󰂂", "󰁹"];

/// Loudness tier; classes and the % reveal change only on tier edges.
/// Charging is always `Rest` — the stand-down table clears both warn and
/// critical on charger connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tier {
    Rest,
    Warning,
    Critical,
}

fn tier(capacity: u8, plugged: bool) -> Tier {
    if plugged {
        Tier::Rest
    } else if capacity <= CRITICAL_PCT {
        Tier::Critical
    } else if capacity <= WARNING_PCT {
        Tier::Warning
    } else {
        Tier::Rest
    }
}

struct Ui {
    /// Carries the tier's tone; the glyph and the % inherit it.
    content: gtk4::Box,
    icon: gtk4::Label,
    pct: gtk4::Label,
    pct_reveal: gtk4::Revealer,
    eta: gtk4::Label,
    eta_reveal: gtk4::Revealer,
    slide: SlideBin,
    /// Last applied tier; `None` before the first read so startup styling
    /// is an edge (a bar born at 12 % must still go red) but never a
    /// nudge-worthy onset.
    tier: Cell<Option<Tier>>,
}

/// `None` on machines without a battery — the caller skips the segment so
/// the board keeps the track's rounded left end. `on_state` rides the
/// same 30 s poll (it feeds the decision slot's battery occupant, which
/// adds no poll of its own).
pub fn build(on_state: impl Fn(&BatteryState) + 'static) -> Option<gtk4::Box> {
    if !swaypplet_system::battery::start() {
        return None;
    }

    let icon = gtk4::Label::new(None);
    let pct = gtk4::Label::builder()
        .css_classes(["bar-battery-pct"])
        .build();
    let pct_reveal = ui::revealer(
        gtk4::RevealerTransitionType::SlideRight,
        swaypplet_tokens::motion::EXPAND,
    );
    pct_reveal.set_child(Some(&pct));
    // Time estimate beside the glyph (time-to-full charging, time-to-empty
    // discharging). Faint: the percentage appears only when something is
    // wrong, the estimate is ambient. power::eta_text withholds it near
    // full, so this is quiet on mains.
    let eta = gtk4::Label::builder()
        .css_classes(["bar-battery-eta"])
        .build();
    ui::set_tone(&eta, ui::Tone::Faint);
    let eta_reveal = ui::revealer(
        gtk4::RevealerTransitionType::SlideRight,
        swaypplet_tokens::motion::EXPAND,
    );
    eta_reveal.set_child(Some(&eta));
    let content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .build();
    content.append(&icon);
    content.append(&pct_reveal);
    content.append(&eta_reveal);
    ui::set_tone(&content, ui::Tone::Muted);
    let slide = SlideBin::new();
    slide.set_child(&content);
    let root = gtk4::Box::builder().css_classes(["bar-seg"]).build();
    ui::segment::adopt(&root, false);
    root.append(&slide);

    // Read layer (vision increment 8): click opens the battery's detail.
    // The battery is the observed reading; the profile is read on open.
    {
        let (pop, body) = popover::chassis(&root);
        let click = gtk4::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            let Some(bat) = swaypplet_system::battery::current() else {
                return;
            };
            ui::clear_children(&body);
            body.append(&ui::text(
                &power::battery_summary_text(&bat),
                ui::Text::Body,
                ui::Tone::Fg,
            ));
            let lines = [
                power::watts_text(&bat).map(|w| format!("Drawing {w}")),
                power::health_text(&bat),
                power::charge_limit_text(&bat),
            ];
            for line in lines.into_iter().flatten() {
                body.append(&ui::text(&line, ui::Text::Caption, ui::Tone::Muted));
            }
            let profile = ui::text("", ui::Text::Caption, ui::Tone::Muted);
            body.append(&profile);
            swaypplet_base::spawn::spawn_work(power::read_profile, move |p| {
                profile.set_label(&format!("{} · {}", p.name(), p.detail()));
            });
            pop.popup();
        });
        root.add_controller(click);
    }

    let ui = Rc::new(Ui {
        content,
        icon,
        eta,
        eta_reveal,
        pct,
        pct_reveal,
        slide,
        tier: Cell::new(None),
    });
    if let Some(bat) = swaypplet_system::battery::current() {
        apply(&root, &ui, &bat);
        on_state(&bat);
    }

    // UPower's change signals move it (`swaypplet_system::battery`): a plug shows
    // at once, and nothing wakes while the battery holds still. The observer
    // list outlives a bar unplugged with its output, so it holds the segment
    // weakly, and the segment owns its parts through a handler of its own.
    // `on_state` holds the bar's decision slot, so it is the segment's too.
    let on_state: Rc<dyn Fn(&BatteryState)> = Rc::new(on_state);
    {
        let (ui, on_state) = (ui.clone(), on_state.clone());
        root.connect_destroy(move |_| {
            let _ = (&ui, &on_state);
        });
    }
    let weak = root.downgrade();
    let weak_ui = Rc::downgrade(&ui);
    let weak_on_state = Rc::downgrade(&on_state);
    swaypplet_system::battery::observe(move || {
        let (Some(root), Some(ui), Some(on_state), Some(bat)) = (
            weak.upgrade(),
            weak_ui.upgrade(),
            weak_on_state.upgrade(),
            swaypplet_system::battery::current(),
        ) else {
            return;
        };
        apply(&root, &ui, &bat);
        on_state(&bat);
    });

    Some(root)
}

fn apply(root: &gtk4::Box, ui: &Ui, bat: &BatteryState) {
    ui.icon.set_label(icon(bat.capacity, bat.state));
    root.set_tooltip_text(Some(&power::battery_summary_text(bat)));

    // Time estimate in both directions. power::eta_text withholds it once the
    // charge is effectively done, so this goes quiet on mains without the
    // widget deciding when that is.
    match power::eta_text(bat) {
        Some(t) => {
            ui.eta.set_label(&t);
            ui.eta_reveal.set_reveal_child(true);
        }
        None => ui.eta_reveal.set_reveal_child(false),
    }

    let t = tier(bat.capacity, bat.state.plugged());
    if t != Tier::Rest {
        ui.pct.set_label(&format!("{}%", bat.capacity));
    }
    let prev = ui.tier.replace(Some(t));
    if prev == Some(t) {
        return;
    }
    // Threshold edge: the only place classes (and the % reveal) change.
    // A muted glyph at rest, warning-toned at the 30 % edge, the one red
    // at 15 % (the segment itself turns, so the glyph reads on-status).
    ui::set_tone(
        &ui.content,
        match t {
            Tier::Rest => ui::Tone::Muted,
            Tier::Warning => ui::Tone::Warning,
            Tier::Critical => ui::Tone::Fg,
        },
    );
    ui::set_danger(root, t == Tier::Critical);
    ui.pct_reveal.set_reveal_child(t != Tier::Rest);
    // One onset nudge on entering critical — never on a startup read.
    if t == Tier::Critical && prev.is_some() {
        anim::nudge(&ui.slide);
    }
}

/// Waybar's icon pick: linear 10 % buckets, with the two mains states
/// taking their own glyph (unit-tested).
fn icon(capacity: u8, state: ChargeState) -> &'static str {
    match state {
        ChargeState::Charging => ICON_CHARGING,
        ChargeState::Full | ChargeState::Idle => ICON_PLUGGED,
        ChargeState::Discharging | ChargeState::Unknown => {
            ICONS[(capacity as usize / 10).min(ICONS.len() - 1)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_buckets_cover_the_range() {
        assert_eq!(icon(0, ChargeState::Discharging), "󰂎");
        assert_eq!(icon(9, ChargeState::Discharging), "󰂎");
        assert_eq!(icon(55, ChargeState::Discharging), "󰁾");
        assert_eq!(icon(100, ChargeState::Discharging), "󰁹");
        // Out-of-spec capacity must not index past the table.
        assert_eq!(icon(255, ChargeState::Discharging), "󰁹");
    }

    #[test]
    fn charging_overrides_the_bucket() {
        assert_eq!(icon(3, ChargeState::Charging), ICON_CHARGING);
        assert_eq!(icon(100, ChargeState::Charging), ICON_CHARGING);
    }

    #[test]
    fn tiers_step_on_the_spec_thresholds() {
        assert_eq!(tier(100, false), Tier::Rest);
        assert_eq!(tier(31, false), Tier::Rest);
        assert_eq!(tier(30, false), Tier::Warning);
        assert_eq!(tier(16, false), Tier::Warning);
        assert_eq!(tier(15, false), Tier::Critical);
        assert_eq!(tier(0, false), Tier::Critical);
    }

    #[test]
    fn charging_stands_every_tier_down() {
        // Stand-down table: warn and critical both clear on charger
        // connect — the bolt at 5 % is a resting gray glyph.
        assert_eq!(tier(30, true), Tier::Rest);
        assert_eq!(tier(5, true), Tier::Rest);
    }

    /// A bar is built again when its output comes back, and UPower's
    /// observer list outlives it: the dropped bar's battery segment must be
    /// freed. Needs a battery on the system bus; skipped without one.
    #[test]
    fn a_dropped_battery_segment_is_freed() {
        swaypplet_ui::gtk_test::run("battery segment freed", || {
            let Some(segment) = build(|_| {}) else {
                eprintln!("no battery: battery segment not exercised");
                return;
            };
            swaypplet_ui::gtk_test::assert_freed("battery segment", segment);
        });
    }
}
