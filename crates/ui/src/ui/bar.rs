//! The bar's components: categorical tones, the segmented track and its
//! segments, marks, the meter, the rail, and the receded group.
//!
//! `ui::segmented()`, `ui::segment::adopt(&w, quiet)`, `ui::mark(child,
//! quiet)`, `ui::mark::adopt(&b, quiet)`, `ui::meter::adopt(&area)`, `ui::rail(slot)`; the
//! `set_*` below at runtime.

use gtk4::prelude::*;
use gtk4::{Align, Orientation};

use super::class::{swap, toggle};

/// The categorical slots (§3.1): identity only, 1-based.
pub const CATEGORIES: usize = 6;

/// Text in a categorical tone, `n` in 1..=6; anything else clears it.
pub fn set_category(w: &impl IsA<gtk4::Widget>, n: usize) {
    let family: Vec<String> = (1..=CATEGORIES).map(|i| format!("ui-cat-{i}")).collect();
    let one = (1..=CATEGORIES).contains(&n).then(|| format!("ui-cat-{n}"));
    swap(w, family.iter().map(String::as_str), one.as_deref());
}

/// A precision 6 px geometric indicator dot in a categorical tone (`n` in
/// 1..=6; anything else falls back to the muted text tone). Optically
/// centred at every DPI without carrying font-metric weight.
pub fn dot(n: usize) -> gtk4::Box {
    let d = gtk4::Box::builder()
        .valign(Align::Center)
        .halign(Align::Center)
        .css_classes(["ui-dot"])
        .build();
    if (1..=CATEGORIES).contains(&n) {
        d.add_css_class(&format!("cat-{n}"));
    }
    d
}

/// A quiet, vertically inset hairline separating distinct functional groups
/// inside a segmented bar track (never between sibling icons in one group).
pub fn bar_divider() -> gtk4::Box {
    gtk4::Box::builder()
        .valign(Align::Center)
        .css_classes(["ui-bar-divider"])
        .build()
}

pub mod hazard {
    use gtk4::prelude::*;

    use super::toggle;

    /// Make `w` a bar hazard capsule: warning-tinted pill at rest, solid
    /// danger pill when `danger` is set (recording).
    pub fn adopt(w: &impl IsA<gtk4::Widget>, danger: bool) {
        w.add_css_class("ui-hazard");
        toggle(w, "danger", danger);
    }
}

/// Step a group back as a whole, or bring it forward.
pub fn set_receded(w: &impl IsA<gtk4::Widget>, receded: bool) {
    toggle(w, "ui-receded", receded);
}

pub mod meter {
    use gtk4::prelude::*;

    /// A Cairo-drawn meter: its `color()` is the accent fill.
    pub fn adopt(area: &gtk4::DrawingArea) {
        area.add_css_class("ui-meter");
    }
}

/// A pill tray holding segments; each segment sits slightly inset so
/// active selections float as rounded capsules instead of hard-edged cells.
pub fn segmented() -> gtk4::Box {
    let b = gtk4::Box::new(Orientation::Horizontal, posture_tokens::space(1));
    b.add_css_class("ui-segmented");
    b
}

pub mod segment {
    use gtk4::prelude::*;

    /// Make `w` a segment. `quiet` keeps its label muted until it is
    /// selected or under the pointer.
    pub fn adopt(w: &impl IsA<gtk4::Widget>, quiet: bool) {
        w.add_css_class("ui-segment");
        super::set_quiet(w, quiet);
    }

    /// Make `w` an elevated standalone segment (the center decision slot),
    /// stepped one level above resting glass trays so an active alert or
    /// interjection reads unmistakably over any wallpaper.
    pub fn adopt_elevated(w: &impl IsA<gtk4::Widget>) {
        w.add_css_class("ui-segment");
        w.add_css_class("elevated");
    }
}

/// A segment's or a mark's label one level down (muted, or faint on a
/// mark) until the pointer or the selection brings it up.
pub fn set_quiet(w: &impl IsA<gtk4::Widget>, quiet: bool) {
    toggle(w, "quiet", quiet);
}

/// Where a segment stands in its control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Idle,
    /// What its screen shows.
    Current,
    /// Current, on the screen holding input.
    Focused,
}

pub fn set_selection(w: &impl IsA<gtk4::Widget>, s: Selection) {
    toggle(w, "current", s != Selection::Idle);
    toggle(w, "focused", s == Selection::Focused);
}

/// The one red: act now (an urgent workspace, a dying battery).
pub fn set_danger(w: &impl IsA<gtk4::Widget>, danger: bool) {
    toggle(w, "danger", danger);
}

/// A quiet button straight on thin glass: no fill at rest, muted, ink
/// under the pointer. `quiet` sits it one level lower, at faint.
pub fn mark(child: &impl IsA<gtk4::Widget>, quiet: bool) -> gtk4::Button {
    let b = gtk4::Button::builder().child(child).build();
    mark::adopt(&b, quiet);
    b
}

pub mod mark {
    use gtk4::prelude::*;

    /// Make a button the caller built a mark.
    pub fn adopt(b: &(impl IsA<gtk4::Button> + IsA<gtk4::Widget>), quiet: bool) {
        b.add_css_class("ui-mark");
        super::set_quiet(b, quiet);
    }
}

/// A thin pill down a card's leading edge, in categorical slot `n`
/// (1..=`CATEGORIES`), or in the muted text level when there is none.
pub fn rail(n: Option<usize>) -> gtk4::Box {
    let r = gtk4::Box::new(Orientation::Vertical, 0);
    r.add_css_class("ui-rail");
    r.set_valign(Align::Fill);
    if let Some(n) = n.filter(|n| (1..=CATEGORIES).contains(n)) {
        r.add_css_class(&format!("cat-{n}"));
    }
    r
}
