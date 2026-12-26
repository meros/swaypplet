//! The read layer — one popover chassis for every bar mark
//! (docs/BAR.md).
//!
//! Ambient marks stay glyph-quiet (P5); prose lives here, opened by click
//! and only by click — nothing on the bar is hover-gated (P8). Each mark
//! fills the chassis with its own section (`battery.rs`, `media.rs`,
//! `pins.rs`, `name_editor.rs`).

use gtk4::prelude::*;

use posture_ui::ui;

/// The shared chassis: a top-anchored popover whose child is the card.
/// The card lives on the child, not the popover node: popup surfaces sit
/// outside swayfx's layer_effects list, so there is no frost behind them
/// and the card is the solid one (`Card::Solid`: the card's radius and
/// border, the raised fill).
pub fn chassis(parent: &impl IsA<gtk4::Widget>) -> (gtk4::Popover, gtk4::Box) {
    let body = ui::vbox(3);
    ui::card::adopt(&body, ui::Card::Solid);
    body.add_css_class("bar-popover-body");
    let popover = ui::popover(&body, gtk4::PositionType::Top);
    popover.set_parent(parent);
    // set_parent without a container: the popover must be unparented when
    // the parent dies or GTK warns about a finalized widget with children.
    let weak = popover.downgrade();
    parent.connect_destroy(move |_| {
        if let Some(popover) = weak.upgrade() {
            popover.unparent();
        }
    });
    (popover, body)
}

/// A popover's heading: small, tracked uppercase overline above what it names.
pub fn title(text: &str) -> gtk4::Label {
    ui::overline(text, ui::Tone::Muted)
}

/// Close the popover `inside` sits in.
pub fn close_card(inside: &impl IsA<gtk4::Widget>) {
    if let Some(popover) = inside
        .ancestor(gtk4::Popover::static_type())
        .and_downcast::<gtk4::Popover>()
    {
        popover.popdown();
    }
}
