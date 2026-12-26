//! Pilot's Helm — Aperture Phase V3 (Spatial Director).
//!
//! Full-output multi-slab Liquid Glass surface (`SpatialStage`) that opens as a
//! pure floating `#viewfinder` rest pill (`24vh`) + Settings cog and
//! polymorphically morphs into task-optimal glass stages:
//! - `Phase::Rest`: centered `24vh` `#viewfinder` pill over the same calm
//!   `StageVeil` as `Search`, so the idle pill has focus without a ring.
//! - `Phase::Search`: `9vh` viewfinder + single centered `680 px` floating
//!   Liquid Glass slab (unified relevance-ranked list, inline toggles & compact
//!   segmented controls, recessed Docked Context Tray, and quiet footer) over a
//!   calm `Layer::Top` atmospheric backdrop veil (`StageVeil`) while keeping
//!   desktop windows geometrically still (`1 1 0 0`).
//! - `Phase::CinemaScope`: panoramic 16:9 live window deck entered explicitly
//!   via `Tab`, deepening `StageVeil` to frame the live cards while keeping the
//!   desktop at `1 1 0 0` so 1:1 Spatial Zoom lands pixel-exact on `Enter`.
//! - `Phase::SpatialPage`: top-docked viewfinder + centered glass page slab for
//!   `:wifi`, `:audio`, `:bt`, `:disp`, `:clip`, `:notif`, `:power`, `:media`.
//! - Two-Tier Anchor Latch (`PhaseController`): `0 ms` explicit prefixes
//!   (`=`, `>`, `:`), `160 ms` natural-language dwell with sticky reverse
//!   hysteresis into `GradingRail` (visual controls only) or `Monolith`.

mod actions;
mod cards;
mod cinemascope;
mod dismiss;
mod geometry;
mod grading;
mod keys;
mod monolith;
mod pages;
mod phase;
mod quake;
mod results;
mod search_sheet;
mod sections;
#[cfg(test)]
mod tests;
mod veil;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;

use cards::{Cards, Layout};
use cinemascope::CinemaScope;
use geometry::StageGeometry;
use grading::GradingRail;
use monolith::Monolith;
use phase::{Phase, PhaseController};
use posture_launcher::LauncherView;
use posture_launcher::route::Route;
use posture_notifyd::store::NotificationStore;
use posture_settings::Open;
use posture_ui::anim;
use posture_ui::shell::Surface;
use posture_ui::ui::{self, SpatialStage};
use quake::QuakeCurtain;
use results::Results;
use search_sheet::SearchSheet;
use veil::StageVeil;

pub use pages::settings_route;

use actions::quick_host;
use keys::install_keys;
use pages::{Deck, Door, PAGES, Pager, ROUTED, build_deck, open_setting, resolve, settings_open};
use sections::Sections;

/// Opens settings' own surface; the app hides the Helm first.
pub type OnSettings = Rc<dyn Fn(Open)>;

/// The services the Helm reads, started once by the app and handed to each
/// Helm it builds.
#[derive(Clone)]
pub struct HelmServices {
    pub audio: Rc<posture_audio::AudioService>,
    pub bluetooth: Rc<posture_devices::bluetooth::BluetoothService>,
    pub mpris: Rc<posture_system::mpris::MprisService>,
    pub backup: Rc<posture_system::backup::BackupStatusService>,
}

impl HelmServices {
    pub fn start(audio: Rc<posture_audio::AudioService>) -> Self {
        HelmServices {
            audio,
            bluetooth: posture_devices::bluetooth::BluetoothService::start(),
            mpris: posture_system::mpris::MprisService::start(),
            backup: posture_system::backup::BackupStatusService::start(),
        }
    }
}

// ── Panel (Aperture Phase V3 Spatial Director) ────────────────────────────────

pub struct Panel {
    cards: Cards,
    sections: Rc<Sections>,
    launcher: Rc<LauncherView>,
    on_settings: OnSettings,
    opened: Rc<Cell<Option<std::time::Instant>>>,
    pager: Rc<Pager>,
    layout: Rc<Layout>,
}

/// Rest viewfinder placeholder.
const FIELD_PLACEHOLDER: &str = "Search apps, windows, settings, =calc, >run, :page";

/// The search engine and its field, which know the pages to offer.
fn build_launcher() -> Rc<LauncherView> {
    let launcher = Rc::new(LauncherView::new());
    launcher.set_pages(
        PAGES[..ROUTED]
            .iter()
            .map(|p| posture_launcher::Page::new(p.title, p.prefixes))
            .chain(
                posture_settings::prefixes()
                    .map(|(prefixes, title)| posture_launcher::Page::new(&title, prefixes)),
            )
            .collect(),
    );
    launcher
        .entry()
        .set_placeholder_text(Some(FIELD_PLACEHOLDER));
    launcher
}

impl Panel {
    pub fn new(
        surface: Surface,
        store: Rc<RefCell<NotificationStore>>,
        services: &HelmServices,
        on_settings: OnSettings,
    ) -> Self {
        let backdrop = surface.root();
        backdrop.set_hexpand(true);
        backdrop.set_vexpand(true);
        let stage = SpatialStage::new();
        backdrop.append(&stage);

        let sections = Sections::start(services, &store);
        let launcher = build_launcher();
        let field = launcher.entry().clone();
        let viewfinder = ui::viewfinder(&field);
        {
            let on_settings = on_settings.clone();
            viewfinder.cog.connect_clicked(move |_| {
                on_settings(Open::Last);
            });
        }

        let phase_ctrl = PhaseController::new();
        let veil = StageVeil::new(surface.window());
        {
            let veil = veil.clone();
            posture_ui::theme::watch_reloads(&stage, move |_| {
                veil.refresh_theme();
            });
        }

        let opened: Rc<Cell<Option<std::time::Instant>>> = Rc::default();
        let Deck { pager, slab } = build_deck(&sections, &field, &phase_ctrl, &opened);

        let initial_geom = StageGeometry::compute(1440.0, 900.0);
        let geometry = Rc::new(Cell::new(initial_geom));
        let grading = GradingRail::new(&stage, on_settings.clone());
        let monolith = Monolith::new(&stage, &field);
        let leave = dismiss::leave(&surface, &phase_ctrl, &veil);
        let quake = QuakeCurtain::new(&stage, &field, viewfinder.clone(), leave.clone());
        let cinemascope = CinemaScope::new(
            &launcher,
            &stage,
            &viewfinder.root,
            phase_ctrl.clone(),
            initial_geom,
            leave,
        );
        let leave_from_search = dismiss::leave_from_search(
            &surface,
            &phase_ctrl,
            &veil,
            &cinemascope,
            &grading,
            &monolith,
            &quake,
        );
        let quick_host = quick_host(&sections, leave_from_search, on_settings.clone());
        let cards = Cards {
            surface,
            phase_ctrl,
            search_sheet: SearchSheet::new(&launcher, quick_host),
            cinemascope,
            grading,
            monolith,
            quake,
            veil,
        };

        // Track `#viewfinder` explicitly so backdrop-click ignores it even when
        // docked (non-`.ui-card`) inside `QuakeCurtain`.
        cards.surface.track_card(&viewfinder.root);
        // Mount `quake` before `#viewfinder` so the docked viewfinder paints
        // above the curtain's reserved top band and receives pointer input.
        cards.quake.mount(&stage, initial_geom);
        stage.add(&viewfinder.root, initial_geom.viewfinder_rest);
        stage.add(cards.search_sheet.widget(), initial_geom.search_pose());
        stage.add(&slab, initial_geom.page_slab);
        cards.cinemascope.mount(&stage);
        cards.grading.mount(&stage);
        cards.monolith.mount(&stage, initial_geom);
        cards.search_sheet.set_visible(false, initial_geom);
        // Multi-card surface fades the whole stage through Reveal.
        cards.surface.set_content(&stage);

        let layout = Rc::new(Layout {
            cards: cards.clone(),
            stage: stage.downgrade(),
            viewfinder,
            page_slab: slab.downgrade(),
            pager: Rc::downgrade(&pager),
            geometry: geometry.clone(),
        });
        layout.follow(&stage);

        let dismiss: Rc<dyn Fn()> = {
            let cards = cards.clone();
            Rc::new(move || cards.dismiss())
        };
        sections.notifications.set_on_activate(dismiss.clone());
        cards.follow_window(&sections.network);
        Results {
            cards: cards.clone(),
            pager: Rc::downgrade(&pager),
            network: sections.network.clone(),
            geometry,
        }
        .follow(&launcher);

        {
            let on_settings = on_settings.clone();
            sections
                .display
                .set_on_arrange(move || on_settings(Open::Pane("displays")));
        }
        {
            let on_settings = on_settings.clone();
            let entry = field.clone();
            launcher.set_on_setting(move |id| open_setting(&on_settings, &entry, id));
        }
        {
            let dismiss = dismiss.clone();
            launcher.set_on_activate(move || dismiss());
        }
        {
            let dismiss = dismiss.clone();
            cards.surface.connect_backdrop_click(move || dismiss());
        }
        // Keys: capture on the field, bubble on the window.
        install_keys(
            cards.surface.window(),
            &launcher,
            &pager,
            &cards.phase_ctrl,
            &cards.search_sheet,
            &cards.cinemascope,
            &cards.grading,
            &cards.monolith,
            &cards.quake,
            &sections,
            &on_settings,
            dismiss,
        );
        actions::offer(&launcher, &sections, cards.surface.window(), &store);

        Self {
            cards,
            sections,
            launcher,
            on_settings,
            opened,
            pager,
            layout,
        }
    }

    pub fn window(&self) -> &gtk4::Window {
        self.cards.surface.window()
    }

    /// Run `f` once the next hide has finished (`Surface::connect_hidden`).
    pub fn connect_hidden(&self, f: impl Fn() + 'static) {
        self.cards.surface.connect_hidden(f);
    }

    pub fn toggle(&self) {
        log::debug!(
            "helm: toggle (shown {}, visible {})",
            self.cards.surface.is_shown(),
            self.cards.surface.window().is_visible()
        );
        if self.cards.surface.is_shown() && self.cards.surface.window().is_visible() {
            self.hide();
        } else {
            self.opened.set(Some(std::time::Instant::now()));
            self.pager.clear_page();
            self.cards.phase_ctrl.reset();
            self.cards.search_sheet.reset();
            self.cards.cinemascope.reset();
            self.cards.grading.reset();
            self.cards.monolith.reset();
            self.cards.quake.reset();
            self.pager.quiet.set(true);
            self.launcher.reset();
            self.pager.quiet.set(false);
            self.layout.apply(Phase::Rest, false);
            self.cards.surface.show_on_focused_output();
            self.cards
                .veil
                .set_monitor(self.cards.surface.monitor().as_ref());
            // The idle pill is veiled too: fade it in with the pill's reveal.
            self.cards.veil.set_phase(Phase::Rest, true, true);
            self.launcher.focus_entry();

            self.demo_query();

            // Defer section refreshes until after the enter reveal finishes.
            let sections = Rc::downgrade(&self.sections);
            let pager = Rc::downgrade(&self.pager);
            glib::timeout_add_local_once(
                std::time::Duration::from_millis(
                    (anim::ms(posture_tokens::motion::ENTER) + 60.0) as u64,
                ),
                move || {
                    if let Some(sections) = sections.upgrade() {
                        sections.refresh();
                    }
                    if let Some(pager) = pager.upgrade() {
                        pager.remark();
                    }
                },
            );
        }
    }

    /// Harness hooks for dev/render.sh visual verification.
    fn demo_query(&self) {
        if let Ok(query) = std::env::var("POSTURE_PANEL_QUERY")
            && !query.is_empty()
        {
            let entry = self.launcher.entry().clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                entry.set_text(&query)
            });
            if let Ok(v) = std::env::var("POSTURE_PANEL_ACTIVATE")
                && !v.is_empty()
            {
                let ms = v.parse::<u64>().ok().filter(|ms| *ms > 1).unwrap_or(1800);
                let entry = self.launcher.entry().clone();
                let on_settings = self.on_settings.clone();
                let search_sheet = self.cards.search_sheet.clone();
                let cinemascope = self.cards.cinemascope.clone();
                let grading = self.cards.grading.clone();
                let monolith = self.cards.monolith.clone();
                let quake = self.cards.quake.clone();
                let phase_ctrl = self.cards.phase_ctrl.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
                    if phase_ctrl.phase() == Phase::CinemaScope {
                        cinemascope.activate_active();
                    } else if phase_ctrl.phase() == Phase::GradingRail {
                        grading.activate_active();
                    } else if phase_ctrl.phase() == Phase::Monolith {
                        monolith.copy_active();
                    } else if phase_ctrl.phase() == Phase::QuakeCurtain {
                        quake.run_stream();
                    } else if let Some(open) = settings_open(resolve(entry.text().trim())) {
                        on_settings(open);
                    } else {
                        search_sheet.activate_selected();
                    }
                });
            }
        }
    }

    /// Open on the notification centre (quiet summary card click).
    pub fn show_notifications(&self) {
        if !self.is_shown() {
            self.toggle();
        }
        self.pager.show("notifications", Door::Outside);
    }

    /// Show the Helm on the page `prefix` opens (`:wifi`).
    pub fn open_page(&self, prefix: &str) {
        if !self.is_shown() {
            self.toggle();
        }
        match resolve(prefix) {
            Route::Deck(page) => self.pager.show(page, Door::Outside),
            Route::Prefixes => self.pager.show("prefixes", Door::Outside),
            _ => {
                let entry = self.launcher.entry();
                entry.set_text(prefix);
                entry.set_position(-1);
            }
        }
    }

    pub fn is_shown(&self) -> bool {
        self.cards.surface.is_shown() && self.cards.surface.window().is_visible()
    }

    pub fn hide(&self) {
        self.cards.close(self.is_shown());
    }

    pub fn refresh_audio(&self) {
        self.sections.audio.refresh();
    }

    pub fn refresh_brightness(&self) {
        self.sections.brightness.refresh();
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.cards.teardown();
    }
}
