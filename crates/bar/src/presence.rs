//! Presence module — walk-away readout on the instrument track.
//!
//! Shows what the idle manager is acting on: an eye while the ISH
//! human-presence sensor sees someone, a struck-through eye once it does not.
//! It earns bar space because presence now decides when the session locks, and
//! a lock with no visible cause (or a session that pointedly refuses to lock)
//! is otherwise unexplainable from the outside.
//!
//! Pushed, not polled. This used to read the sensor itself on a 1 Hz timer,
//! twice a tick for the value and the tooltip, and those reads run on the GTK
//! main thread for 250–400 ms apiece (see `swaypplet_system::presence`). A readout was
//! parking the main loop for roughly half of every second, and every keypress
//! that arrived in that window queued behind it. Nothing here touches the
//! device now; the idle manager owns it and this listens.
//!
//! Returns None on hardware without the sensor, and the track simply omits the
//! segment.

use gtk4::prelude::*;

use swaypplet_system::{presence, presence::Event};

// Nerd Font: md-eye / md-eye_off.
const ICON_PRESENT: &str = "󰈈";
const ICON_AWAY: &str = "󰈉";

pub fn build() -> Option<gtk4::Button> {
    // Whether the segment exists at all: a directory listing at startup.
    // Not `detect`, which opens the device the idle manager owns.
    if !presence::Presence::exists() {
        return None;
    }

    let label = gtk4::Label::new(Some(ICON_PRESENT));
    swaypplet_ui::ui::glyph::adopt(
        &label,
        swaypplet_ui::ui::Text::Body,
        swaypplet_ui::ui::Tone::Muted,
    );
    let btn = gtk4::Button::builder()
        .child(&label)
        .css_classes(["bar-seg"])
        .build();
    swaypplet_ui::ui::segment::adopt(&btn, false);

    let events = presence::subscribe();

    let weak_btn = btn.downgrade();
    let weak_label = label.downgrade();
    glib::spawn_future_local(async move {
        // Held between events so the tooltip can carry both without either
        // one arriving forcing a read of the other.
        let mut present: Option<bool> = None;
        let mut attention: Option<i32> = None;

        while let Ok(event) = events.recv().await {
            match event {
                Event::Changed(state) => present = Some(state),
                Event::Attention(value) => attention = Some(value),
                Event::Gone => (present, attention) = (None, None),
            }

            let (Some(btn), Some(label)) = (weak_btn.upgrade(), weak_label.upgrade()) else {
                return;
            };
            draw(&btn, &label, present, attention);
        }
    });

    Some(btn)
}

fn draw(btn: &gtk4::Button, label: &gtk4::Label, present: Option<bool>, attention: Option<i32>) {
    label.set_label(if present == Some(true) {
        ICON_PRESENT
    } else {
        ICON_AWAY
    });
    // Present sits muted with the rest of the passive instrument cluster
    // (brightening to ink under the pointer); away steps back to faint.
    let tone = if present == Some(true) {
        swaypplet_ui::ui::Tone::Muted
    } else {
        swaypplet_ui::ui::Tone::Faint
    };
    swaypplet_ui::ui::set_tone(label, tone);

    let attention = attention
        .map(|a| format!(", attention {a}"))
        .unwrap_or_default();
    btn.set_tooltip_text(Some(&match present {
        Some(true) => format!("Present{attention}"),
        Some(false) => format!("Away{attention}"),
        None => "Presence sensor unreadable".to_string(),
    }));
}
