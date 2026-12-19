//! Clock module — rightmost segment of the bar's instrument track.
//!
//! Ticks are one-shot timers aimed at the next minute boundary instead of
//! a free-running 60 s interval: every fire re-aims, so timer drift can
//! never let the readout lag the wall clock. Click toggles the alt format
//! (ISO date instead of time).
//!
//! Typographic hierarchy: the time itself is the calm primary anchor
//! (strong ink, tabular numerals, no redundant clock glyph per BAR_VISION),
//! while the optional date beside it sits one step quieter at label size
//! and muted tone. Clicking switches to the ISO date with a faint calendar
//! glyph so the alt mode is unmistakable at a glance.
//!
//! The format comes from the Bar tab of the settings pane
//! (`settings::store::Bar`): 24-hour or 12-hour, and whether the date rides
//! beside the time. Both are read at every tick, so a change lands on the
//! next minute at the latest and, through the observer, at once.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_model::{store, store::Bar};
use swaypplet_ui::ui;

// Nerd Font: md-calendar (shown only in click-to-ISO-date alt mode).
const ICON_DATE: &str = "󰃮";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClockView {
    /// Calendar glyph in alt ISO-date mode; `None` in normal time mode.
    icon: Option<&'static str>,
    /// Primary readout: time (`14:05`, `2:05 PM`) or ISO date (`2026-08-02`).
    primary: String,
    /// Secondary date beside the time (`Sun 2 Aug`), when `bar.clock_date` is on.
    secondary: Option<String>,
}

pub fn build() -> gtk4::Button {
    let icon = gtk4::Label::builder().visible(false).build();
    ui::glyph::adopt(&icon, ui::Text::Label, ui::Tone::Faint);

    let primary = gtk4::Label::new(None);
    ui::set_text_style(&primary, ui::Text::Body, ui::Tone::Fg);
    ui::set_weight(&primary, ui::Weight::Strong);
    ui::set_numeric(&primary, true);

    let secondary = gtk4::Label::builder().visible(false).build();
    ui::set_text_style(&secondary, ui::Text::Label, ui::Tone::Muted);

    let content = ui::hbox(3);
    content.append(&icon);
    content.append(&primary);
    content.append(&secondary);

    let btn = gtk4::Button::builder()
        .child(&content)
        .css_classes(["bar-seg", "bar-clock"])
        .build();
    ui::segment::adopt(&btn, false);

    let show_date = Rc::new(Cell::new(false));

    // `false` once the button is gone (output unplugged) — the tick chain
    // ends itself instead of re-arming forever.
    let update: Rc<dyn Fn() -> bool> = {
        let weak_icon = icon.downgrade();
        let weak_primary = primary.downgrade();
        let weak_secondary = secondary.downgrade();
        let show_date = show_date.clone();
        Rc::new(move || {
            let (Some(icon), Some(primary), Some(secondary)) = (
                weak_icon.upgrade(),
                weak_primary.upgrade(),
                weak_secondary.upgrade(),
            ) else {
                return false;
            };
            if let Ok(now) = glib::DateTime::now_local() {
                let bar = store::with(|s| s.bar());
                let view = clock_view(&now, show_date.get(), &bar);
                match view.icon {
                    Some(g) => {
                        icon.set_label(g);
                        icon.set_visible(true);
                    }
                    None => icon.set_visible(false),
                }
                primary.set_label(&view.primary);
                match view.secondary {
                    Some(s) => {
                        secondary.set_label(&s);
                        secondary.set_visible(true);
                    }
                    None => secondary.set_visible(false),
                }
            }
            true
        })
    };

    update();
    {
        let update = update.clone();
        btn.connect_clicked(move |_| {
            show_date.set(!show_date.get());
            update();
        });
    }
    {
        let update = update.clone();
        store::watch(&btn, move |_| {
            update();
        });
    }
    schedule_tick(update);

    btn
}

/// Arm a one-shot for the next minute boundary; each fire updates and
/// re-arms while the widget is alive.
fn schedule_tick(update: Rc<dyn Fn() -> bool>) {
    let delay = swaypplet_base_core::time::until_next_minute(swaypplet_base_core::time::now());
    glib::timeout_add_local_once(delay, move || {
        if update() {
            schedule_tick(update);
        }
    });
}

/// Structured clock parts for `now` in the active format (unit-tested).
///
/// The alt view is always the ISO date, whatever the settings say: it is
/// the one you click for, and it is there to be copied.
fn clock_view(now: &glib::DateTime, show_date: bool, bar: &Bar) -> ClockView {
    if show_date {
        return ClockView {
            icon: Some(ICON_DATE),
            primary: now
                .format("%Y-%m-%d")
                .map(|s| s.to_string())
                .unwrap_or_default(),
            secondary: None,
        };
    }
    let time_fmt = if bar.clock_24h { "%H:%M" } else { "%-I:%M %p" };
    let primary = now
        .format(time_fmt)
        .map(|s| s.to_string())
        .unwrap_or_default();
    let secondary = bar
        .clock_date
        .then(|| now.format("%a %-d %b").ok().map(|s| s.to_string()))
        .flatten();
    ClockView {
        icon: None,
        primary,
        secondary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(iso: &str) -> glib::DateTime {
        glib::DateTime::from_iso8601(iso, None).expect("valid fixture timestamp")
    }

    #[test]
    fn time_format_is_hours_minutes() {
        assert_eq!(
            clock_view(&at("2026-08-02T14:05:09+02:00"), false, &Bar::default()),
            ClockView {
                icon: None,
                primary: "14:05".into(),
                secondary: None,
            }
        );
    }

    #[test]
    fn alt_format_is_iso_date_whatever_the_settings() {
        let bar = Bar {
            clock_24h: false,
            clock_date: true,
            ..Bar::default()
        };
        assert_eq!(
            clock_view(&at("2026-08-02T14:05:09+02:00"), true, &bar),
            ClockView {
                icon: Some(ICON_DATE),
                primary: "2026-08-02".into(),
                secondary: None,
            }
        );
    }

    #[test]
    fn twelve_hour_and_the_date_beside_the_time() {
        let bar = Bar {
            clock_24h: false,
            clock_date: true,
            ..Bar::default()
        };
        assert_eq!(
            clock_view(&at("2026-08-02T14:05:09+02:00"), false, &bar),
            ClockView {
                icon: None,
                primary: "2:05 PM".into(),
                secondary: Some("Sun 2 Aug".into()),
            }
        );
        let bar = Bar {
            clock_date: true,
            ..Bar::default()
        };
        assert_eq!(
            clock_view(&at("2026-08-02T09:05:09+02:00"), false, &bar),
            ClockView {
                icon: None,
                primary: "09:05".into(),
                secondary: Some("Sun 2 Aug".into()),
            }
        );
    }
}
