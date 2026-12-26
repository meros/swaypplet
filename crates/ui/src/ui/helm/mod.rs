//! The widgets only the Helm (`crates/panel`) uses, one file for each thing it
//! shows. They are here and not in the panel because only `crate::ui` may name a
//! component's classes (design lint `rust-ui-class`).

mod cinemascope;
mod grading;
mod monolith;
mod quake;
mod search_sheet;
mod viewfinder;

pub use cinemascope::{
    CinemaCard, WorkspaceRail, cinema_card, set_cinema_active, workspace_rail, ws_pill,
};
pub use grading::{
    GradingPod, GradingRailCard, grading_pod, grading_rail, grading_segmented,
    grading_toggle_state, set_grading_comparing, set_grading_pod_active,
    set_grading_segment_active, set_grading_toggle_state,
};
pub use monolith::{
    MonolithCard, MonolithTapeChip, monolith_card, monolith_tape_chip, set_monolith_chip_active,
    set_monolith_compact, set_monolith_copied, set_monolith_muted,
};
pub use quake::{
    QuakeCurtainCard, QuakeShard, QuakeStatus, quake_curtain, quake_shard,
    refresh_quake_tag_colors, set_quake_prompt, set_quake_shard_active, set_quake_status,
};
pub use search_sheet::{
    FOOTER_HINT_SLOTS, MedallionTone, SearchFooterHint, SearchPillTone, SearchSheetCard,
    search_chip, search_code, search_medallion, search_pill, search_row_adopt, search_sheet,
    search_swatch, set_search_chip_state, set_search_footer_hints, set_search_medallion_tone,
    set_search_pill, set_search_row_armed, set_search_tray_focused, set_search_tray_warn,
};
pub use viewfinder::{
    Viewfinder, alt_keycap, set_alt_hints, set_viewfinder_chip, set_viewfinder_docked,
    set_viewfinder_ghost, set_viewfinder_glyph, set_viewfinder_rest, viewfinder,
};
