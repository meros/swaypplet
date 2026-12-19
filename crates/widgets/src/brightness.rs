use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_system::brightness;
use swaypplet_ui::ui;
use swaypplet_ui::ui::icons;

type OnBacklight = Rc<RefCell<Vec<Box<dyn Fn(bool)>>>>;

// ── BrightnessSection ─────────────────────────────────────────────────────────

pub struct BrightnessSection {
    section: ui::Section,
    scale: gtk4::Scale,
    pct_label: gtk4::Label,
    /// Guard flag: true while `refresh()` is programmatically updating the scale
    /// so the value-changed handler does not call `brightnessctl set` in response.
    updating: Rc<RefCell<bool>>,
    /// The slider row, and what stands in its place without a backlight.
    row: gtk4::Box,
    none: gtk4::Label,
    /// Told whether there is a backlight, after each read (the Helm's
    /// brightness level, which gives way to "No backlight" too).
    on_backlight: OnBacklight,
}

impl BrightnessSection {
    pub fn new() -> Self {
        let section = ui::section(icons::BRIGHTNESS, "Brightness", "0%");
        ui::glyph::adopt(&section.icon, ui::Text::Title, ui::Tone::Fg);

        // ── Brightness row (inside the section body) ──────────────────────────
        let row = ui::slider_row(icons::BRIGHTNESS, 1.0, 100.0, 1.0);
        ui::glyph::adopt(&row.icon, ui::Text::Title, ui::Tone::Fg);
        let scale = row.scale.clone();
        // Same rail furniture as the volume scale (`audio.rs`): quarter
        // ticks plus one labelled reference. Both scales are hoisted into the
        // start menu's telemetry ribbon side by side, and one rail with ticks
        // beside one without read as two different kinds of control.
        // The label sits at the midpoint rather than the end, where a wide
        // glyph would hang off the rail in a narrow pill.
        for at in [1.0, 25.0, 75.0, 100.0] {
            scale.add_mark(at, gtk4::PositionType::Bottom, None);
        }
        scale.add_mark(50.0, gtk4::PositionType::Bottom, Some("50%"));

        let pct_label = row.value.clone();
        pct_label.set_text("0%");
        pct_label.set_width_chars(5);

        section.body.append(&row.root);
        // A desktop monitor has no backlight this can drive: say so rather
        // than show a slider that moves nothing (A6).
        let none = ui::text("No backlight", ui::Text::Label, ui::Tone::Muted);
        none.set_xalign(0.0);
        none.set_visible(false);
        section.body.append(&none);

        let updating = Rc::new(RefCell::new(false));

        // ── Scale signal ──────────────────────────────────────────────────────
        {
            let upd = updating.clone();
            let lbl = pct_label.clone();
            scale.connect_value_changed(move |s| {
                if *upd.borrow() {
                    return;
                }
                let value = s.value().round() as u32;
                brightness::set(value);
                lbl.set_text(&format!("{}%", value));
            });
        }

        let section = BrightnessSection {
            section,
            scale,
            pct_label,
            updating,
            row: row.root.clone(),
            none,
            on_backlight: Rc::default(),
        };
        section.refresh();
        section
    }

    /// Re-reads brightness from `brightnessctl` on a background thread and
    /// updates the UI when the result arrives.
    pub fn refresh(&self) {
        let updating = self.updating.clone();
        let scale = self.scale.clone();
        let pct_label = self.pct_label.clone();
        let summary_text = self.section.summary.clone();
        let (row, none, observers) = (
            self.row.clone(),
            self.none.clone(),
            self.on_backlight.clone(),
        );

        // No reading means no backlight to drive: the slider gives way to
        // "No backlight", and whoever shows a level is told.
        swaypplet_base_core::spawn::spawn_work(brightness::read, move |pct_opt| {
            let present = pct_opt.is_some();
            row.set_visible(present);
            none.set_visible(!present);
            if let Some(pct) = pct_opt {
                *updating.borrow_mut() = true;
                scale.set_value(pct as f64);
                pct_label.set_text(&format!("{}%", pct));
                summary_text.set_text(&format!("{}%", pct));
                *updating.borrow_mut() = false;
            } else {
                summary_text.set_text("No backlight");
            }
            for f in observers.borrow().iter() {
                f(present);
            }
        });
    }

    /// Run `f` with whether there is a backlight, after every read.
    pub fn connect_backlight(&self, f: impl Fn(bool) + 'static) {
        self.on_backlight.borrow_mut().push(Box::new(f));
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.section.root
    }

    /// Clone of the brightness `gtk4::Scale` (range 1–100) so it can be hoisted
    /// to the start-menu top level. The clone shares the same underlying
    /// `GtkAdjustment`, so reads/writes stay in sync with this section.
    pub fn brightness_scale(&self) -> gtk4::Scale {
        self.scale.clone()
    }
}
