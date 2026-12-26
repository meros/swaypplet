//! Where every card of the Helm stands on a screen of a given size.

use posture_ui::ui::Pose;

/// Hero viewfinder pill height in logical pixels: exact `2 × --radius-card`
/// (`66 px`) true capsule, concentric with the `40 px` (`--row-height`) cog at
/// `--space-4` (`12 px`) padding + `1 px` border (`20 + 12 + 1 = 33`). Kept
/// uniform across phases so `Rest <-> Search / SpatialPage` is a pure GPU
/// vertical glide with zero per-frame `SearchEntry` re-layout.
pub const VIEWFINDER_H: f64 = 66.0;

/// Maximum height of the Single-Slab Inline Search sheet (`min(480, usable)`).
pub const SEARCH_MAX_H: f64 = 480.0;

/// Flanking scale factor for CinemaScope side cards (`1.0×` center, `0.88×`
/// flanking).
pub const CINEMA_FLANK_SCALE: f64 = 0.88;

/// Bottom margin for the DaVinci Grading Rail in logical pixels.
pub const GRADING_BOTTOM_MARGIN: f64 = 16.0;

/// Height of the DaVinci Grading Rail glass slab in logical pixels.
pub const GRADING_RAIL_H: f64 = 96.0;

/// Target width & height of the centered Braun Calculator Monolith.
pub const MONOLITH_W: f64 = 460.0;
pub const MONOLITH_H: f64 = 260.0;

/// Maximum viewport height ratio for the flush-top QuakeCurtain.
pub const QUAKE_MAX_VH: f64 = 0.40;

/// All slab target poses for a given `(stage_w, stage_h)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageGeometry {
    pub stage_w: f64,
    pub stage_h: f64,
    pub viewfinder_rest: Pose,
    pub viewfinder_search: Pose,
    pub viewfinder_page: Pose,
    pub viewfinder_cinema: Pose,
    pub viewfinder_grading: Pose,
    pub viewfinder_monolith: Pose,
    pub viewfinder_quake: Pose,
    pub workspace_rail: Pose,
    /// Upper-bound bounding box of the centered Single-Slab Search sheet
    /// (`width == viewfinder_search.width`, `height <= 480 px`). Use
    /// [`Self::search_pose`] for natural content-fitted allocation on
    /// `SpatialStage`.
    pub search_slab: Pose,
    /// Whether usable height below `#viewfinder` is `>= 480 px` (hides the
    /// quiet footer strip on short outputs so rows keep maximum room).
    pub search_show_footer: bool,
    pub page_slab: Pose,
    pub grading_rail: Pose,
    pub monolith_slab: Pose,
    pub quake_curtain: Pose,
    /// Width of the right `28%` history/runner rail inside `QuakeCurtain`.
    pub quake_rail_w: i32,
    /// Maximum number of live pods in the DaVinci Grading Rail (`4` on wide
    /// screens, `3` on narrower outputs so sliders stay wide and tactile).
    pub grading_max_pods: usize,
    /// Whether the stage is wide enough (`>= 860 px`) for the 3-card
    /// panoramic CinemaScope deck; narrow outputs display the centered solo
    /// card cleanly without clipping or overlap.
    pub cinema_wide: bool,
    /// `[left_flank (0.88x), center_active (1.0x), right_flank (0.88x)]`
    /// panoramic glass card poses.
    pub cinema_slots: [Pose; 3],
    /// Centered panoramic solo card pose (used when 1 window matches or on
    /// narrow outputs).
    pub cinema_solo: Pose,
    /// 16:9 `LivePicture` box inside each 3-card deck slot (logical pixels).
    pub cinema_pic_size: (i32, i32),
    /// 16:9 `LivePicture` box inside the solo panoramic card (logical pixels).
    pub cinema_solo_pic_size: (i32, i32),
}

impl StageGeometry {
    /// Compute non-overlapping slab poses for `stage_w × stage_h`.
    pub fn compute(stage_w: f64, stage_h: f64) -> Self {
        let w = stage_w.max(320.0);
        let h = stage_h.max(240.0);
        let margin_x = f64::from(posture_tokens::space(4)); // 12 px outer safety
        let gutter = f64::from(posture_tokens::space(4)); // 12 px air gap (--space-4)
        let max_w = (w - margin_x * 2.0).max(280.0);

        // ── Constant #viewfinder width across Rest, Search, SpatialPage, GradingRail ──
        let rest_w = (w * 0.48).clamp(540.0, 680.0).min(max_w);
        let rest_x = ((w - rest_w) * 0.5).round();
        let rest_floor = 160.0_f64.min((h * 0.20).max(16.0));
        let rest_y = (h * 0.24).clamp(rest_floor, 300.0).round();
        let viewfinder_rest = Pose::rect(rest_x, rest_y, rest_w.round(), VIEWFINDER_H);

        // ── Search viewfinder: top 9vh, exact Rest width for pure vertical GPU glide ──
        let search_vf_w = rest_w;
        let search_vf_x = ((w - search_vf_w) * 0.5).round();
        let search_vf_y = (h * 0.09).clamp(16.0, 120.0).round();
        let viewfinder_search =
            Pose::rect(search_vf_x, search_vf_y, search_vf_w.round(), VIEWFINDER_H);

        // ── Single Search Slab: exact #viewfinder width, content-fitted up to min(480, usable) ──
        let slab_y = (search_vf_y + VIEWFINDER_H + gutter).round();
        let bottom_pad = (h * 0.06).clamp(16.0, 48.0).round();
        let usable_h = (h - slab_y - bottom_pad).max(120.0);
        let search_show_footer = usable_h >= SEARCH_MAX_H;
        let search_max_h = usable_h.min(SEARCH_MAX_H).round();
        let search_slab = Pose::rect(search_vf_x, slab_y, search_vf_w.round(), search_max_h);

        // ── SpatialPage: top-docked viewfinder + centered 780px glass page slab ──
        // Keep the Rest pill's width so Rest <-> SpatialPage is a pure vertical
        // glide without per-frame SearchEntry width re-layout.
        let page_vf_w = rest_w;
        let page_vf_x = ((w - page_vf_w) * 0.5).round();
        let page_vf_y = (h * 0.05).clamp(18.0, 64.0).round();
        let viewfinder_page = Pose::rect(page_vf_x, page_vf_y, page_vf_w.round(), VIEWFINDER_H);

        let page_w = (w * 0.72).clamp(440.0, 780.0).min(max_w).round();
        let page_x = ((w - page_w) * 0.5).round();
        let page_y = (page_vf_y + VIEWFINDER_H + gutter).round();
        let page_h = (h - page_y - bottom_pad).clamp(180.0, 620.0).round();
        let page_slab = Pose::rect(page_x, page_y, page_w, page_h);

        // ── CinemaScope: top: 18px viewfinder + Workspace Rail + 94vw 16:9 deck ──
        let cinema_top_y = 18.0;
        let cinema_total_w = (w * 0.94).min(1680.0).min(max_w).floor();
        let cinema_start_x = ((w - cinema_total_w) * 0.5).round();
        let (viewfinder_cinema, workspace_rail, deck_top_y) = if cinema_total_w >= 720.0 {
            let vf_w = (cinema_total_w * 0.40).clamp(320.0, 480.0).round();
            let rail_w = (cinema_total_w - vf_w - gutter).max(200.0).floor();
            let vf = Pose::rect(cinema_start_x, cinema_top_y, vf_w, VIEWFINDER_H);
            let rail = Pose::rect(
                cinema_start_x + vf_w + gutter,
                cinema_top_y,
                rail_w,
                VIEWFINDER_H,
            );
            (vf, rail, cinema_top_y + VIEWFINDER_H + gutter * 1.5)
        } else {
            let vf = Pose::rect(cinema_start_x, cinema_top_y, cinema_total_w, VIEWFINDER_H);
            let rail_h = 44.0;
            let rail_y = cinema_top_y + VIEWFINDER_H + gutter;
            let rail = Pose::rect(cinema_start_x, rail_y, cinema_total_w, rail_h);
            (vf, rail, rail_y + rail_h + gutter)
        };

        let deck_gutter = f64::from(posture_tokens::space(5)); // 16 px panoramic air gap
        let deck_avail_h = (h - deck_top_y - bottom_pad).max(160.0);
        // Card padding (space-3 * 2 = 16 px) + footer (~56 px) = 72 px vertical chrome,
        // 16 px horizontal padding.
        let card_pad_x = f64::from(posture_tokens::space(3)) * 2.0;
        let card_chrome_h = 74.0;
        let cinema_wide = w >= 860.0;

        // 3-card panoramic deck: center (1.0x) + two flanks (0.88x) inside 94vw.
        let max_slot_w = ((cinema_total_w - deck_gutter * 2.0) / (1.0 + 2.0 * CINEMA_FLANK_SCALE))
            .floor()
            .clamp(240.0, 620.0);
        let max_slot_h = deck_avail_h.min(480.0);
        let (slot_w, slot_h, cinema_pic_size) =
            fit_cinema_card(max_slot_w, max_slot_h, card_pad_x, card_chrome_h);

        let slot_y = (deck_top_y + ((deck_avail_h - slot_h) * 0.5).max(0.0)).round();
        let center_x = ((w - slot_w) * 0.5).round();
        let flank_vis_w = slot_w * CINEMA_FLANK_SCALE;
        // Centered scale shrinks each side by `(slot_w - flank_vis_w) / 2`.
        // Compute unscaled `pose.x` so the scaled visual rects sit exactly
        // `deck_gutter` apart from the center card with zero overlap.
        let scale_inset = (slot_w - flank_vis_w) * 0.5;
        let left_vis_x = (center_x - deck_gutter - flank_vis_w).floor();
        let right_vis_x = (center_x + slot_w + deck_gutter).ceil();
        let left_x = (left_vis_x - scale_inset).floor();
        let right_x = (right_vis_x - scale_inset).ceil();

        let cinema_slots = [
            Pose::rect(left_x, slot_y, slot_w, slot_h).with_scale(CINEMA_FLANK_SCALE),
            Pose::rect(center_x, slot_y, slot_w, slot_h),
            Pose::rect(right_x, slot_y, slot_w, slot_h).with_scale(CINEMA_FLANK_SCALE),
        ];

        // Solo panoramic card: generous 16:9 focal stage when 1 window matches
        // or on narrow screens.
        let solo_max_w = (cinema_total_w * 0.72)
            .clamp(280.0, 880.0)
            .min(cinema_total_w);
        let solo_max_h = deck_avail_h.min(560.0);
        let (solo_w, solo_h, cinema_solo_pic_size) =
            fit_cinema_card(solo_max_w, solo_max_h, card_pad_x, card_chrome_h);
        let solo_x = ((w - solo_w) * 0.5).round();
        let solo_y = (deck_top_y + ((deck_avail_h - solo_h) * 0.5).max(0.0)).round();
        let cinema_solo = Pose::rect(solo_x, solo_y, solo_w, solo_h);

        // ── DaVinci Grading Rail: bottom 16 px above the bar, min(1320, 94vw) × 96 px ──
        // Keeping `#viewfinder` centered directly above the rail at `rest_w`
        // keeps ≥85% of the live desktop crystal clear, avoids overlapping the
        // bottom bar's glass, avoids horizontal SearchEntry re-layout, and
        // guarantees zero mid-spring overlap from every prior phase.
        let bar_inset = f64::from(posture_tokens::BAR_HEIGHT) + 4.0;
        let rail_w = (w * 0.94).min(1320.0).min(max_w).floor();
        let rail_x = ((w - rail_w) * 0.5).round();
        let rail_y = (h - bar_inset - GRADING_BOTTOM_MARGIN - GRADING_RAIL_H)
            .max(VIEWFINDER_H + gutter + 16.0)
            .round();
        let grading_rail = Pose::rect(rail_x, rail_y, rail_w, GRADING_RAIL_H);
        let grading_vf_w = rest_w.min(rail_w);
        let grading_vf_x = ((w - grading_vf_w) * 0.5).round();
        let grading_vf_y = (rail_y - gutter - VIEWFINDER_H).max(16.0).round();
        let viewfinder_grading = Pose::rect(
            grading_vf_x,
            grading_vf_y,
            grading_vf_w.round(),
            VIEWFINDER_H,
        );
        let grading_max_pods = if rail_w >= 960.0 { 4 } else { 3 };

        // ── Braun Calculator Monolith: centered y ≈ 36vh viewfinder + 460×260 slab ──
        let mono_gap = f64::from(posture_tokens::space(3)); // 8 px (--space-3)
        let mono_w = MONOLITH_W.min(max_w).round();
        let mono_x = ((w - mono_w) * 0.5).round();
        let mono_avail_h = (h - bar_inset - 32.0 - VIEWFINDER_H - mono_gap).max(160.0);
        let mono_h = MONOLITH_H.min(mono_avail_h).round();
        let mono_max_vf_y = (h - bar_inset - 16.0 - VIEWFINDER_H - mono_gap - mono_h).max(16.0);
        let mono_vf_y = (h * 0.36).clamp(16.0, mono_max_vf_y).round();
        let viewfinder_monolith = Pose::rect(mono_x, mono_vf_y, mono_w, VIEWFINDER_H);
        let monolith_slab = Pose::rect(
            mono_x,
            (mono_vf_y + VIEWFINDER_H + mono_gap).round(),
            mono_w,
            mono_h,
        );

        // ── Flush-top QuakeCurtain: top 0, 100vw, <= 40vh, [0, 0, R, R] radii ──
        let quake_h = (h * QUAKE_MAX_VH)
            .clamp(180.0, 440.0)
            .min((h * QUAKE_MAX_VH).floor().max(160.0))
            .round();
        let quake_curtain = Pose::rect(0.0, 0.0, w.round(), quake_h);
        let viewfinder_quake = Pose::rect(0.0, 0.0, w.round(), VIEWFINDER_H);
        let quake_rail_w = (w * 0.28).clamp(180.0, 420.0).round() as i32;

        Self {
            stage_w: w,
            stage_h: h,
            viewfinder_rest,
            viewfinder_search,
            viewfinder_page,
            viewfinder_cinema,
            viewfinder_grading,
            viewfinder_monolith,
            viewfinder_quake,
            workspace_rail,
            search_slab,
            search_show_footer,
            page_slab,
            grading_rail,
            monolith_slab,
            quake_curtain,
            quake_rail_w,
            grading_max_pods,
            cinema_wide,
            cinema_slots,
            cinema_solo,
            cinema_pic_size,
            cinema_solo_pic_size,
        }
    }

    /// Natural content-fitted pose for `SearchSheet` on `SpatialStage`
    /// (`height = 0.0` delegates exact height to GTK's natural measurement,
    /// capped by `search_slab.height` via the list scroller's budget).
    pub fn search_pose(&self) -> Pose {
        Pose::rect(
            self.search_slab.x,
            self.search_slab.y,
            self.search_slab.width,
            0.0,
        )
    }

    /// Starting pose for the centered Monolith slab entering from below its
    /// target so it never overlaps `#viewfinder` during the spring glide.
    pub fn enter_monolith(&self, from_vf_y: f64) -> Pose {
        let gap = f64::from(posture_tokens::space(3));
        let min_y = (from_vf_y + VIEWFINDER_H + gap)
            .max(self.monolith_slab.y + 18.0)
            .round();
        Pose::rect(
            self.monolith_slab.x,
            min_y,
            self.monolith_slab.width,
            self.monolith_slab.height,
        )
    }

    /// Starting pose for the DaVinci Grading Rail entering from below its
    /// settled bottom-16 px dock so it rises cleanly without ever overlapping
    /// `#viewfinder`.
    pub fn enter_grading_rail(&self) -> Pose {
        Pose::rect(
            self.grading_rail.x,
            (self.grading_rail.y + 28.0).round(),
            self.grading_rail.width,
            self.grading_rail.height,
        )
    }

    /// Starting pose for slabs entering from `Rest` so they glide upward in
    /// lockstep beneath `#viewfinder` with zero mid-spring overlap.
    ///
    /// Keeps `scale = 1.0` so GTK4's glyph atlas and `ScrollFade` offscreen
    /// render targets stay cached across every frame of the glide.
    pub fn enter_from_below(&self, target: Pose, from_vf_y: f64) -> Pose {
        let gutter = f64::from(posture_tokens::space(4));
        let min_y = (from_vf_y + VIEWFINDER_H + gutter).max(target.y);
        Pose::rect(target.x, min_y, target.width, target.height).with_scale(target.scale)
    }
}

/// Size a 16:9 CinemaScope card within `(max_w, max_h)` so its live picture
/// stays exact 16:9 without overflowing either dimension.
fn fit_cinema_card(max_w: f64, max_h: f64, pad_x: f64, chrome_h: f64) -> (f64, f64, (i32, i32)) {
    let max_pic_w = (max_w - pad_x).max(160.0);
    let max_pic_h = (max_h - chrome_h).max(90.0);
    let (pic_w, pic_h) = if max_pic_w * 9.0 / 16.0 <= max_pic_h {
        (max_pic_w, max_pic_w * 9.0 / 16.0)
    } else {
        (max_pic_h * 16.0 / 9.0, max_pic_h)
    };
    let pic_w = pic_w.floor().max(160.0);
    let pic_h = pic_h.floor().max(90.0);
    let card_w = (pic_w + pad_x).round().min(max_w);
    let card_h = (pic_h + chrome_h).round().min(max_h);
    (card_w, card_h, (pic_w as i32, pic_h as i32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phase::Phase;
    use posture_ui::ui::spatial::check_non_overlapping;

    #[test]
    fn stage_geometry_never_overlaps_across_resolutions() {
        for (w, h) in [
            (2560.0, 1440.0),
            (1920.0, 1080.0),
            (1440.0, 900.0),
            (1200.0, 800.0),
            (1200.0, 480.0),
            (900.0, 700.0),
            (640.0, 480.0),
        ] {
            let g = StageGeometry::compute(w, h);
            // Single Search slab matches #viewfinder width exactly and never overlaps it.
            assert_eq!(g.search_slab.width, g.viewfinder_search.width);
            assert_eq!(g.search_slab.x, g.viewfinder_search.x);
            assert!(g.search_slab.height <= SEARCH_MAX_H);
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_search, g.search_slab]),
                Ok(()),
                "search overlap at {w}x{h}"
            );

            // Check entering pose from Rest never overlaps viewfinder_rest.
            assert_eq!(
                check_non_overlapping(&[
                    g.viewfinder_rest,
                    g.enter_from_below(g.search_slab, g.viewfinder_rest.y),
                ]),
                Ok(()),
                "entering search overlap at {w}x{h}"
            );

            // SpatialPage viewfinder + page slab never overlap.
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_page, g.page_slab]),
                Ok(()),
                "page overlap at {w}x{h}"
            );

            // CinemaScope viewfinder + Workspace Rail + solo card never overlap.
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_cinema, g.workspace_rail, g.cinema_solo]),
                Ok(()),
                "cinemascope solo overlap at {w}x{h}"
            );

            // CinemaScope viewfinder + Workspace Rail + all 3 panoramic cards never overlap.
            if g.cinema_wide {
                let cinema_all = [
                    g.viewfinder_cinema,
                    g.workspace_rail,
                    g.cinema_slots[0],
                    g.cinema_slots[1],
                    g.cinema_slots[2],
                ];
                assert_eq!(
                    check_non_overlapping(&cinema_all),
                    Ok(()),
                    "cinemascope 3-card overlap at {w}x{h}: {cinema_all:?}"
                );
            }

            // DaVinci Grading Rail + viewfinder never overlap (settled or entering).
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_grading, g.grading_rail]),
                Ok(()),
                "grading rail settled overlap at {w}x{h}"
            );
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_grading, g.enter_grading_rail()]),
                Ok(()),
                "grading rail entry overlap at {w}x{h}"
            );
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_search, g.enter_grading_rail()]),
                Ok(()),
                "grading rail entry vs search vf overlap at {w}x{h}"
            );
            if w >= 1280.0 && h >= 800.0 {
                let covered = g.grading_rail.width * g.grading_rail.height
                    + g.viewfinder_grading.width * g.viewfinder_grading.height;
                let clear_ratio = 1.0 - covered / (w * h);
                assert!(
                    clear_ratio >= 0.85,
                    "grading rail must leave >= 85% desktop clear at {w}x{h}, got {:.1}%",
                    clear_ratio * 100.0
                );
            }

            // Braun Calculator Monolith + viewfinder never overlap (settled or entering).
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_monolith, g.monolith_slab]),
                Ok(()),
                "monolith settled overlap at {w}x{h}"
            );
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_rest, g.enter_monolith(g.viewfinder_rest.y)]),
                Ok(()),
                "monolith entry from Rest overlap at {w}x{h}"
            );
            assert_eq!(
                check_non_overlapping(&[
                    g.viewfinder_search,
                    g.enter_monolith(g.viewfinder_search.y),
                ]),
                Ok(()),
                "monolith entry from Search overlap at {w}x{h}"
            );
            if w >= 600.0 && h >= 600.0 {
                assert_eq!(g.monolith_slab.width, MONOLITH_W);
                assert_eq!(g.monolith_slab.height, MONOLITH_H);
            }

            // Flush-top QuakeCurtain: top 0, 100vw, <= 40vh.
            assert_eq!(g.quake_curtain.x, 0.0);
            assert_eq!(g.quake_curtain.y, 0.0);
            assert_eq!(g.quake_curtain.width, w);
            assert!(
                g.quake_curtain.height <= h * QUAKE_MAX_VH + 1.0,
                "quake curtain height {} exceeds 40vh at {w}x{h}",
                g.quake_curtain.height
            );
            assert_eq!(g.viewfinder_quake.x, 0.0);
            assert_eq!(g.viewfinder_quake.y, 0.0);
            assert_eq!(g.viewfinder_quake.width, w);
        }
        assert_eq!(
            Phase::GradingRail.veil_alpha(posture_tokens::Mode::Dark),
            0.0,
            "GradingRail must keep desktop 100% clear and true-color"
        );
        assert_eq!(
            Phase::QuakeCurtain.veil_alpha(posture_tokens::Mode::Dark),
            0.0,
            "QuakeCurtain must keep desktop below clear"
        );
    }

    #[test]
    fn search_sheet_geometry_clamps_width_and_hides_footer_on_short_outputs() {
        let wide = StageGeometry::compute(1440.0, 900.0);
        assert_eq!(wide.viewfinder_rest.width, 680.0);
        assert_eq!(wide.viewfinder_search.width, 680.0);
        assert_eq!(wide.viewfinder_page.width, 680.0);
        assert_eq!(wide.viewfinder_grading.width, 680.0);
        assert_eq!(wide.search_slab.width, 680.0);
        assert_eq!(wide.search_slab.height, SEARCH_MAX_H);
        assert!(wide.search_show_footer);

        let narrow = StageGeometry::compute(440.0, 720.0);
        assert_eq!(narrow.search_slab.width, 416.0); // 440 - 24
        assert_eq!(narrow.viewfinder_search.width, 416.0);

        let short = StageGeometry::compute(1200.0, 480.0);
        assert!(!short.search_show_footer);
        assert!(short.search_slab.height < SEARCH_MAX_H);
    }

    #[test]
    fn rest_viewfinder_is_concentric_hero_capsule() {
        // Exact 2 × --radius-card (66 px) so #viewfinder is a true capsule
        // concentric with the 40 px (--row-height) cog at --space-4 (12 px) +
        // 1 px border across every phase.
        assert_eq!(
            VIEWFINDER_H,
            f64::from(posture_tokens::radius("card")) * 2.0
        );

        let g = StageGeometry::compute(1440.0, 900.0);
        assert_eq!(g.viewfinder_rest.height, VIEWFINDER_H);
        assert_eq!(g.viewfinder_rest.width, 680.0);
        // Same width & height across Rest, Search, SpatialPage, and GradingRail
        // so vertical glides avoid per-frame SearchEntry re-layout.
        assert_eq!(g.viewfinder_search.width, g.viewfinder_rest.width);
        assert_eq!(g.viewfinder_search.height, g.viewfinder_rest.height);
        assert_eq!(g.viewfinder_page.width, g.viewfinder_rest.width);
        assert_eq!(g.viewfinder_page.height, g.viewfinder_rest.height);
        assert_eq!(g.viewfinder_grading.width, g.viewfinder_rest.width);
        assert_eq!(g.viewfinder_grading.height, g.viewfinder_rest.height);
    }
}
