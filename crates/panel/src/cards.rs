//! The cards of one Helm, and which of them stands where in each phase.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use gtk4::prelude::*;

use posture_ui::shell::Surface;
use posture_ui::ui::{self, SpatialStage, Viewfinder};

use crate::cinemascope::CinemaScope;
use crate::geometry::StageGeometry;
use crate::grading::GradingRail;
use crate::monolith::Monolith;
use crate::pages::Pager;
use crate::phase::{Phase, PhaseController};
use crate::quake::QuakeCurtain;
use crate::search_sheet::SearchSheet;
use crate::veil::StageVeil;

/// The surface, the phase it is in, and a card for each phase. A clone is
/// another handle on the same cards.
#[derive(Clone)]
pub(super) struct Cards {
    /// Multi-card fullscreen layer surface (`Surface::builder().multi_card()`).
    pub(super) surface: Surface,
    pub(super) phase_ctrl: PhaseController,
    pub(super) search_sheet: SearchSheet,
    pub(super) cinemascope: CinemaScope,
    pub(super) grading: GradingRail,
    pub(super) monolith: Monolith,
    pub(super) quake: QuakeCurtain,
    pub(super) veil: StageVeil,
}

/// Puts the cards where a phase wants them.
pub(super) struct Layout {
    pub(super) cards: Cards,
    pub(super) stage: gtk4::glib::WeakRef<SpatialStage>,
    pub(super) viewfinder: Viewfinder,
    pub(super) page_slab: gtk4::glib::WeakRef<gtk4::Box>,
    pub(super) pager: Weak<Pager>,
    pub(super) geometry: Rc<Cell<StageGeometry>>,
}

impl Layout {
    /// Follow the phase with a move, and the size of the stage without one: the
    /// poses are set before the children get their place, so the first frame on
    /// any output is right.
    pub(super) fn follow(self: &Rc<Self>, stage: &SpatialStage) {
        let layout = Rc::downgrade(self);
        self.cards.phase_ctrl.set_on_phase(move |phase| {
            if let Some(layout) = layout.upgrade() {
                layout.apply(phase, true);
            }
        });

        let geometry = self.geometry.clone();
        let phase_ctrl = self.cards.phase_ctrl.clone();
        let layout = Rc::downgrade(self);
        stage.connect_resize(move |w, h| {
            geometry.set(StageGeometry::compute(f64::from(w), f64::from(h)));
            if let Some(layout) = layout.upgrade() {
                layout.apply(phase_ctrl.phase(), false);
            }
        });
    }

    pub(super) fn apply(&self, phase: Phase, animate: bool) {
        if self.cards.cinemascope.is_zooming() {
            return;
        }
        let (Some(stage), Some(page_slab)) = (self.stage.upgrade(), self.page_slab.upgrade())
        else {
            return;
        };
        let g = self.geometry.get();
        let pill = &self.viewfinder.root;
        let pill_was = stage.pose(pill).unwrap_or(g.viewfinder_rest);
        self.dress_viewfinder(phase);

        // Calm atmospheric depth veil behind glass slabs (zero desktop
        // geometry shift or window scaling in every phase).
        let cards = &self.cards;
        cards
            .veil
            .set_phase(phase, cards.surface.is_shown(), animate);

        let move_to = |w: &gtk4::Box, target| {
            if animate {
                stage.animate_to(w, target);
            } else {
                stage.set_pose(w, target);
            }
        };

        // Every other phase's card goes first.
        if phase != Phase::Search {
            cards.search_sheet.set_visible(false, g);
        }
        if phase != Phase::CinemaScope {
            cards.cinemascope.set_visible(false, g, animate, pill_was);
        }
        if phase != Phase::GradingRail {
            cards.grading.set_visible(false, g, animate);
        }
        if phase != Phase::Monolith {
            cards.monolith.set_visible(false, g, animate, pill_was.y);
        }
        if phase != Phase::QuakeCurtain {
            cards.quake.set_visible(false, g, animate);
        }
        if phase != Phase::SpatialPage {
            page_slab.set_visible(false);
        }

        match phase {
            Phase::Rest => move_to(pill, g.viewfinder_rest),
            Phase::SpatialPage => {
                if !page_slab.is_visible() && animate {
                    stage.set_pose(&page_slab, g.enter_from_below(g.page_slab, pill_was.y));
                }
                page_slab.set_visible(true);
                move_to(pill, g.viewfinder_page);
                move_to(&page_slab, g.page_slab);
            }
            Phase::CinemaScope => {
                move_to(pill, g.viewfinder_cinema);
                cards.cinemascope.set_visible(true, g, animate, pill_was);
            }
            Phase::GradingRail => {
                move_to(pill, g.viewfinder_grading);
                cards.grading.set_visible(true, g, animate);
            }
            Phase::Monolith => {
                move_to(pill, g.viewfinder_monolith);
                cards.monolith.set_visible(true, g, animate, pill_was.y);
            }
            Phase::QuakeCurtain => {
                cards.quake.set_visible(true, g, animate);
                move_to(pill, g.viewfinder_quake);
            }
            Phase::Search => {
                let sheet = cards.search_sheet.widget();
                let target = g.search_pose();
                if !sheet.is_visible() && animate {
                    stage.set_pose(sheet, g.enter_from_below(target, pill_was.y));
                }
                cards.search_sheet.set_visible(true, g);
                move_to(pill, g.viewfinder_search);
                move_to(sheet, target);
            }
        }
    }

    /// The pill's look in `phase`: prominent at rest, docked in the curtain's
    /// one slab of glass, with the phase's glyph and chip.
    fn dress_viewfinder(&self, phase: Phase) {
        let vf = &self.viewfinder;
        vf.root.set_visible(true);
        ui::set_viewfinder_rest(vf, phase == Phase::Rest);
        ui::set_viewfinder_docked(vf, phase == Phase::QuakeCurtain);
        if phase != Phase::QuakeCurtain {
            ui::set_viewfinder_ghost(vf, None);
        }
        ui::set_viewfinder_glyph(vf, phase.glyph(), phase != Phase::Rest);
        let page_chip = (phase == Phase::SpatialPage)
            .then(|| self.pager.upgrade().and_then(|p| p.page_prefix()))
            .flatten();
        ui::set_viewfinder_chip(vf, page_chip.or_else(|| phase.chip()));
    }
}
