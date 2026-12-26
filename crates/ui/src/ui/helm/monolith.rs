//! Braun Calculator Monolith chrome for Aperture Phase V3 (Phase 4).
//!
//! Centered `460 × 260 px` `Card::Floating` monolith directly beneath
//! `#viewfinder`:
//! - Recessed tabular display well (`--type-display` / `--type-display-sm`
//!   with `tnum`) showing the live expression, backend source caption (`Local ·
//!   0 ms` or async elephant `Units · FX`), and monumental answer.
//! - Tactile `↵ Copy` action pill that transitions to a semantic `--success`
//!   `"✓ Copied"` clipboard toast on `Enter` or click.
//! - Recent calculation tape strip of interactive chips (`Alt+1..5` recall or
//!   `↑`/`↓` selection).

use gtk4::prelude::*;

use super::viewfinder::alt_keycap;
use crate::ui::card::{self, Card};
use crate::ui::class::toggle;
use crate::ui::text::{Tone, overline};
use crate::ui::{hbox, vbox};

/// Centered Braun Calculator Monolith (`Card::Floating`) mounted in
/// `SpatialStage`.
#[derive(Clone)]
pub struct MonolithCard {
    pub root: gtk4::Box,
    pub screen: gtk4::Box,
    pub expr: gtk4::Label,
    pub source: gtk4::Label,
    pub answer: gtk4::Label,
    pub copy_btn: gtk4::Button,
    pub copy_label: gtk4::Label,
    pub tape_head: gtk4::Box,
    pub tape_list: gtk4::Box,
    pub hint: gtk4::Label,
}

/// One interactive recent-calculation chip inside the Monolith tape.
#[derive(Clone)]
pub struct MonolithTapeChip {
    pub root: gtk4::Box,
    pub keycap: gtk4::Label,
    pub expr: gtk4::Label,
    pub answer: gtk4::Label,
}

/// Construct the centered Braun Calculator Monolith (`Card::Floating`).
pub fn monolith_card() -> MonolithCard {
    let root = vbox(3);
    root.set_widget_name("monolith");
    card::adopt(&root, Card::Floating);
    root.add_css_class("ui-monolith");
    root.set_overflow(gtk4::Overflow::Hidden);

    // ── Recessed Braun tabular display well ──
    let screen = vbox(2);
    screen.add_css_class("ui-monolith-screen");
    screen.set_hexpand(true);

    let meta_row = hbox(2);
    meta_row.set_valign(gtk4::Align::Center);

    let expr = gtk4::Label::new(Some("Calculator"));
    expr.add_css_class("ui-monolith-expr");
    expr.set_hexpand(true);
    expr.set_xalign(0.0);
    expr.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let source = gtk4::Label::new(Some("Local · 0 ms"));
    source.add_css_class("ui-monolith-source");
    source.set_valign(gtk4::Align::Center);

    meta_row.append(&expr);
    meta_row.append(&source);

    let answer_row = hbox(3);
    answer_row.set_valign(gtk4::Align::Center);

    let answer = gtk4::Label::new(Some("0"));
    answer.add_css_class("ui-monolith-answer");
    answer.set_hexpand(true);
    answer.set_xalign(1.0);
    answer.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let copy_label = gtk4::Label::new(Some("↵ Copy"));
    copy_label.set_halign(gtk4::Align::Center);
    copy_label.set_valign(gtk4::Align::Center);
    let copy_btn = gtk4::Button::new();
    copy_btn.set_child(Some(&copy_label));
    copy_btn.add_css_class("ui-monolith-copy");
    copy_btn.set_valign(gtk4::Align::Center);
    copy_btn.set_focusable(false);
    copy_btn.set_cursor_from_name(Some("pointer"));
    copy_btn.set_tooltip_text(Some("Copy result to clipboard (Enter)"));

    answer_row.append(&answer);
    answer_row.append(&copy_btn);

    screen.append(&meta_row);
    screen.append(&answer_row);

    // ── Recent calculation tape ──
    let tape_head = hbox(2);
    tape_head.add_css_class("ui-monolith-tape-head");

    let tape_title = overline("Recent tape", Tone::Faint);
    tape_title.set_hexpand(true);
    tape_title.set_xalign(0.0);

    let hint = gtk4::Label::new(Some("Enter copy · Alt+1..5 recall"));
    hint.add_css_class("ui-monolith-hint");
    hint.set_xalign(1.0);

    tape_head.append(&tape_title);
    tape_head.append(&hint);

    let tape_list = vbox(1);
    tape_list.add_css_class("ui-monolith-tape");
    tape_list.set_hexpand(true);
    tape_list.set_vexpand(true);

    root.append(&screen);
    root.append(&tape_head);
    root.append(&tape_list);

    MonolithCard {
        root,
        screen,
        expr,
        source,
        answer,
        copy_btn,
        copy_label,
        tape_head,
        tape_list,
        hint,
    }
}

/// Construct one interactive recent-calculation tape chip (`slot_number` is
/// `1..=5` for `Alt+1..5` recall).
pub fn monolith_tape_chip(
    slot_number: usize,
    expr_text: &str,
    answer_text: &str,
) -> MonolithTapeChip {
    let root = hbox(2);
    root.add_css_class("ui-monolith-chip");
    root.set_hexpand(true);
    root.set_cursor_from_name(Some("pointer"));

    let keycap = alt_keycap(slot_number);

    let expr = gtk4::Label::new(Some(expr_text));
    expr.add_css_class("ui-monolith-chip-expr");
    expr.set_hexpand(true);
    expr.set_xalign(0.0);
    expr.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let answer = gtk4::Label::new(Some(answer_text));
    answer.add_css_class("ui-monolith-chip-answer");
    answer.set_xalign(1.0);
    answer.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    root.append(&keycap);
    root.append(&expr);
    root.append(&answer);

    MonolithTapeChip {
        root,
        keycap,
        expr,
        answer,
    }
}

/// Step the monumental answer label between `--type-display` (`compact = false`)
/// and `--type-display-sm` (`compact = true`) for long formatted numbers or
/// currency conversion strings.
pub fn set_monolith_compact(card: &MonolithCard, compact: bool) {
    toggle(&card.answer, "compact", compact);
}

/// Dim the display well when waiting for input or an async conversion.
pub fn set_monolith_muted(card: &MonolithCard, muted: bool) {
    toggle(&card.answer, "muted", muted);
}

/// Toggle the inline clipboard copy toast (`"✓ Copied"`) on [`MonolithCard`].
pub fn set_monolith_copied(card: &MonolithCard, copied: bool) {
    toggle(&card.copy_btn, "copied", copied);
    card.copy_label
        .set_label(if copied { "✓ Copied" } else { "↵ Copy" });
}

/// Mark a [`MonolithTapeChip`] as the keyboard-selected tape row.
pub fn set_monolith_chip_active(chip: &MonolithTapeChip, active: bool) {
    toggle(&chip.root, "active", active);
}
