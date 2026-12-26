//! CinemaScope Stage chrome for Aperture Phase V3:
//! - [`workspace_rail`] / [`ws_pill`]: illuminated top Workspace Rail glass
//!   slab with live per-workspace match counts.
//! - [`cinema_card`]: panoramic 16:9 live window glass slab with placeholder
//!   backdrop, live picture overlay, metadata footer, and active state styling.

use gtk4::prelude::*;

use super::viewfinder::alt_keycap;
use crate::ui::card::{self, Card};
use crate::ui::class::toggle;
use crate::ui::media::lifted;
use crate::ui::{hbox, vbox};

/// Top Workspace Rail floating glass pill mounted beside `#viewfinder`.
#[derive(Clone)]
pub struct WorkspaceRail {
    pub root: gtk4::Box,
    pub pills: gtk4::Box,
    pub scroller: gtk4::ScrolledWindow,
}

/// Construct the top Workspace Rail (`Card::Floating`) holding horizontal
/// workspace filter pills with live match counts.
pub fn workspace_rail() -> WorkspaceRail {
    let root = hbox(2);
    root.set_widget_name("workspace-rail");
    card::adopt(&root, Card::Floating);
    root.add_css_class("ui-ws-rail");
    root.set_valign(gtk4::Align::Fill);

    let pills = hbox(2);
    pills.set_valign(gtk4::Align::Center);
    pills.set_halign(gtk4::Align::Start);

    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_width(false)
        .propagate_natural_height(false)
        .hexpand(true)
        .vexpand(true)
        .child(&pills)
        .build();

    root.append(&scroller);

    WorkspaceRail {
        root,
        pills,
        scroller,
    }
}

/// One workspace filter pill inside [`WorkspaceRail`]: label (`"All"`,
/// `"WS 1"`, …) + tabular live match count badge.
pub fn ws_pill(label: &str, count: usize, active: bool) -> gtk4::Button {
    let inner = hbox(2);
    inner.set_valign(gtk4::Align::Center);

    let name = gtk4::Label::new(Some(label));
    name.add_css_class("ui-ws-pill-name");
    name.set_valign(gtk4::Align::Center);

    let badge = gtk4::Label::new(Some(&count.to_string()));
    badge.add_css_class("ui-ws-pill-count");
    badge.set_valign(gtk4::Align::Center);

    inner.append(&name);
    inner.append(&badge);

    let btn = gtk4::Button::new();
    btn.set_child(Some(&inner));
    btn.add_css_class("ui-ws-pill");
    btn.set_valign(gtk4::Align::Center);
    // Keep keyboard Tab/arrows routed through the viewfinder controller.
    btn.set_focusable(false);
    btn.set_cursor_from_name(Some("pointer"));
    toggle(&btn, "active", active);
    toggle(&btn, "empty", count == 0 && !active);
    btn
}

/// One panoramic 16:9 live window card (`Card::Floating`) in the CinemaScope
/// deck.
#[derive(Clone)]
pub struct CinemaCard {
    pub root: gtk4::Box,
    /// `Overlay` holding the recessed placeholder behind the caller's live
    /// picture (`jump::card::LivePicture`). `Live::show` adds `.live` to this
    /// overlay when the first frame lands, hiding the placeholder cleanly.
    pub frame: gtk4::Overlay,
    pub placeholder: gtk4::Box,
    pub placeholder_icon: gtk4::Image,
    pub app_icon: gtk4::Image,
    pub title: gtk4::Label,
    pub meta: gtk4::Label,
    pub ws_badge: gtk4::Label,
    pub hint: gtk4::Label,
    pub keycap: gtk4::Label,
}

/// Construct one reusable CinemaScope window glass slab (`Card::Floating`).
pub fn cinema_card(slot_number: usize) -> CinemaCard {
    let root = vbox(2);
    card::adopt(&root, Card::Floating);
    root.add_css_class("ui-cinema-card");
    root.set_cursor_from_name(Some("pointer"));

    // 16:9 live picture stage (unclipped so LivePicture stays 1:1 device-sharp).
    let placeholder = vbox(0);
    placeholder.add_css_class("ui-cinema-placeholder");
    placeholder.set_hexpand(true);
    placeholder.set_vexpand(true);

    let placeholder_icon = gtk4::Image::from_icon_name("application-x-executable");
    placeholder_icon.set_pixel_size(48);
    placeholder_icon.set_halign(gtk4::Align::Center);
    placeholder_icon.set_valign(gtk4::Align::Center);
    placeholder_icon.set_hexpand(true);
    placeholder_icon.set_vexpand(true);
    placeholder.append(&placeholder_icon);

    let frame = gtk4::Overlay::new();
    frame.add_css_class("ui-cinema-frame");
    lifted::adopt(&frame);
    frame.set_halign(gtk4::Align::Center);
    frame.set_valign(gtk4::Align::Center);
    frame.set_vexpand(true);
    frame.set_child(Some(&placeholder));

    // Compact metadata footer below the 16:9 live feed.
    let foot = hbox(3);
    foot.add_css_class("ui-cinema-foot");
    foot.set_valign(gtk4::Align::End);

    let app_icon = gtk4::Image::from_icon_name("application-x-executable");
    app_icon.set_pixel_size(24);
    app_icon.set_valign(gtk4::Align::Center);

    let text_col = vbox(0);
    text_col.set_hexpand(true);
    text_col.set_valign(gtk4::Align::Center);

    let title = gtk4::Label::new(None);
    title.add_css_class("ui-cinema-title");
    title.set_xalign(0.0);
    title.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let meta = gtk4::Label::new(None);
    meta.add_css_class("ui-cinema-meta");
    meta.set_xalign(0.0);
    meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    text_col.append(&title);
    text_col.append(&meta);

    let ws_badge = gtk4::Label::new(None);
    ws_badge.add_css_class("ui-cinema-ws");
    ws_badge.set_valign(gtk4::Align::Center);

    let hint = gtk4::Label::new(Some("↵ Zoom"));
    hint.add_css_class("ui-cinema-hint");
    hint.set_valign(gtk4::Align::Center);
    hint.set_visible(false);

    let keycap = alt_keycap(slot_number);

    foot.append(&app_icon);
    foot.append(&text_col);
    foot.append(&ws_badge);
    foot.append(&hint);
    foot.append(&keycap);

    root.append(&frame);
    root.append(&foot);

    CinemaCard {
        root,
        frame,
        placeholder,
        placeholder_icon,
        app_icon,
        title,
        meta,
        ws_badge,
        hint,
        keycap,
    }
}

/// Mark a CinemaScope card as the centered active card (`1.0×` focus) vs. a
/// flanking card (`0.88×`).
pub fn set_cinema_active(card: &CinemaCard, active: bool) {
    toggle(&card.root, "active", active);
    card.hint.set_visible(active);
}
