//! Leaving the Helm. The ways out differ a little, on purpose or by history;
//! here they stand side by side:
//!
//! | Way out | Stops which cards | Then |
//! |---|---|---|
//! | [`leave`]: a zoom into a window, a command run | none | fade, hide |
//! | [`leave_from_search`]: an inhibitor armed | all but the search sheet | fade, hide |
//! | [`Cards::dismiss`]: Escape, a click beside, a result opened | all | fade, hide |
//! | [`Cards::close`]: the panel's key, another surface opening | all; a running zoom goes on | fade, hide if shown |
//! | the window unmapped, the panel dropped | all | veil gone at once |
//!
//! The hide ends in the unmap, so the first two stop the rest there.

use std::rc::Rc;

use gtk4::prelude::*;

use posture_ui::shell::Surface;
use posture_widgets::network::NetworkSection;

use crate::cards::Cards;
use crate::cinemascope::CinemaScope;
use crate::grading::GradingRail;
use crate::monolith::Monolith;
use crate::phase::PhaseController;
use crate::quake::QuakeCurtain;
use crate::veil::StageVeil;

/// Out, from a card that has done its work.
pub(super) fn leave(
    surface: &Surface,
    phase_ctrl: &PhaseController,
    veil: &StageVeil,
) -> Rc<dyn Fn()> {
    let (surface, phase_ctrl, veil) = (surface.clone(), phase_ctrl.clone(), veil.clone());
    Rc::new(move || {
        phase_ctrl.cancel_pending();
        veil.fade_out();
        surface.hide();
    })
}

/// Out from a row of the search sheet, which is not built yet when this is made.
pub(super) fn leave_from_search(
    surface: &Surface,
    phase_ctrl: &PhaseController,
    veil: &StageVeil,
    cinemascope: &CinemaScope,
    grading: &GradingRail,
    monolith: &Monolith,
    quake: &QuakeCurtain,
) -> Rc<dyn Fn()> {
    let (surface, phase_ctrl, veil) = (surface.clone(), phase_ctrl.clone(), veil.clone());
    let (cinemascope, grading) = (cinemascope.clone(), grading.clone());
    let (monolith, quake) = (monolith.clone(), quake.clone());
    Rc::new(move || {
        phase_ctrl.cancel_pending();
        cinemascope.stop_capture();
        grading.commit_and_exit();
        monolith.reset();
        quake.cancel_stream();
        veil.fade_out();
        surface.hide();
    })
}

impl Cards {
    /// Every card at rest: captures stopped, previews kept, streams ended.
    fn stop(&self) {
        self.phase_ctrl.cancel_pending();
        self.search_sheet.stop_capture();
        self.search_sheet.commit_preview();
        self.cinemascope.stop_capture();
        self.grading.commit_and_exit();
        self.monolith.reset();
        self.quake.cancel_stream();
    }

    /// The number beside each thing Alt and a digit choose, while Alt is held.
    pub(super) fn alt_hints(&self, on: bool) {
        self.search_sheet.set_alt_hints(on);
        self.cinemascope.set_alt_hints(on);
        self.grading.set_alt_hints(on);
        self.monolith.set_alt_hints(on);
        self.quake.set_alt_hints(on);
    }

    pub(super) fn dismiss(&self) {
        self.stop();
        self.veil.fade_out();
        self.surface.hide();
    }

    /// Like [`Cards::dismiss`], but a zoom into a window that runs is left to
    /// end by itself, and a Helm that is not shown is not hidden again.
    pub(super) fn close(&self, shown: bool) {
        self.phase_ctrl.cancel_pending();
        self.search_sheet.stop_capture();
        self.search_sheet.commit_preview();
        self.grading.commit_and_exit();
        self.monolith.reset();
        self.quake.cancel_stream();
        self.veil.fade_out();
        if !self.cinemascope.is_zooming() {
            self.cinemascope.stop_capture();
        }
        if shown {
            self.surface.hide();
        }
    }

    /// The panel goes: nothing may draw after this.
    pub(super) fn teardown(&self) {
        self.stop();
        self.veil.hide_now();
        self.surface.teardown();
    }

    /// The network page scans and the veil shows only while the window is
    /// mapped; unmapped, everything is at rest, whoever hid it.
    pub(super) fn follow_window(&self, network: &NetworkSection) {
        let window = self.surface.window();
        {
            let (cards, network) = (self.clone(), network.clone());
            window.connect_map(move |_| {
                network.set_helm_shown(true);
                if cards.surface.is_shown() {
                    cards.veil.set_monitor(cards.surface.monitor().as_ref());
                    cards.veil.set_phase(cards.phase_ctrl.phase(), true, true);
                }
            });
        }
        let (cards, network) = (self.clone(), network.clone());
        window.connect_unmap(move |_| {
            network.set_helm_shown(false);
            cards.stop();
            cards.alt_hints(false);
            cards.veil.hide_now();
        });
    }
}
