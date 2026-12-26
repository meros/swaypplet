//! What a new set of search results does: it opens a page, or feeds the cards
//! and lets the phase follow the query.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use posture_launcher::route::Route;
use posture_launcher::{LauncherView, SearchSnapshot, WINDOW_PROVIDER};
use posture_widgets::network::NetworkSection;

use crate::cards::Cards;
use crate::geometry::StageGeometry;
use crate::grading;
use crate::pages::{Door, Pager, resolve};
use crate::phase::{self, Phase, QuerySignals};

pub(super) struct Results {
    pub(super) cards: Cards,
    pub(super) pager: Weak<Pager>,
    pub(super) network: NetworkSection,
    pub(super) geometry: Rc<Cell<StageGeometry>>,
}

impl Results {
    pub(super) fn follow(self, launcher: &LauncherView) {
        launcher.set_on_results(move |snap: &SearchSnapshot| self.take(snap));
    }

    fn take(&self, snap: &SearchSnapshot) {
        let cards = &self.cards;
        if !cards.surface.is_shown() {
            return;
        }
        let Some(pager) = self.pager.upgrade() else {
            return;
        };
        if pager.quiet.get() {
            return;
        }
        let text = snap.query.as_str();
        // elephant's answer for the empty field the Helm opened on:
        // it must not close a page opened over it since, however
        // late it comes. Emptying a typed prefix still does.
        if text.is_empty() && pager.page().is_some() && pager.door.get() != Door::Typed {
            return;
        }
        let routes_page = self.route_page(&pager, text);
        let typed = !routes_page && !text.trim().is_empty();

        // When inside CinemaScope on a non-prefix non-empty query,
        // narrow the window deck live unless the user replaced the
        // base query completely (in which case return to Search).
        if cards.phase_ctrl.phase() == Phase::CinemaScope
            && typed
            && phase::PhaseMachine::explicit_prefix(text, false).is_none()
        {
            if cards.cinemascope.on_query(text) {
                return;
            }
            cards.cinemascope.stop_capture();
            cards.phase_ctrl.force(Phase::Search);
        }

        let signals = QuerySignals {
            clear_setting: grading::has_clear_control(snap),
            any_setting: grading::has_any_control(snap),
            natural_calc: posture_launcher::looks_like_arithmetic(text),
            calc_like: phase::looks_calc_like(text),
            routes_page,
            has_app_match: snap
                .results
                .iter()
                .any(|r| r.provider == "desktopapplications" || r.provider == WINDOW_PROVIDER),
        };
        if typed {
            self.feed_cards(snap, &signals);
        } else if cards.phase_ctrl.phase() == Phase::QuakeCurtain {
            cards.quake.cancel_stream();
        }
        cards.phase_ctrl.on_query(text, signals);
    }

    /// Show the page `text` names, or leave the one that is open. Says whether
    /// the text belongs to a page.
    fn route_page(&self, pager: &Pager, text: &str) -> bool {
        let is_colon = text.trim_start().starts_with(':');
        match resolve(text) {
            Route::Prefixes => {
                pager.show_typed("prefixes");
                true
            }
            Route::Deck(page) => {
                if page == "wifi" && pager.page().as_deref() != Some("wifi") {
                    self.network.trigger_scan();
                }
                pager.show_typed(page);
                true
            }
            // Intermediate `:` typing (":w", ":wi", ":glass") stays on
            // SpatialPage (showing the prefix sheet if no page is open
            // yet) instead of flapping into Search on every character.
            Route::Unknown | Route::Pane(_) | Route::Settings if is_colon => {
                if pager.page().is_none() {
                    pager.show_typed("prefixes");
                }
                true
            }
            Route::Query(_) => {
                if pager.page().is_some() {
                    pager.clear_page();
                }
                false
            }
            _ => false,
        }
    }

    /// Give the results to each card the query may be for: the one its prefix
    /// or its look names, and the one that is open.
    fn feed_cards(&self, snap: &SearchSnapshot, signals: &QuerySignals) {
        let cards = &self.cards;
        let text = snap.query.trim_start();
        let is_calc_prefix = text.starts_with('=');
        let is_quake_prefix = text.starts_with('>');

        if is_quake_prefix || cards.phase_ctrl.phase() == Phase::QuakeCurtain {
            cards.quake.update(snap);
        }
        if is_calc_prefix
            || signals.natural_calc
            || signals.calc_like
            || cards.phase_ctrl.phase() == Phase::Monolith
        {
            cards.monolith.update(snap);
        }
        if !is_quake_prefix && !is_calc_prefix {
            cards.search_sheet.update(snap);
            if signals.clear_setting || cards.phase_ctrl.phase() == Phase::GradingRail {
                cards
                    .grading
                    .update(snap, self.geometry.get().grading_max_pods);
            }
        }
    }
}
