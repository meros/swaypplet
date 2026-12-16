//! The toggle tile: a glyph and a name on one button; accent means on.
//!
//! `ui::tile_toggle(icon, title)`; `ui::set_loading` at runtime.
//!
//! `ui::tile_split(icon, title)` is the tile with a detail: the body
//! toggles, the chevron opens what is behind it, and a status line under
//! the name says why the tile is in its state ("Until 07:00", "3500 K").
//! One convention for every tile, from Android's and GNOME's quick
//! settings (docs/prior-art/mobile/android-quick-settings.md): a click on
//! the body never navigates, and the chevron never toggles.

use gtk4::prelude::*;

use super::class::toggle;
use super::{Text, Tone, glyph, hbox, vbox};

/// A circular 32 px icon medallion for a toggle tile: quiet fill at rest,
/// lit in accent when the tile is on.
fn icon_medallion(icon: &str) -> gtk4::Box {
    let well = hbox(0);
    well.add_css_class("ui-tile-icon");
    well.set_hexpand(false);
    well.set_halign(gtk4::Align::Start);
    well.set_valign(gtk4::Align::Center);
    let icon_l = gtk4::Label::new(Some(icon));
    glyph::adopt(&icon_l, Text::TitleSm, Tone::Fg);
    icon_l.set_halign(gtk4::Align::Center);
    icon_l.set_valign(gtk4::Align::Center);
    icon_l.set_hexpand(true);
    well.append(&icon_l);
    well
}

/// A toggle tile that is itself the button: a glyph and a name. `on` is
/// kept in step with the toggle's state.
pub fn tile_toggle(icon: &str, title: &str) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::new();
    b.add_css_class("ui-tile");
    b.add_css_class("ui-tile-toggle");
    let line = hbox(3);
    let icon_well = icon_medallion(icon);
    let title_l = gtk4::Label::new(Some(title));
    title_l.add_css_class("ui-tile-title");
    title_l.set_xalign(0.0);
    title_l.set_hexpand(true);
    line.append(&icon_well);
    line.append(&title_l);
    b.set_child(Some(&line));
    b.connect_toggled(|b| toggle(b, "on", b.is_active()));
    b
}

/// Waiting on the tool the tile drives: a tone swap on the tile until it
/// answers, never a fade (spec §8).
pub fn set_loading(w: &impl IsA<gtk4::Widget>, loading: bool) {
    toggle(w, "loading", loading);
}

/// The tile can do nothing here (no hardware, not on this screen): quieter,
/// still focusable so its reason is read, and the reason on its status line
/// when it has one (spec §9.2). A split tile's whole box goes quiet with its
/// body. `None` makes it available again; its status is then its owner's.
pub fn set_unavailable(body: &impl IsA<gtk4::Widget>, reason: Option<&str>) {
    toggle(body, "unavailable", reason.is_some());
    if let Some(root) = body.parent().filter(|p| p.has_css_class("ui-tile-split")) {
        toggle(&root, "unavailable", reason.is_some());
    }
    let Some(reason) = reason else { return };
    body.set_tooltip_text(Some(reason));
    if let Some(status) = tile_status_of(body) {
        status.set_label(reason);
        status.set_visible(true);
    }
}

/// A split tile body's status line, if it has one.
pub fn tile_status_of(body: &impl IsA<gtk4::Widget>) -> Option<gtk4::Label> {
    body.first_child()
        .and_then(|line| line.last_child())
        .and_then(|texts| texts.last_child())
        .and_downcast::<gtk4::Label>()
        .filter(|l| l.has_css_class("ui-tile-status"))
}

/// The tool the tile drives said no (spec §9.2): a danger ring and the
/// status in the danger tone, for the moment before the tile reverts. The
/// chevron still opens.
pub fn set_failed(body: &impl IsA<gtk4::Widget>, failed: bool) {
    toggle(body, "failed", failed);
    if let Some(root) = body.parent().filter(|p| p.has_css_class("ui-tile-split")) {
        toggle(&root, "failed", failed);
    }
}

/// Whether `w` sits in a tile that is unavailable here (`set_unavailable`):
/// its status line is the reason, not its source's.
pub fn in_unavailable_tile(w: &impl IsA<gtk4::Widget>) -> bool {
    w.ancestor(gtk4::ToggleButton::static_type())
        .is_some_and(|b| b.has_css_class("unavailable"))
}

/// A split tile's parts.
pub struct SplitTile {
    /// The whole tile, for placing it.
    pub root: gtk4::Box,
    /// The body: the toggle.
    pub toggle: gtk4::ToggleButton,
    /// The chevron: opens the detail.
    pub detail: gtk4::Button,
    /// The line under the name; empty hides it.
    pub status: gtk4::Label,
}

/// A tile whose body toggles and whose chevron opens a detail.
pub fn tile_split(icon: &str, title: &str) -> SplitTile {
    let root = hbox(0);
    root.add_css_class("ui-tile");
    root.add_css_class("ui-tile-split");

    let toggle = gtk4::ToggleButton::new();
    toggle.add_css_class("ui-tile-toggle");
    toggle.add_css_class("ui-tile-body");
    toggle.set_hexpand(true);
    let line = hbox(3);
    line.set_hexpand(true);
    line.set_halign(gtk4::Align::Fill);
    let icon_well = icon_medallion(icon);
    let texts = vbox(0);
    texts.set_hexpand(true);
    texts.set_halign(gtk4::Align::Fill);
    texts.set_valign(gtk4::Align::Center);
    let title_l = gtk4::Label::new(Some(title));
    title_l.add_css_class("ui-tile-title");
    title_l.set_xalign(0.0);
    let status = gtk4::Label::new(None);
    status.add_css_class("ui-tile-status");
    status.set_xalign(0.0);
    status.set_visible(false);
    status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    // A reason ("Quiet: screen shared", "Until 14:30") is short; a longer
    // one ends in … rather than widening the tile until the strip wraps.
    status.set_max_width_chars(18);
    texts.append(&title_l);
    texts.append(&status);
    line.append(&icon_well);
    line.append(&texts);
    toggle.set_child(Some(&line));

    let detail = gtk4::Button::new();
    detail.add_css_class("ui-tile-toggle");
    detail.add_css_class("ui-tile-detail");
    detail.set_child(Some(
        &gtk4::Image::builder()
            .icon_name("pan-end-symbolic")
            .pixel_size(14)
            .build(),
    ));
    name_detail(&detail, &format!("Open {title} settings"));

    root.append(&toggle);
    root.append(&detail);
    // The tile is the body's parent: reached through it, never held, or
    // the handler would keep the whole tile alive.
    toggle.connect_toggled(|b| {
        if let Some(root) = b.parent().and_downcast::<gtk4::Box>() {
            toggle_class(&root, b.is_active());
        }
    });

    // The body's name says what it is, whether it is on, and why: "Wi-Fi,
    // on, Home-5G" (H-K7). Kept in step with the toggle and the status.
    // The status sits inside the body, so each handler reaches the other
    // widget weakly: a strong one would make a cycle through its own tree.
    {
        let title = title.to_string();
        let name = move |b: &gtk4::ToggleButton, status: &gtk4::Label| {
            b.update_property(&[gtk4::accessible::Property::Label(&body_name(
                &title,
                b.is_active(),
                &status.label(),
            ))]);
        };
        name(&toggle, &status);
        let n = name.clone();
        let status_w = status.downgrade();
        toggle.connect_toggled(move |b| {
            if let Some(status) = status_w.upgrade() {
                n(b, &status);
            }
        });
        let body = toggle.downgrade();
        status.connect_label_notify(move |status| {
            if let Some(b) = body.upgrade() {
                name(&b, status);
            }
        });
    }
    SplitTile {
        root,
        toggle,
        detail,
        status,
    }
}

/// A tile body's accessible name: its title, on or off, and its status.
pub fn body_name(title: &str, on: bool, status: &str) -> String {
    let state = if on { "on" } else { "off" };
    match status.trim() {
        "" => format!("{title}, {state}"),
        s => format!("{title}, {state}, {s}"),
    }
}

/// What a split tile's chevron does, which its glyph and name say
/// (spec §3.4): opens a page of the card (›), folds out a choice under the
/// tiles (⌄), or leaves the card for settings (↗).
#[derive(Clone, Copy, Debug)]
pub enum Detail<'a> {
    Page(&'a str),
    Fold,
    Leave(&'a str),
}

/// Give `tile`'s chevron the glyph and name of what it does.
pub fn set_detail(tile: &SplitTile, detail: Detail) {
    let (child, name): (gtk4::Widget, String) = match detail {
        Detail::Page(page) => (
            gtk4::Image::builder()
                .icon_name("pan-end-symbolic")
                .pixel_size(14)
                .build()
                .upcast(),
            format!("Open {page}"),
        ),
        Detail::Fold => (
            gtk4::Image::builder()
                .icon_name("pan-down-symbolic")
                .pixel_size(14)
                .build()
                .upcast(),
            "Choose how long".to_string(),
        ),
        Detail::Leave(what) => {
            let l = gtk4::Label::new(Some("↗"));
            glyph::adopt(&l, Text::Body, Tone::Fg);
            (l.upcast(), format!("Open {what} settings"))
        }
    };
    tile.detail.set_child(Some(&child));
    name_detail(&tile.detail, &name);
}

/// Name a tile's chevron by what it opens ("Open Wi-Fi & network",
/// "Choose how long"): its tooltip and its accessible name.
pub fn name_detail(detail: &gtk4::Button, what: &str) {
    detail.set_tooltip_text(Some(what));
    detail.update_property(&[gtk4::accessible::Property::Label(what)]);
}

fn toggle_class(root: &gtk4::Box, on: bool) {
    super::class::toggle(root, "on", on);
}

/// The split tile's status line; empty hides it.
pub fn set_tile_status(tile: &SplitTile, text: &str) {
    tile.status.set_label(text);
    tile.status.set_visible(!text.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_says_what_it_is_its_state_and_why() {
        assert_eq!(body_name("Wi-Fi", true, "Home-5G"), "Wi-Fi, on, Home-5G");
        assert_eq!(body_name("No Sleep", false, ""), "No Sleep, off");
        assert_eq!(
            body_name("Quiet", true, " Until 07:00 "),
            "Quiet, on, Until 07:00"
        );
    }
}
