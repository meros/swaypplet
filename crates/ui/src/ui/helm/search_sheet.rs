//! Single-Slab Inline search sheet chrome (`Phase::Search`).
//!
//! Replaces the 3-Lane Triptych with one centered `Card::Floating` slab
//! matching `#viewfinder` width:
//! - [`search_sheet`]: the floating glass slab holding an optional notice,
//!   edge-faded unified relevance-ranked list, recessed Docked Context Tray
//!   (`--fill-1`), and fixed-pool quiet footer.
//! - [`search_row_adopt`], [`set_search_row_armed`], [`search_medallion`],
//!   [`search_pill`], [`search_swatch`], [`search_chip`], [`search_code`],
//!   [`set_search_tray_focused`], [`set_search_tray_warn`],
//!   [`set_search_chip_state`], [`set_search_footer_hints`].

use gtk4::prelude::*;

use crate::ui::card::{self, Card};
use crate::ui::chip::key_quiet;
use crate::ui::class::{swap, toggle};
use crate::ui::scroll_fade::scroll_fade;
use crate::ui::text::{Text, Tone, text};
use crate::ui::{hbox, vbox};

/// Maximum number of pre-allocated hint slots in the Search sheet's quiet footer.
pub const FOOTER_HINT_SLOTS: usize = 3;

/// One pre-allocated `(keycap, label)` hint pair in the Search sheet's footer
/// (fixed widget pool: updated in place with zero widget rebuilds per keystroke).
#[derive(Clone)]
pub struct SearchFooterHint {
    pub root: gtk4::Box,
    pub key: gtk4::Label,
    pub label: gtk4::Label,
}

/// The single centered Liquid Glass slab for `Phase::Search`.
#[derive(Clone)]
pub struct SearchSheetCard {
    pub root: gtk4::Box,
    pub notice: gtk4::Label,
    pub scroller: gtk4::ScrolledWindow,
    pub list: gtk4::Box,
    pub tray: gtk4::Box,
    pub footer: gtk4::Box,
    pub hints: [SearchFooterHint; FOOTER_HINT_SLOTS],
    pub count: gtk4::Label,
}

/// Construct the single floating Liquid Glass search slab (`Card::Floating`)
/// with a content-fitting scrolled list, recessed Docked Context Tray, and
/// fixed-pool quiet footer.
pub fn search_sheet() -> SearchSheetCard {
    let root = vbox(2);
    root.set_widget_name("search-sheet");
    card::adopt(&root, Card::Floating);
    root.add_css_class("ui-search-sheet");
    root.set_overflow(gtk4::Overflow::Hidden);

    let notice = text("", Text::Label, Tone::Muted);
    notice.add_css_class("ui-search-notice");
    notice.set_xalign(0.0);
    notice.set_wrap(true);
    notice.set_visible(false);

    let list = vbox(1);
    list.set_hexpand(true);

    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_width(false)
        .propagate_natural_height(true)
        .min_content_height(0)
        .max_content_height(360)
        .child(&list)
        .build();

    let tray = vbox(2);
    tray.add_css_class("ui-search-tray");
    tray.set_visible(false);

    let footer = hbox(3);
    footer.add_css_class("ui-search-footer");

    let hints_box = hbox(3);
    hints_box.set_hexpand(true);
    let hints = std::array::from_fn(|_| {
        let pair = hbox(2);
        pair.set_valign(gtk4::Align::Center);
        let k = key_quiet("");
        let lbl = text("", Text::Caption, Tone::Faint);
        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        pair.append(&k);
        pair.append(&lbl);
        pair.set_visible(false);
        hints_box.append(&pair);
        SearchFooterHint {
            root: pair,
            key: k,
            label: lbl,
        }
    });

    let count = gtk4::Label::new(None);
    count.add_css_class("ui-search-count");
    count.set_valign(gtk4::Align::Center);
    count.set_halign(gtk4::Align::End);

    footer.append(&hints_box);
    footer.append(&count);

    root.append(&notice);
    root.append(&scroll_fade(&scroller));
    root.append(&tray);
    root.append(&footer);

    SearchSheetCard {
        root,
        notice,
        scroller,
        list,
        tray,
        footer,
        hints,
        count,
    }
}

/// Update the fixed-pool footer hint slots and right-hand status label in place
/// (zero widget allocation per selection/keystroke).
pub fn set_search_footer_hints(card: &SearchSheetCard, hints: &[(&str, &str)], status: &str) {
    for (slot, data) in card.hints.iter().enumerate() {
        if let Some(&(k, lbl)) = hints.get(slot) {
            if data.key.label() != k {
                data.key.set_label(k);
            }
            if data.label.label() != lbl {
                data.label.set_label(lbl);
            }
            data.root.set_visible(true);
        } else {
            data.root.set_visible(false);
        }
    }
    if card.count.label() != status {
        card.count.set_label(status);
    }
}

/// Visual tone for a compact pill badge on a Search row or inside the tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchPillTone {
    Neutral,
    Accent,
    Warning,
    Danger,
}

impl SearchPillTone {
    const ALL: [Self; 4] = [Self::Neutral, Self::Accent, Self::Warning, Self::Danger];

    fn class(self) -> Option<&'static str> {
        match self {
            Self::Neutral => None,
            Self::Accent => Some("accent"),
            Self::Warning => Some("warn"),
            Self::Danger => Some("danger"),
        }
    }
}

/// Compact pill badge for `Tab ▸ N`, live setting values (`3500 K`, `Top R`),
/// `:prefix ›`, `Armed`, or `Esc disarms`.
pub fn search_pill(label: &str, tone: SearchPillTone) -> gtk4::Label {
    let l = gtk4::Label::new(Some(label));
    l.add_css_class("ui-search-pill");
    l.set_valign(gtk4::Align::Center);
    if let Some(c) = tone.class() {
        l.add_css_class(c);
    }
    l
}

/// Update a [`search_pill`]'s text and tone in place.
pub fn set_search_pill(pill: &gtk4::Label, label: &str, tone: SearchPillTone) {
    if pill.label() != label {
        pill.set_label(label);
    }
    swap(
        pill,
        SearchPillTone::ALL.iter().filter_map(|t| t.class()),
        tone.class(),
    );
}

/// Adopt a `ui::row` root box as a Search sheet row (`48 px` standard, or
/// `64 px` for live-thumbnail open-window rows).
pub fn search_row_adopt(row_root: &gtk4::Box, is_window: bool) {
    row_root.add_css_class("ui-search-row");
    row_root.set_overflow(gtk4::Overflow::Hidden);
    toggle(row_root, "window", is_window);
}

/// Toggle the armed destructive confirmation visual state (`--danger-tint` +
/// 2 px 3 s linear drain bar along row foot).
pub fn set_search_row_armed(row_root: &gtk4::Box, armed: bool) {
    toggle(row_root, "armed", armed);
}

/// Tone of a Search row's leading icon medallion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MedallionTone {
    /// Quiet neutral glyph box (`--fill-1`).
    Neutral,
    /// Active quick switch / inhibitor (`--accent-bg` / `--on-accent`).
    Active,
    /// Destructive session action (`--danger-tint` / `--danger`).
    Danger,
    /// Full-colour themed application icon (no medallion fill behind it).
    AppIcon,
}

impl MedallionTone {
    const ALL: [Self; 4] = [Self::Neutral, Self::Active, Self::Danger, Self::AppIcon];

    fn class(self) -> Option<&'static str> {
        match self {
            Self::Neutral => None,
            Self::Active => Some("on"),
            Self::Danger => Some("danger"),
            Self::AppIcon => Some("app"),
        }
    }
}

/// Leading `28×28` icon medallion with an optional subtle bottom-right accent
/// dot indicating a running application.
pub fn search_medallion(
    child: &impl IsA<gtk4::Widget>,
    tone: MedallionTone,
    running_dot: bool,
) -> gtk4::Overlay {
    let box_el = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    box_el.add_css_class("ui-search-ico");
    box_el.set_size_request(28, 28);
    box_el.set_hexpand(false);
    box_el.set_vexpand(false);
    box_el.set_halign(gtk4::Align::Center);
    box_el.set_valign(gtk4::Align::Center);
    if let Some(c) = tone.class() {
        box_el.add_css_class(c);
    }
    child.set_halign(gtk4::Align::Center);
    child.set_valign(gtk4::Align::Center);
    child.set_hexpand(true);
    box_el.append(child);

    let overlay = gtk4::Overlay::new();
    overlay.set_hexpand(false);
    overlay.set_vexpand(false);
    overlay.set_valign(gtk4::Align::Center);
    overlay.set_halign(gtk4::Align::Start);
    overlay.set_child(Some(&box_el));

    if running_dot {
        let dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        dot.add_css_class("ui-search-dot");
        dot.set_halign(gtk4::Align::End);
        dot.set_valign(gtk4::Align::End);
        overlay.add_overlay(&dot);
    }

    overlay
}

/// Update a medallion's tone in place (e.g. toggling a quick switch on/off).
pub fn set_search_medallion_tone(overlay: &gtk4::Overlay, tone: MedallionTone) {
    if let Some(child) = overlay.child() {
        swap(
            &child,
            MedallionTone::ALL.iter().filter_map(|t| t.class()),
            tone.class(),
        );
    }
}

/// Live colour swatch drawn via Cairo for clipboard `#hex` / `rgb()` entries.
/// Sized `width × height` (`20×20` on-row or `46×32` in the Docked Context Tray).
pub fn search_swatch(rgb: (u8, u8, u8), width: i32, height: i32) -> gtk4::DrawingArea {
    let area = gtk4::DrawingArea::new();
    area.add_css_class("ui-search-swatch");
    area.set_content_width(width);
    area.set_content_height(height);
    area.set_valign(gtk4::Align::Center);
    area.set_halign(gtk4::Align::Center);
    area.set_overflow(gtk4::Overflow::Hidden);
    let (r, g, b) = (
        f64::from(rgb.0) / 255.0,
        f64::from(rgb.1) / 255.0,
        f64::from(rgb.2) / 255.0,
    );
    area.set_draw_func(move |_, cr, w, h| {
        cr.set_source_rgb(r, g, b);
        cr.rectangle(0.0, 0.0, f64::from(w), f64::from(h));
        let _ = cr.fill();
    });
    area
}

/// Toggle keyboard-focused outline on the Docked Context Tray (`tray_focus`).
pub fn set_search_tray_focused(tray: &gtk4::Box, focused: bool) {
    toggle(tray, "focused", focused);
}

/// Toggle calm `--warning-tint` styling on the Docked Context Tray (for
/// destructive session action open-window warnings).
pub fn set_search_tray_warn(tray: &gtk4::Box, warn: bool) {
    toggle(tray, "warn", warn);
}

/// Tactile pill chip inside the Docked Context Tray (inhibitor durations,
/// running app open windows, >3-choice settings).
pub fn search_chip(label: &str) -> gtk4::Button {
    let btn = gtk4::Button::with_label(label);
    btn.add_css_class("ui-search-chip");
    btn.set_focusable(false);
    btn.set_cursor_from_name(Some("pointer"));
    if let Some(child) = btn.child().and_downcast::<gtk4::Label>() {
        child.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    }
    btn
}

/// Update active (`on`, accent fill) and keyboard-focused (`ring`) states on a
/// [`search_chip`].
pub fn set_search_chip_state(chip: &gtk4::Button, on: bool, focused: bool) {
    toggle(chip, "on", on);
    toggle(chip, "ring", focused);
}

/// Monospace wrapped clipboard preview block inside the Docked Context Tray.
pub fn search_code(preview: &str) -> gtk4::Label {
    let lbl = gtk4::Label::new(Some(preview));
    lbl.add_css_class("ui-search-code");
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    lbl.set_lines(6);
    lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    lbl
}
