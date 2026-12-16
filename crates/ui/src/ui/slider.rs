//! Slider, switch and check: controls that hold a value.
//!
//! `ui::slider_row(..)`, `ui::slider::adopt(&scale, Density, Arrows)`,
//! `ui::switch()`, `ui::switch_row(..)`, `ui::check(label)`;
//! `ui::set_over_range` at runtime.

use gtk4::prelude::*;
use gtk4::{Align, Orientation};

use super::class::toggle;
use super::{Face, Kind, Row, Size, button_with, hbox, row};

/// How much room a slider takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    /// A slider that owns its row: the full knob.
    Normal,
    /// One of a dense column of them: a smaller knob, less air.
    Dense,
}

/// Which arrow keys a slider takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrows {
    /// All four change the value (GTK's own): a slider in a form.
    All,
    /// Only ← and → change the value; ↑ and ↓ move focus, as they do
    /// around it. A slider in a grid of controls (the Helm), where ↑ ↓
    /// must walk the grid.
    Sideways,
}

/// Style a scale the caller built as the component slider.
pub fn adopt(s: &gtk4::Scale, density: Density, arrows: Arrows) {
    s.add_css_class("ui-slider");
    if density == Density::Dense {
        s.add_css_class("dense");
    }
    if arrows == Arrows::Sideways {
        pass_up_down(s);
    }
}

/// ↑ and ↓ move focus off the slider instead of its value. Taken in the
/// capture phase, before the range's own key bindings.
fn pass_up_down(s: &gtk4::Scale) {
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = s.downgrade();
    keys.connect_key_pressed(move |_, key, _, mods| {
        let dir = match key {
            gtk4::gdk::Key::Up | gtk4::gdk::Key::KP_Up => gtk4::DirectionType::Up,
            gtk4::gdk::Key::Down | gtk4::gdk::Key::KP_Down => gtk4::DirectionType::Down,
            _ => return gtk4::glib::Propagation::Proceed,
        };
        if !mods.is_empty() {
            return gtk4::glib::Propagation::Proceed;
        }
        if let Some(root) = weak.upgrade().and_then(|s| s.root()) {
            root.upcast_ref::<gtk4::Widget>().child_focus(dir);
        }
        gtk4::glib::Propagation::Stop
    });
    s.add_controller(keys);
}

/// Past the normal range (volume over 100 %): the fill turns warning.
pub fn set_over_range(s: &gtk4::Scale, over: bool) {
    toggle(s, "over", over);
}

/// A muted stream or device: the fill steps back to disabled ink so it does
/// not contradict a muted icon.
pub fn set_muted(s: &gtk4::Scale, muted: bool) {
    toggle(s, "muted", muted);
}

pub struct SliderRow {
    pub root: gtk4::Box,
    pub icon: gtk4::Label,
    pub scale: gtk4::Scale,
    pub value: gtk4::Label,
}

/// A slider in a full-width row of its own (principle: sliders own a row).
pub fn slider_row(icon: &str, min: f64, max: f64, step: f64) -> SliderRow {
    let root = hbox(4);
    root.add_css_class("ui-slider-row");
    let icon_l = gtk4::Label::new(Some(icon));
    icon_l.add_css_class("ui-slider-icon");
    let scale = gtk4::Scale::with_range(Orientation::Horizontal, min, max, step);
    adopt(&scale, Density::Normal, Arrows::Sideways);
    scale.set_hexpand(true);
    scale.set_draw_value(false);
    let value = gtk4::Label::new(None);
    value.add_css_class("ui-slider-value");
    value.set_xalign(1.0);
    root.append(&icon_l);
    root.append(&scale);
    root.append(&value);
    SliderRow {
        root,
        icon: icon_l,
        scale,
        value,
    }
}

impl SliderRow {
    /// Turn the row's icon into a flat button (mute, say). The glyph stays
    /// the row's icon label, so callers keep setting it there.
    pub fn icon_button(&self, tooltip: &str) -> gtk4::Button {
        self.root.remove(&self.icon);
        let b = button_with(
            Face::Icon {
                child: self.icon.upcast_ref(),
                tooltip,
            },
            Kind::Flat,
            Size::Normal,
        );
        self.root.prepend(&b);
        b
    }
}

/// A level: one value on one line inside a card's band (the Helm's volume
/// and brightness, spec §3.5). `lead` sits first (a mute button, an inert
/// glyph), then the slider, the value in tabular figures, and the chevron
/// that opens where the value is set in full.
pub struct Level {
    pub root: gtk4::Box,
    pub scale: gtk4::Scale,
    pub value: gtk4::Label,
    pub open: gtk4::Button,
}

pub fn level(
    lead: &impl IsA<gtk4::Widget>,
    adjustment: &gtk4::Adjustment,
    open_tooltip: &str,
) -> Level {
    let root = hbox(3);
    root.add_css_class("ui-level");
    let scale = gtk4::Scale::new(Orientation::Horizontal, Some(adjustment));
    adopt(&scale, Density::Dense, Arrows::Sideways);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_valign(Align::Center);
    let value = super::text("", super::Text::Label, super::Tone::Faint);
    super::set_numeric(&value, true);
    value.add_css_class("ui-level-value");
    value.set_xalign(1.0);
    value.set_width_chars(5);
    let chevron = gtk4::Image::builder()
        .icon_name("pan-end-symbolic")
        .pixel_size(14)
        .build();
    let open = button_with(
        Face::Icon {
            child: chevron.upcast_ref(),
            tooltip: open_tooltip,
        },
        Kind::Flat,
        Size::Small,
    );
    open.add_css_class("ui-level-open");
    open.set_valign(Align::Center);
    root.append(lead);
    root.append(&scale);
    root.append(&value);
    root.append(&open);
    Level {
        root,
        scale,
        value,
        open,
    }
}

pub fn switch() -> gtk4::Switch {
    let s = gtk4::Switch::new();
    s.add_css_class("ui-switch");
    s.set_valign(Align::Center);
    s
}

/// A row with a switch at its end.
pub fn switch_row(title: &str, subtitle: &str) -> (Row, gtk4::Switch) {
    let r = row("", title, subtitle);
    let s = switch();
    r.end.append(&s);
    (r, s)
}

/// A check box with its label; accent when checked.
///
/// A component of the system with no surface using it since the Glass
/// tab lost its fill checks; kept, with its stylesheet, for the next one.
#[allow(dead_code)]
pub fn check(label: &str) -> gtk4::CheckButton {
    let c = gtk4::CheckButton::with_label(label);
    c.add_css_class("ui-check");
    c
}
