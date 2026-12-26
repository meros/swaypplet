//! Start button — the start glyph (NixOS's snowflake there) at the bar's far left, opening
//! the start-menu panel.

use std::rc::Rc;

use gtk4::prelude::*;

use posture_ui::ui;
use posture_ui::ui::icons;

pub fn build(toggle_panel: Rc<dyn Fn()>) -> gtk4::Button {
    // A segment of its own, the glyph faint: the resting bar carries no
    // hue and little ink, so colour anywhere is itself the message. The
    // glyph comes up to ink under the pointer.
    let glyph = gtk4::Label::new(Some(if posture_host::Host::here().nixos {
        icons::START_NIXOS
    } else {
        icons::START
    }));
    ui::glyph::adopt(&glyph, ui::Text::TitleSm, ui::Tone::Muted);
    let btn = gtk4::Button::builder()
        .child(&glyph)
        .css_classes(["bar-start"])
        .build();
    ui::segment::adopt(&btn, false);
    btn.connect_clicked(move |_| toggle_panel());
    btn
}
