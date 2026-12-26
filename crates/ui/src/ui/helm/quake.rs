//! Flush-top QuakeCurtain shell runner chrome for Aperture Phase V3 (Phase 4).
//!
//! Full-width (`100vw`), flush-top (`top: 0`, `Card::FlushTop` -> `[0, 0, R, R]`
//! per-corner glass radii) curtain capped at `40vh`:
//! - Top header band (`52 px`) where `#viewfinder` docks seamlessly without
//!   overlapping glass outlines.
//! - Split interior: `72%` unwrapped monospace live stdout/stderr stream well
//!   with `$ cmd` + `Tab` ghost completion bar and live exit/running badge,
//!   plus `28%` right history/runner shard rail (`Alt+1..5`).

use gtk4::prelude::*;

use super::viewfinder::alt_keycap;
use crate::ui::card::{self, Card};
use crate::ui::class::{swap, toggle};
use crate::ui::text::{Tone, overline};
use crate::ui::{hbox, separator, vbox};

/// Live execution state shown in the QuakeCurtain stream header badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuakeStatus {
    Idle,
    Running,
    Success,
    Failed,
    Stopped,
}

const STATUS_CLASSES: [&str; 4] = ["running", "ok", "failed", "stopped"];

/// Flush-top QuakeCurtain (`Card::FlushTop`) mounted in `SpatialStage`.
#[derive(Clone)]
pub struct QuakeCurtainCard {
    pub root: gtk4::Box,
    pub header_band: gtk4::Box,
    pub body: gtk4::Box,
    pub stream_pane: gtk4::Box,
    pub prompt_cmd: gtk4::Label,
    pub prompt_ghost: gtk4::Label,
    pub prompt_tab: gtk4::Label,
    pub status_badge: gtk4::Label,
    pub scroller: gtk4::ScrolledWindow,
    pub text_view: gtk4::TextView,
    pub buffer: gtk4::TextBuffer,
    pub stderr_tag: gtk4::TextTag,
    pub meta_tag: gtk4::TextTag,
    pub rail_pane: gtk4::Box,
    pub shards_box: gtk4::Box,
    pub footer: gtk4::Label,
}

/// One history or runner shard row in the right `28%` rail (`Alt+1..5`).
#[derive(Clone)]
pub struct QuakeShard {
    pub root: gtk4::Box,
    pub keycap: gtk4::Label,
    pub cmd: gtk4::Label,
    pub meta: gtk4::Label,
}

/// Construct the flush-top QuakeCurtain (`Card::FlushTop`, `[0, 0, R, R]` radii).
pub fn quake_curtain() -> QuakeCurtainCard {
    let root = vbox(0);
    root.set_widget_name("quake-curtain");
    card::adopt(&root, Card::FlushTop);
    root.add_css_class("ui-quake");
    root.set_overflow(gtk4::Overflow::Hidden);

    // Reserved top band matching `#viewfinder` (`52 px`) so `#viewfinder` docks
    // cleanly at `top: 0` above a subtle hairline divider.
    let header_band = hbox(0);
    header_band.add_css_class("ui-quake-header");
    header_band.set_hexpand(true);

    let body = hbox(4);
    body.add_css_class("ui-quake-body");
    body.set_hexpand(true);
    body.set_vexpand(true);

    // ── Left 72%: Live monospace stdout/stderr stream pane ──
    let stream_pane = vbox(2);
    stream_pane.add_css_class("ui-quake-stream-pane");
    stream_pane.set_hexpand(true);
    stream_pane.set_vexpand(true);

    let prompt_bar = hbox(2);
    prompt_bar.add_css_class("ui-quake-prompt");
    prompt_bar.set_valign(gtk4::Align::Center);

    let sigil = gtk4::Label::new(Some("$"));
    sigil.add_css_class("ui-quake-sigil");

    let cmd_join = hbox(0);
    let prompt_cmd = gtk4::Label::new(Some(""));
    prompt_cmd.add_css_class("ui-quake-cmd");
    prompt_cmd.set_xalign(0.0);
    prompt_cmd.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let prompt_ghost = gtk4::Label::new(None);
    prompt_ghost.add_css_class("ui-quake-ghost");
    prompt_ghost.set_xalign(0.0);
    prompt_ghost.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    prompt_ghost.set_visible(false);
    cmd_join.append(&prompt_cmd);
    cmd_join.append(&prompt_ghost);

    let prompt_tab = gtk4::Label::new(Some("Tab"));
    prompt_tab.add_css_class("ui-quake-tab-cap");
    prompt_tab.set_visible(false);

    let spacer = hbox(0);
    spacer.set_hexpand(true);

    let status_badge = gtk4::Label::new(Some("Ready"));
    status_badge.add_css_class("ui-quake-status");
    status_badge.set_valign(gtk4::Align::Center);

    prompt_bar.append(&sigil);
    prompt_bar.append(&cmd_join);
    prompt_bar.append(&prompt_tab);
    prompt_bar.append(&spacer);
    prompt_bar.append(&status_badge);

    let buffer = gtk4::TextBuffer::new(None);
    let stderr_tag = buffer
        .create_tag(Some("stderr"), &[])
        .expect("create stderr text tag");
    let meta_tag = buffer
        .create_tag(Some("meta"), &[])
        .expect("create meta text tag");

    let text_view = gtk4::TextView::builder()
        .buffer(&buffer)
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk4::WrapMode::None)
        .can_focus(false)
        .hexpand(true)
        .vexpand(true)
        .build();
    text_view.add_css_class("ui-quake-view");

    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_width(false)
        .propagate_natural_height(false)
        .hexpand(true)
        .vexpand(true)
        .min_content_height(0)
        .child(&text_view)
        .build();
    scroller.add_css_class("ui-quake-scroll");

    let footer = gtk4::Label::new(Some(
        "Enter exec · Ctrl+Enter stream · Ctrl+C stop · Tab complete · Alt+1..5 history",
    ));
    footer.add_css_class("ui-quake-footer");
    footer.set_xalign(0.0);
    footer.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    stream_pane.append(&prompt_bar);
    stream_pane.append(&scroller);
    stream_pane.append(&footer);

    // ── Vertical hairline divider ──
    let divider = separator(gtk4::Orientation::Vertical);

    // ── Right 28%: History & runner shards rail ──
    let rail_pane = vbox(2);
    rail_pane.add_css_class("ui-quake-rail");
    rail_pane.set_hexpand(false);
    rail_pane.set_vexpand(true);
    rail_pane.set_overflow(gtk4::Overflow::Hidden);

    let rail_head = hbox(2);
    rail_head.add_css_class("ui-quake-rail-head");
    let rail_title = overline("History · Runner", Tone::Faint);
    rail_title.set_hexpand(true);
    rail_title.set_xalign(0.0);
    let rail_keys = gtk4::Label::new(Some("Alt+1..5"));
    rail_keys.add_css_class("ui-quake-rail-keys");
    rail_head.append(&rail_title);
    rail_head.append(&rail_keys);

    let shards_box = vbox(1);
    shards_box.set_hexpand(true);
    shards_box.set_vexpand(true);

    rail_pane.append(&rail_head);
    rail_pane.append(&shards_box);

    body.append(&stream_pane);
    body.append(&divider);
    body.append(&rail_pane);

    root.append(&header_band);
    root.append(&body);

    let card = QuakeCurtainCard {
        root,
        header_band,
        body,
        stream_pane,
        prompt_cmd,
        prompt_ghost,
        prompt_tab,
        status_badge,
        scroller,
        text_view,
        buffer,
        stderr_tag,
        meta_tag,
        rail_pane,
        shards_box,
        footer,
    };
    refresh_quake_tag_colors(&card);
    card
}

/// Sync the `TextBuffer`'s semantic `stderr` and `meta` tag colours to the
/// active dark/light theme tokens (`theme::paint()`).
pub fn refresh_quake_tag_colors(card: &QuakeCurtainCard) {
    let inputs = crate::theme::shown();
    let paint = crate::theme::paint();
    card.stderr_tag
        .set_foreground(Some(&paint.status.danger.css()));
    let s = posture_tokens::scales(inputs);
    card.meta_tag.set_foreground(Some(&s.neutral[10].css()));
}

/// Update the live prompt bar's typed command and optional `Tab` ghost suffix.
pub fn set_quake_prompt(card: &QuakeCurtainCard, cmd: &str, ghost_suffix: Option<&str>) {
    if card.prompt_cmd.label() != cmd {
        card.prompt_cmd.set_label(cmd);
    }
    match ghost_suffix {
        Some(suffix) if !suffix.is_empty() => {
            if card.prompt_ghost.label() != suffix {
                card.prompt_ghost.set_label(suffix);
            }
            card.prompt_ghost.set_visible(true);
            card.prompt_tab.set_visible(true);
        }
        _ => {
            card.prompt_ghost.set_visible(false);
            card.prompt_tab.set_visible(false);
        }
    }
}

/// Update the QuakeCurtain status pill text and semantic tone.
pub fn set_quake_status(card: &QuakeCurtainCard, status: QuakeStatus, label: &str) {
    if card.status_badge.label() != label {
        card.status_badge.set_label(label);
    }
    let class = match status {
        QuakeStatus::Idle => None,
        QuakeStatus::Running => Some("running"),
        QuakeStatus::Success => Some("ok"),
        QuakeStatus::Failed => Some("failed"),
        QuakeStatus::Stopped => Some("stopped"),
    };
    swap(&card.status_badge, STATUS_CLASSES, class);
}

/// Construct one interactive history/runner shard row (`slot_number` in `1..=5`).
pub fn quake_shard(slot_number: usize, cmd_text: &str, meta_text: &str) -> QuakeShard {
    let root = hbox(2);
    root.add_css_class("ui-quake-shard");
    root.set_hexpand(true);
    root.set_cursor_from_name(Some("pointer"));

    let keycap = alt_keycap(slot_number);

    let cmd = gtk4::Label::new(Some(cmd_text));
    cmd.add_css_class("ui-quake-shard-cmd");
    cmd.set_hexpand(true);
    cmd.set_xalign(0.0);
    cmd.set_max_width_chars(24);
    cmd.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let meta = gtk4::Label::new(Some(meta_text));
    meta.add_css_class("ui-quake-shard-meta");
    meta.set_xalign(1.0);

    root.append(&keycap);
    root.append(&cmd);
    root.append(&meta);

    QuakeShard {
        root,
        keycap,
        cmd,
        meta,
    }
}

/// Highlight the keyboard-selected history/runner shard row.
pub fn set_quake_shard_active(shard: &QuakeShard, active: bool) {
    toggle(&shard.root, "active", active);
}
