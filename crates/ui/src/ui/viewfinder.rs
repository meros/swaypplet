//! Viewfinder pill and Triptych lane chrome for Aperture Phase V3.
//!
//! `ui::viewfinder(&entry)`, `ui::lane(title)`, `ui::alt_keycap(n)`,
//! `ui::preview_card()`, `ui::preview_calc(text)`, plus typed state setters
//! (`set_viewfinder_glyph`, `set_viewfinder_chip`, `set_lane_active`,
//! `set_alt_hints`).

use gtk4::prelude::*;

use super::card::{self, Card};
use super::class::toggle;
use super::field::entry;
use super::scroll_fade::scroll_fade;
use super::text::{Tone, overline};
use super::{hbox, vbox};

/// The persistent floating glass search pill (`#viewfinder`): morphing aperture
/// glyph on the left, borderless `SearchEntry` in the center, optional mode
/// chip, and recessed Settings cog on the right.
#[derive(Clone)]
pub struct Viewfinder {
    pub root: gtk4::Box,
    pub glyph: gtk4::Label,
    pub ghost: gtk4::Label,
    pub chip: gtk4::Label,
    pub cog: gtk4::Button,
}

/// Build the `#viewfinder` floating glass pill around `search_entry`.
pub fn viewfinder(search_entry: &gtk4::SearchEntry) -> Viewfinder {
    let root = hbox(4);
    root.set_widget_name("viewfinder");
    card::adopt(&root, Card::Floating);
    root.add_css_class("ui-viewfinder");
    root.add_css_class("rest");
    root.set_valign(gtk4::Align::Fill);
    root.set_hexpand(true);

    let glyph = gtk4::Label::new(Some("󰍉"));
    glyph.add_css_class("ui-viewfinder-glyph");
    glyph.set_valign(gtk4::Align::Center);
    glyph.set_halign(gtk4::Align::Center);

    entry::set_bare(search_entry, true);
    search_entry.set_hexpand(true);
    search_entry.set_valign(gtk4::Align::Center);
    // Hide GtkSearchEntry's built-in leading search icon so the morphing
    // aperture glyph is the single leading mark (the trailing clear button
    // stays untouched).
    if let Some(first) = search_entry.first_child()
        && first.is::<gtk4::Image>()
    {
        first.set_visible(false);
    }

    let ghost = gtk4::Label::new(None);
    ghost.add_css_class("ui-viewfinder-ghost");
    ghost.set_valign(gtk4::Align::Center);
    ghost.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    ghost.set_visible(false);

    let chip = gtk4::Label::new(None);
    chip.add_css_class("ui-viewfinder-chip");
    chip.set_valign(gtk4::Align::Center);
    chip.set_visible(false);

    let cog_glyph = gtk4::Label::new(Some("󰒓"));
    cog_glyph.set_halign(gtk4::Align::Center);
    cog_glyph.set_valign(gtk4::Align::Center);
    let cog = gtk4::Button::new();
    cog.set_child(Some(&cog_glyph));
    cog.add_css_class("ui-viewfinder-cog");
    cog.set_valign(gtk4::Align::Center);
    cog.set_tooltip_text(Some("Settings (Ctrl+,)"));
    // Keep keyboard Tab dedicated to Triptych lane switching; settings is
    // reachable via click or Ctrl+,.
    cog.set_focusable(false);

    root.append(&glyph);
    root.append(search_entry);
    root.append(&ghost);
    root.append(&chip);
    root.append(&cog);

    Viewfinder {
        root,
        glyph,
        ghost,
        chip,
        cog,
    }
}

/// Toggle the hero `Phase::Rest` paint state on `#viewfinder` (inset focus-ring
/// rim, dark glass scrim, and light floating shadow while floating alone on the
/// desktop).
pub fn set_viewfinder_rest(vf: &Viewfinder, rest: bool) {
    toggle(&vf.root, "rest", rest);
}

/// Update the viewfinder's leading morphing aperture glyph and active accent.
pub fn set_viewfinder_glyph(vf: &Viewfinder, icon: &str, active: bool) {
    if vf.glyph.label() != icon {
        vf.glyph.set_label(icon);
    }
    toggle(&vf.glyph, "active", active);
}

/// Show or hide the compact active-mode chip inside the viewfinder.
pub fn set_viewfinder_chip(vf: &Viewfinder, text: Option<&str>) {
    match text {
        Some(t) if !t.is_empty() => {
            if vf.chip.label() != t {
                vf.chip.set_label(t);
            }
            vf.chip.set_visible(true);
        }
        _ => vf.chip.set_visible(false),
    }
}

/// Show or hide the inline `Tab` ghost completion cue inside `#viewfinder`.
pub fn set_viewfinder_ghost(vf: &Viewfinder, text: Option<&str>) {
    match text {
        Some(t) if !t.is_empty() => {
            if vf.ghost.label() != t {
                vf.ghost.set_label(t);
            }
            vf.ghost.set_visible(true);
        }
        _ => vf.ghost.set_visible(false),
    }
}

/// Dock `#viewfinder` seamlessly into a flush-top host slab (such as
/// `QuakeCurtain`) by suppressing its standalone `.ui-card` glass outline so
/// the host slab submits a single non-overlapping `[0, 0, R, R]` compositor
/// shape while `#viewfinder` retains `SearchEntry` focus without reparenting.
pub fn set_viewfinder_docked(vf: &Viewfinder, docked: bool) {
    if vf.root.has_css_class("docked") == docked {
        return;
    }
    toggle(&vf.root, "docked", docked);
    toggle(&vf.root, "ui-card", !docked);
    crate::effect_shape::moved(&vf.root);
}

/// One air-gapped Liquid Glass lane slab in the 3-Lane Triptych.
#[derive(Clone)]
pub struct Lane {
    pub root: gtk4::Box,
    pub head: gtk4::Box,
    pub title: gtk4::Label,
    pub count: gtk4::Label,
    pub body: gtk4::Box,
    pub scroller: gtk4::ScrolledWindow,
}

/// Construct one Triptych glass lane with an overline header, tabular count,
/// and edge-faded scrolling body.
pub fn lane(title_text: &str) -> Lane {
    let root = vbox(2);
    card::adopt(&root, Card::Floating);
    root.add_css_class("ui-lane");
    root.set_overflow(gtk4::Overflow::Hidden);

    let head = hbox(2);
    head.add_css_class("ui-lane-head");

    let title = overline(title_text, Tone::Faint);
    title.set_hexpand(true);
    title.set_xalign(0.0);
    title.set_valign(gtk4::Align::Center);

    let count = gtk4::Label::new(None);
    count.add_css_class("ui-lane-count");
    count.set_valign(gtk4::Align::Center);
    count.set_visible(false);

    head.append(&title);
    head.append(&count);

    let body = vbox(1);
    body.set_hexpand(true);

    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::External)
        .propagate_natural_width(false)
        .vexpand(true)
        .min_content_height(0)
        .child(&body)
        .build();

    root.append(&head);
    root.append(&scroll_fade(&scroller));

    Lane {
        root,
        head,
        title,
        count,
        body,
        scroller,
    }
}

/// Mark a Triptych lane slab as the currently active keyboard lane.
pub fn set_lane_active(lane: &impl IsA<gtk4::Widget>, active: bool) {
    toggle(lane, "active", active);
}

/// Illuminate `Alt+1..9` direct-fire keycap badges inside a Triptych lane while
/// `Alt` is held.
pub fn set_alt_hints(lane: &impl IsA<gtk4::Widget>, held: bool) {
    toggle(lane, "alt-hints", held);
}

/// Compact `1..9` keycap badge for `Alt+N` direct-fire rows.
pub fn alt_keycap(n: usize) -> gtk4::Label {
    let l = gtk4::Label::new(Some(&n.to_string()));
    l.add_css_class("ui-alt-keycap");
    l.set_valign(gtk4::Align::Center);
    l.set_halign(gtk4::Align::Center);
    l
}

/// Recessed contextual preview container inside the Right Triptych lane.
pub fn preview_card() -> gtk4::Box {
    let b = vbox(2);
    b.add_css_class("ui-preview-card");
    b
}

/// Tabular display-scale calculator answer inside a preview card.
pub fn preview_calc(answer: &str) -> gtk4::Label {
    let l = gtk4::Label::new(Some(answer));
    l.add_css_class("ui-preview-calc");
    l.set_xalign(0.0);
    l.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    l
}
