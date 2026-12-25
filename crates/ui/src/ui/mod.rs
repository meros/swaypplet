//! The components of the design system (docs/design-system.md §6).
//!
//! One module per component, each handing back plain GTK widgets with the
//! `ui-*` classes the component stylesheets (`crates/ui/data/css/components/`) style.
//! A surface is assembled from these; its own classes may place things but
//! not colour, size type or round corners, and no `"ui-…"` string appears
//! in Rust outside this directory (design lint `rust-ui-class`).
//!
//! # How the API reads
//!
//! Three shapes, one per job:
//!
//! 1. **A noun constructs.** `ui::button(label, kind)`, `ui::row(..)`,
//!    `ui::section(..)`, `ui::badge(text, tone)`: the component builds its
//!    widget and hands it back (or a struct of its parts).
//! 2. **`ui::<component>::adopt(&w, ..)` styles a widget the caller had to
//!    build**, because GTK builds it (a search entry, a dropdown over a
//!    model, a scale on a shared adjustment) or because the surface owns its
//!    shape (the box that becomes a card): `ui::card::adopt(&b, Card::Thin)`,
//!    `ui::entry::adopt(&e, FieldSize::Large)`, `ui::glyph::adopt(&l, ..)`.
//! 3. **`ui::set_<state>(&w, TypedEnum | bool)` changes state at runtime**:
//!    `ui::set_status(&l, Status::Warning)`, `ui::set_busy(&row, true)`,
//!    `ui::set_face_state(..)`. A state is a typed value, never a class name;
//!    the one class helper (`class::toggle`/`class::swap`) is private here.
//!
//! Layout helpers (`vbox`, `hbox`, `stack`, `pad`) take a step of the space
//! scale, never a literal.

mod avatar;
mod bar;
pub mod button;
pub mod card;
mod chip;
mod cinemascope;
mod class;
mod expander;
mod face;
mod field;
mod grading;
pub mod icons;
mod layout;
#[cfg(test)]
mod leak_tests;
mod media;
mod menu;
mod monolith;
mod motion;
mod popover;
pub mod progress;
mod quake;
mod row;
mod scroll_fade;
mod search_sheet;
pub mod slider;
pub mod spatial;
pub mod surface;
mod text;
mod tile;
mod viewfinder;

pub use avatar::{avatar, set_avatar_active};
pub use bar::{
    BayState, CATEGORIES, Ribbon, Selection, bar_divider, bay, bay_chip, dot, hazard, mark, meter,
    rail, ribbon, segment, segmented, set_bay_state, set_category, set_danger, set_dot_category,
    set_quiet, set_receded, set_ribbon, set_selection,
};
pub use button::{
    ARMED, Face, Kind, Size, arm, arm_watched, button, button_with, set_armed, set_button_kind,
    toggle_button,
};
pub use card::{Card, CardTint, group, set_card_tint, set_flush_top, set_success, well};
pub use chip::{
    BadgeTone, Handoff, Status, badge, chip, key, key_quiet, set_handoff, set_status, status, tag,
    toggle_chip,
};
pub use cinemascope::{
    CinemaCard, WorkspaceRail, cinema_card, set_cinema_active, workspace_rail, ws_pill,
};
pub use expander::{Disclosure, Section, disclosure, section};
pub use face::{FacePill, FaceState, face_pill, set_face_enter, set_face_state};
pub use field::{
    AuthInput, FieldSize, FieldState, auth_input, dropdown, entry, field, set_field_state,
    text_area,
};
pub use grading::{
    GradingPod, GradingRailCard, grading_pod, grading_rail, grading_segmented,
    grading_toggle_state, set_grading_comparing, set_grading_pod_active,
    set_grading_segment_active, set_grading_toggle_state,
};
pub use layout::{clear_children, hbox, pad, pill_group, separator, toolbar, vbox};
pub use media::{
    choice_grid, corners, icon_well, lifted, pick_thumb, placeholder, screen_tile, swatch, thumb,
    thumb_mark, thumb_nested,
};
pub use menu::{menu, menu_item};
pub use monolith::{
    MonolithCard, MonolithTapeChip, monolith_card, monolith_tape_chip, set_monolith_chip_active,
    set_monolith_compact, set_monolith_copied, set_monolith_muted,
};
pub use motion::{clear_shake, highlight, page_stack, revealer, set_breathing, shake};
pub use popover::popover;
pub use progress::{progress, set_progress_status};
pub use quake::{
    QuakeCurtainCard, QuakeShard, QuakeStatus, quake_curtain, quake_shard,
    refresh_quake_tag_colors, set_quake_prompt, set_quake_shard_active, set_quake_status,
};
pub use row::{
    Row, list, list_row, row, row_button, set_busy, set_form_rows, set_instant, set_pick,
    set_selected,
};
#[allow(unused_imports)]
pub use scroll_fade::{FADE as SCROLL_FADE, ScrollFade, scroll_fade};
pub use search_sheet::{
    FOOTER_HINT_SLOTS, MedallionTone, SearchFooterHint, SearchPillTone, SearchSheetCard,
    search_chip, search_code, search_medallion, search_pill, search_row_adopt, search_sheet,
    search_swatch, set_search_chip_state, set_search_footer_hints, set_search_medallion_tone,
    set_search_pill, set_search_row_armed, set_search_tray_focused, set_search_tray_warn,
};
pub use slider::{
    Arrows, Density, Level, check, level, set_muted, set_over_range, slider_row, switch, switch_row,
};
pub use spatial::{Pose, SpatialStage};
pub use surface::{canvas, window};
pub use text::{
    Text, Tone, Weight, glyph, heading, hero_date, live_caption, on_shade, on_wallpaper, overline,
    set_changed, set_mono, set_numeric, set_text_style, set_tone, set_weight, text,
};
pub use tile::{
    Detail, SplitTile, body_name, in_unavailable_tile, name_detail, set_detail, set_failed,
    set_loading, set_tile_status, set_unavailable, tile_split, tile_status_of, tile_toggle,
};
pub use viewfinder::{
    Viewfinder, alt_keycap, set_alt_hints, set_viewfinder_chip, set_viewfinder_docked,
    set_viewfinder_ghost, set_viewfinder_glyph, set_viewfinder_rest, viewfinder,
};

// ── Cairo ───────────────────────────────────────────────────────────────

/// Set `c` as the Cairo source, at `alpha`.
pub fn set_source(cr: &gtk4::cairo::Context, c: posture_tokens::Rgb, alpha: f64) {
    cr.set_source_rgba(c.0, c.1, c.2, alpha);
}
