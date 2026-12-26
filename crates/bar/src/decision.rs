//! Decision slot — the bar's center occupant (docs/BAR.md).
//!
//! Empty at nominal, and empty means "nothing needs you". It has one
//! standing occupant, the critical battery (red, stand-down on charger
//! connect), behind a GtkRevealer.
//!
//! Cadence: renders only on the battery segment's existing 30 s poll, which
//! feeds this slot through `set_battery` — no poll of its own. Charger
//! connect therefore clears within one battery poll; sysfs has no edge to
//! subscribe to here.
//!
//! The one transient tenant (docs/BAR.md): volume/brightness OSD
//! interjections. `interject` overlays the standing occupant on a
//! crossfaded Stack page — never destroying it — with icon + eased
//! hairline + value, the hairline filling left-to-right off a full-width
//! track exactly like the standalone OSD's ProgressBar (`posture_osd`);
//! repeated keypresses retarget the ease so they read as one continuous
//! sweep, and 1.5 s after the last press the slot yields back to the
//! battery, or to nothing.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;

use crate::battery::CRITICAL_PCT;
use posture_system::{power, power::BatteryState};
use posture_ui::anim;
use posture_ui::ui;

/// OSD interjection: decay after the last keypress (matches the center
/// card's `OSD_TIMEOUT_MS`) and the per-press hairline ease.
const OSD_DECAY_MS: u64 = 1500;
const HAIRLINE_WIDTH: i32 = 64;

/// What the slot says about the battery ("13% · 1h 5m"), or `None` while the
/// battery needs nothing: above the critical level, or on the charger.
fn battery_warning(capacity: u8, charging: bool, time_left: Option<String>) -> Option<String> {
    (capacity <= CRITICAL_PCT && !charging).then(|| match time_left {
        Some(t) => format!("{capacity}% · {t}"),
        None => format!("{capacity}%"),
    })
}

struct Inner {
    revealer: gtk4::Revealer,
    /// Battery page under the interjection page; crossfade between them.
    stack: gtk4::Stack,
    root: gtk4::Box,
    text: gtk4::Label,
    /// The battery is critical, so the slot belongs to it.
    critical: Cell<bool>,
    // ── OSD interjection (transient tenant) ─────────────────────────────
    osd_page: gtk4::Box,
    osd_icon: gtk4::Label,
    osd_text: gtk4::Label,
    hairline: gtk4::DrawingArea,
    /// Fraction the draw func paints; eased toward the latest keypress.
    hair_shown: anim::Tween,
    interjecting: Cell<bool>,
    decay: posture_base_core::spawn::Timeout,
}

/// Cheap handle, owned by the bar window.
#[derive(Clone)]
pub struct DecisionSlot {
    inner: Rc<Inner>,
}

impl DecisionSlot {
    pub fn build() -> Self {
        // Battery critical owns the slot in red: the one "act now".
        let marker = gtk4::Label::new(Some("󰂃"));
        ui::set_weight(&marker, ui::Weight::Strong);
        let text = gtk4::Label::new(None);
        let root = ui::hbox(3);
        ui::segment::adopt_elevated(&root);
        root.add_css_class("bar-decision");
        ui::set_danger(&root, true);
        root.append(&marker);
        root.append(&text);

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
        posture_ui::ui::set_numeric(&osd_text, true);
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
            posture_tokens::motion::STATE,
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
            posture_tokens::motion::EXPAND,
        );
        revealer.set_child(Some(&stack));

        Self {
            inner: Rc::new(Inner {
                revealer,
                stack,
                root,
                text,
                critical: Cell::new(false),
                osd_page,
                osd_icon,
                osd_text,
                hairline,
                hair_shown,
                interjecting: Cell::new(false),
                decay: posture_base_core::spawn::Timeout::new(),
            }),
        }
    }

    pub fn widget(&self) -> &gtk4::Revealer {
        &self.inner.revealer
    }

    /// Battery input, fed from the battery segment's existing 30 s poll
    /// (`battery.rs`) — the slot adds no poll of its own.
    pub fn set_battery(&self, bat: &BatteryState) {
        self.set_warning(battery_warning(
            bat.capacity,
            bat.charging,
            power::time_to_empty_text(bat),
        ));
    }

    fn set_warning(&self, warning: Option<String>) {
        let inner = &self.inner;
        inner.critical.set(warning.is_some());
        // A battery that no longer warns keeps its last words while the
        // slot closes on them.
        if let Some(text) = warning {
            inner.text.set_text(&text);
        }
        // The transient tenant holds the slot; it settles at yield time.
        if !inner.interjecting.get() {
            self.settle();
        }
    }

    /// Show the battery's page, or close the slot on whatever it shows.
    fn settle(&self) {
        let inner = &self.inner;
        let critical = inner.critical.get();
        if critical {
            inner.stack.set_visible_child(&inner.root);
        }
        inner.revealer.set_reveal_child(critical);
    }

    /// OSD interjection (the only transient tenant): show icon + hairline +
    /// value over the battery's page, retargeting the eased fraction on
    /// every keypress, and arm the 1.5 s decay.
    pub fn interject(&self, icon: &str, fraction: f64, text: &str) {
        let inner = &self.inner;
        inner.osd_icon.set_text(icon);
        inner.osd_text.set_text(text);
        self.animate_hairline(fraction);
        inner.interjecting.set(true);
        inner.stack.set_visible_child(&inner.osd_page);
        inner.revealer.set_reveal_child(true);
        let slot = self.clone();
        inner
            .decay
            .arm(Duration::from_millis(OSD_DECAY_MS), move || {
                slot.yield_back()
            });
    }

    /// Decay: hand the slot back to the battery, or to nothing.
    fn yield_back(&self) {
        self.inner.interjecting.set(false);
        self.settle();
    }

    /// Ease the hairline toward `target` over 150 ms so repeated
    /// keypresses read as one continuous sweep; reduced motion jumps.
    fn animate_hairline(&self, target: f64) {
        let hairline = self.inner.hairline.clone();
        self.inner
            .hair_shown
            .to(target, posture_tokens::motion::STATE, move || {
                hairline.queue_draw()
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_critical_battery_off_the_charger_warns() {
        let left = || Some("1h 5m".to_string());
        assert_eq!(
            battery_warning(CRITICAL_PCT, false, left()).as_deref(),
            Some("15% · 1h 5m")
        );
        // No estimate yet: the level alone.
        assert_eq!(battery_warning(13, false, None).as_deref(), Some("13%"));
        assert_eq!(battery_warning(CRITICAL_PCT + 1, false, left()), None);
        // Charger connect stands it down at any level.
        assert_eq!(battery_warning(3, true, None), None);
    }

    /// A volume key shows over the warning and gives the slot back to it;
    /// with a healthy battery it gives the slot back to nothing.
    #[test]
    fn a_volume_key_gives_the_slot_back_to_the_battery() {
        posture_ui::gtk_test::run("decision slot tenants", || {
            let slot = DecisionSlot::build();
            let inner = slot.inner.clone();
            let shows = |page: &gtk4::Box| {
                inner.revealer.reveals_child()
                    && inner.stack.visible_child().as_ref() == Some(page.upcast_ref())
            };
            assert!(!inner.revealer.reveals_child(), "empty at nominal");

            slot.set_warning(Some("13%".into()));
            assert!(shows(&inner.root));
            slot.interject("x", 0.5, "50%");
            assert!(shows(&inner.osd_page));
            // A battery poll during the interjection waits for its end.
            slot.set_warning(Some("12%".into()));
            assert!(shows(&inner.osd_page));
            slot.yield_back();
            assert!(shows(&inner.root));
            assert_eq!(inner.text.text(), "12%");

            // The charger, then a volume key, then nothing.
            slot.set_warning(None);
            assert!(!inner.revealer.reveals_child());
            slot.interject("x", 0.6, "60%");
            assert!(shows(&inner.osd_page));
            slot.yield_back();
            assert!(!inner.revealer.reveals_child());

            // A battery that turns critical under a volume key.
            slot.interject("x", 0.7, "70%");
            slot.set_warning(Some("15%".into()));
            assert!(shows(&inner.osd_page));
            slot.yield_back();
            assert!(shows(&inner.root));
            inner.decay.cancel();
        });
    }

    #[test]
    fn a_dropped_slot_is_freed() {
        posture_ui::gtk_test::run("decision slot freed", || {
            let slot = DecisionSlot::build();
            slot.set_warning(Some("13%".into()));
            let widget = slot.widget().clone();
            drop(slot);
            posture_ui::gtk_test::assert_freed("decision slot", widget);
        });
    }
}
