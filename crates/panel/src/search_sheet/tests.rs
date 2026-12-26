//! Colours, badges, thresholds and the text of the footer.

use posture_settings_kit::search::Choice;

use super::format::{
    format_open_windows_warning, format_store_badge, is_compact_segmented, parse_color, rgb_to_hsl,
};
use super::glide::moved_enough;

#[test]
fn pointer_slop_blocks_resting_and_sub_2px_wobble() {
    assert!(!moved_enough((100.0, 200.0), (100.0, 200.0)));
    assert!(!moved_enough((100.0, 200.0), (101.0, 201.0))); // sqrt(2) < 2.0
    assert!(!moved_enough((100.0, 200.0), (102.0, 200.0))); // == 2.0
    assert!(moved_enough((100.0, 200.0), (102.1, 200.0))); // > 2.0
}

#[test]
fn parse_color_handles_hex_and_rgb_and_rejects_prose() {
    assert_eq!(parse_color("#689d6a"), Some((104, 157, 106)));
    assert_eq!(parse_color("  #abc  "), Some((170, 187, 204)));
    assert_eq!(parse_color("#689d6aff"), Some((104, 157, 106)));
    assert_eq!(parse_color("rgb(104, 157, 106)"), Some((104, 157, 106)));
    assert_eq!(parse_color("rgba(255, 0, 128, 0.5)"), Some((255, 0, 128)));
    assert_eq!(parse_color("rgb(10 20 30)"), Some((10, 20, 30)));
    assert_eq!(parse_color("SELECT #689d6a FROM t"), None);
    assert_eq!(parse_color("#689d6a\n#ffffff"), None);
    assert_eq!(parse_color("rgb(300, 0, 0)"), None);
}

#[test]
fn rgb_to_hsl_matches_gruvbox_aqua() {
    assert_eq!(rgb_to_hsl(104, 157, 106), (122, 21, 51));
    assert_eq!(rgb_to_hsl(0, 0, 0), (0, 0, 0));
    assert_eq!(rgb_to_hsl(255, 255, 255), (0, 0, 100));
}

#[test]
fn compact_segmented_accepts_three_short_choices_and_rejects_four() {
    const THREE: &[Choice] = &[
        Choice::new("Short", "short"),
        Choice::new("Normal", "normal"),
        Choice::new("Long", "long"),
    ];
    const FOUR: &[Choice] = &[
        Choice::new("Top R", "top_right"),
        Choice::new("Top L", "top_left"),
        Choice::new("Bot R", "bottom_right"),
        Choice::new("Bot L", "bottom_left"),
    ];
    assert!(is_compact_segmented(THREE));
    assert!(!is_compact_segmented(FOUR));
}

#[test]
fn format_store_badge_formats_durations_and_percentages() {
    assert_eq!(
        format_store_badge("idle.suspend_after_s", &serde_json::json!(1200)),
        Some("20 min".into())
    );
    assert_eq!(
        format_store_badge("idle.lock_after_s", &serde_json::json!(0)),
        Some("Off".into())
    );
    assert_eq!(
        format_store_badge("idle.dim_level", &serde_json::json!(25)),
        Some("25%".into())
    );
    assert_eq!(
        format_store_badge("look.wallpaper", &serde_json::json!("/home/u/wall.jpg")),
        None
    );
}

#[test]
fn format_open_windows_warning_summarizes_counts() {
    assert_eq!(
        format_open_windows_warning(&[]),
        "No open windows will close"
    );
    assert_eq!(
        format_open_windows_warning(&[
            ("Firefox".into(), 3),
            ("Ghostty".into(), 2),
            ("Fyr".into(), 1),
        ]),
        "⚠ 6 open windows will close: Firefox (3), Ghostty (2), Fyr (1)"
    );
}
