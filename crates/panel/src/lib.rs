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
mod cinemascope;
mod geometry;
mod grading;
mod keys;
mod monolith;
mod pages;
mod phase;
mod quake;
mod search_sheet;
mod sections;
#[cfg(test)]
mod tests;
mod veil;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;

use cinemascope::CinemaScope;
use geometry::StageGeometry;
use grading::GradingRail;
use monolith::Monolith;
use phase::{Phase, PhaseController, QuerySignals};
use posture_launcher::route::Route;
use posture_launcher::{LauncherView, Ran, SearchSnapshot, WINDOW_PROVIDER};
use posture_notifyd::store::NotificationStore;
use posture_settings::Open;
use posture_ui::anim;
use posture_ui::shell::Surface;
use posture_ui::ui::{self, Pose, SpatialStage};
use posture_widgets::backup::BackupSection;
use posture_widgets::{
    audio::AudioSection, bluetooth::BluetoothSection, brightness::BrightnessSection,
    clipboard::ClipboardSection, display::DisplaySection, media::MediaSection,
    network::NetworkSection, notifications::NotificationsSection, power, power::PowerSection,
    tiles, users::UserSection,
};
use quake::QuakeCurtain;
use search_sheet::{QuickHost, SearchSheet};
use veil::StageVeil;

pub use pages::settings_route;

use actions::{deck_actions, is_armed, run_deck_action};
use keys::{first_focusable, install_keys};
use pages::{
    Door, PAGER, PAGES, Pager, ROUTED, build_page, build_prefix_list, open_setting, resolve,
    settings_open,
};
use sections::{Sections, SwitchEntry, state_line_str};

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
    /// Multi-card fullscreen layer surface (`Surface::builder().multi_card()`).
    surface: Surface,
    sections: Rc<Sections>,
    launcher: Rc<LauncherView>,
    on_settings: OnSettings,
    opened: Rc<Cell<Option<std::time::Instant>>>,
    pager: Rc<Pager>,
    phase_ctrl: PhaseController,
    search_sheet: SearchSheet,
    cinemascope: CinemaScope,
    grading: GradingRail,
    monolith: Monolith,
    quake: QuakeCurtain,
    veil: StageVeil,
    apply_phase: Rc<dyn Fn(Phase, bool)>,
}

/// How far a page's content settles from on sub-sheet switches.
const PAGE_SETTLE: f64 = 8.0;

/// Rest viewfinder placeholder.
const FIELD_PLACEHOLDER: &str = "Search apps, windows, settings, =calc, >run, :page";

impl Panel {
    pub fn new(
        surface: Surface,
        store: Rc<RefCell<NotificationStore>>,
        services: &HelmServices,
        on_settings: OnSettings,
    ) -> Self {
        let audio_service = services.audio.clone();
        let window = surface.window().clone();

        // ── SpatialStage mounted on surface.root() ───────────────────────────
        let backdrop = surface.root().clone();
        backdrop.set_hexpand(true);
        backdrop.set_vexpand(true);

        let stage = SpatialStage::new();
        backdrop.append(&stage);

        // ── Build sections (for SpatialPage sub-sheets & quick actions) ──────
        let audio = AudioSection::new(audio_service);
        let brightness = BrightnessSection::new();
        let network = NetworkSection::new();
        let bluetooth = BluetoothSection::new(services.bluetooth.clone());
        let display = DisplaySection::new();
        let media = MediaSection::new(services.mpris.clone());
        let notifications = NotificationsSection::new(store.clone());
        let clipboard = ClipboardSection::new();
        let power = PowerSection::new();
        let users = UserSection::new();
        let backup = BackupSection::new(&services.backup);

        audio.expand_for_page();
        network.expand_for_page();
        bluetooth.expand_for_page();
        display.expand_for_page();
        clipboard.expand_for_page();
        power.expand_for_page();
        notifications.expand_for_page();

        // Track live quick-switch states for Triptych search actions.
        let wifi_sw = SwitchEntry::new(tiles::wifi_spec());
        {
            let sw = Rc::downgrade(&wifi_sw);
            network.connect_tile_status(move |text, on| {
                if let Some(sw) = sw.upgrade() {
                    if let Some(on) = on {
                        sw.active.set(on);
                    }
                    *sw.status.borrow_mut() = text.to_string();
                }
            });
        }
        let bt_sw = SwitchEntry::new(tiles::bluetooth_spec());
        {
            let sw = Rc::downgrade(&bt_sw);
            bluetooth.connect_tile_status(move |text, on| {
                if let Some(sw) = sw.upgrade() {
                    if let Some(on) = on {
                        sw.active.set(on);
                    }
                    *sw.status.borrow_mut() = text.to_string();
                }
            });
        }
        let mut switches = vec![wifi_sw, bt_sw];
        switches.extend(tiles::deck_specs().into_iter().map(SwitchEntry::new));

        // ── LauncherView (headless search engine + SearchEntry) ──────────────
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

        let field = launcher.entry().clone();
        field.set_placeholder_text(Some(FIELD_PLACEHOLDER));

        // ── #viewfinder floating glass pill + Settings Cog ───────────────────
        let viewfinder = ui::viewfinder(&field);
        {
            let on_settings = on_settings.clone();
            viewfinder.cog.connect_clicked(move |_| {
                on_settings(Open::Last);
            });
        }

        // ── SpatialPage glass slab (hosts deck_stack sub-sheets) ─────────────
        let deck_stack = gtk4::Stack::new();
        deck_stack.set_transition_type(gtk4::StackTransitionType::None);
        // `page_slab` receives an explicit Pose from `SpatialStage`; keeping
        // `deck_stack` non-homogeneous avoids measuring all 9 page trees on
        // every layout pass.
        deck_stack.set_hhomogeneous(false);
        deck_stack.set_vhomogeneous(false);
        deck_stack.add_css_class("helm-deck-stack");

        // Placeholder empty child when not showing a page.
        let empty_page = ui::vbox(0);
        deck_stack.add_named(&empty_page, Some("launcher"));

        let phase_ctrl = PhaseController::new();
        let veil = StageVeil::new(&window);
        {
            let veil = veil.clone();
            posture_ui::theme::watch_reloads(&stage, move |_| {
                veil.refresh_theme();
            });
        }

        let pager = Rc::new(Pager {
            stack: deck_stack.clone(),
            entry: field.clone(),
            phase_ctrl: phase_ctrl.clone(),
            door: Cell::new(Door::Typed),
            quiet: Cell::new(false),
            marked: RefCell::default(),
            defaults: RefCell::default(),
            backs: RefCell::default(),
        });
        PAGER.with(|p| *p.borrow_mut() = Rc::downgrade(&pager));

        let return_to_rest = {
            let pager = Rc::downgrade(&pager);
            Rc::new(move || {
                if let Some(pager) = pager.upgrade() {
                    pager.back();
                }
            })
        };

        let power_container = ui::vbox(4);
        power_container.append(&power::build_session_enders());
        power_container.append(power.widget());
        power_container.append(users.widget());
        power_container.append(backup.widget());
        let prefix_list = build_prefix_list();

        for page in PAGES {
            let content: gtk4::Widget = match page.name {
                "wifi" => network.widget().clone().upcast(),
                "bluetooth" => bluetooth.widget().clone().upcast(),
                "displays" => display.widget().clone().upcast(),
                "audio" => audio.widget().clone().upcast(),
                "clipboard" => clipboard.widget().clone().upcast(),
                "notifications" => notifications.widget().clone().upcast(),
                "power" => power_container.clone().upcast(),
                "media" => media.widget().clone().upcast(),
                _ => prefix_list.clone().upcast(),
            };
            let ret = return_to_rest.clone();
            let (sheet, back) = build_page(page.title, &content, move || ret());
            pager.backs.borrow_mut().push((page.name, back));
            deck_stack.add_named(&sheet, Some(page.name));
        }

        let settle = anim::SlideBin::new();
        settle.set_child(&deck_stack);
        settle.set_overflow(gtk4::Overflow::Hidden);
        settle.set_vexpand(true);

        let opened: Rc<Cell<Option<std::time::Instant>>> = Rc::default();
        {
            let settle_w = settle.downgrade();
            let opened = opened.clone();
            let was = Rc::new(RefCell::new(Some("launcher".to_string())));
            deck_stack.connect_visible_child_name_notify(move |stack| {
                let Some(settle) = settle_w.upgrade() else {
                    return;
                };
                let now = stack.visible_child_name().map(|n| n.to_string());
                let before = was.replace(now.clone());
                if before == now {
                    return;
                }
                let entering = opened.get().is_some_and(|t| {
                    t.elapsed().as_secs_f64() * 1000.0 < anim::ms(posture_tokens::motion::ENTER)
                });
                // When arriving from Rest ("launcher"), SpatialStage already
                // glides the page slab upward; only run the inner settle when
                // switching between two live pages.
                if entering
                    || before.as_deref() == Some("launcher")
                    || now.as_deref() == Some("launcher")
                {
                    settle.jump_to(0.0);
                    return;
                }
                settle.jump_to(PAGE_SETTLE);
                settle.slide_to_with(0.0, posture_tokens::motion::ENTER, anim::decelerate);
            });
        }

        let page_slab = ui::vbox(0);
        ui::card::adopt(&page_slab, ui::Card::Floating);
        page_slab.add_css_class("helm-card");
        page_slab.set_overflow(gtk4::Overflow::Hidden);
        page_slab.append(&settle);
        page_slab.set_visible(false);

        // ── Sections bundle (shared by SpatialPage, SearchSheet quick switches & actions) ──
        let sections = Rc::new(Sections {
            audio,
            brightness,
            network: network.clone(),
            bluetooth,
            display,
            media,
            notifications,
            clipboard,
            power,
            users,
            backup,
            switches,
            store: store.clone(),
            armed: Cell::new(None),
        });

        // ── SearchSheet, CinemaScope, GradingRail, Monolith, QuakeCurtain ────
        let grading = GradingRail::new(&stage, on_settings.clone());
        let monolith = Monolith::new(&stage, &field);

        let initial_geom = StageGeometry::compute(1440.0, 900.0);
        let last_geom = Rc::new(Cell::new(initial_geom));

        let on_zoom_hide: Rc<dyn Fn()> = {
            let surface = surface.clone();
            let phase_ctrl = phase_ctrl.clone();
            let veil = veil.clone();
            Rc::new(move || {
                phase_ctrl.cancel_pending();
                veil.fade_out();
                surface.hide();
            })
        };
        let on_quake_hide: Rc<dyn Fn()> = {
            let surface = surface.clone();
            let phase_ctrl = phase_ctrl.clone();
            let veil = veil.clone();
            Rc::new(move || {
                phase_ctrl.cancel_pending();
                veil.fade_out();
                surface.hide();
            })
        };
        let quake = QuakeCurtain::new(&stage, &field, viewfinder.clone(), on_quake_hide);
        let cinemascope = CinemaScope::new(
            &launcher,
            &stage,
            &viewfinder.root,
            phase_ctrl.clone(),
            initial_geom,
            on_zoom_hide,
        );

        let hide_for_inhibitor: Rc<dyn Fn()> = {
            let surface = surface.clone();
            let veil = veil.clone();
            let phase_ctrl = phase_ctrl.clone();
            let cinemascope = cinemascope.clone();
            let grading = grading.clone();
            let monolith = monolith.clone();
            let quake = quake.clone();
            Rc::new(move || {
                phase_ctrl.cancel_pending();
                cinemascope.stop_capture();
                grading.commit_and_exit();
                monolith.reset();
                quake.cancel_stream();
                veil.fade_out();
                surface.hide();
            })
        };

        let quick_host = QuickHost {
            switch_state: {
                let sec = Rc::downgrade(&sections);
                Rc::new(move |id: &str| {
                    let s = sec.upgrade()?;
                    if id == "dnd" {
                        let (on, text) = tiles::dnd_view(&s.store.borrow());
                        return Some((on, "󰂛", state_line_str(on, &text)));
                    }
                    let label = id.strip_prefix("tile:")?;
                    let sw = s.switches.iter().find(|sw| sw.spec.label == label)?;
                    let on = sw.active.get();
                    Some((on, sw.spec.icon, state_line_str(on, &sw.status.borrow())))
                })
            },
            toggle_switch: {
                let sec = Rc::downgrade(&sections);
                Rc::new(move |id: &str| {
                    let s = sec.upgrade()?;
                    if id == "dnd" {
                        let mut st = s.store.borrow_mut();
                        let next = !st.is_dnd();
                        st.set_dnd(next);
                        let (on, text) = tiles::dnd_view(&st);
                        return Some((on, state_line_str(on, &text)));
                    }
                    let label = id.strip_prefix("tile:")?;
                    let sw = s.switches.iter().find(|sw| sw.spec.label == label)?;
                    sw.toggle();
                    let on = sw.active.get();
                    let sub = state_line_str(on, &sw.status.borrow());
                    Some((on, sub))
                })
            },
            arm_inhibitor: {
                let sec = Rc::downgrade(&sections);
                let hide = hide_for_inhibitor.clone();
                Rc::new(move |label: &str, minutes: Option<u32>| {
                    let which = posture_system::inhibit::Inhibitor::ALL
                        .into_iter()
                        .find(|w| w.label() == label);
                    if let Some(which) = which {
                        if let Some(s) = sec.upgrade()
                            && let Some(sw) = s.switches.iter().find(|sw| sw.spec.label == label)
                        {
                            sw.active.set(true);
                        }
                        posture_base_core::spawn::spawn_work(
                            move || which.arm_for(true, minutes),
                            |_| {},
                        );
                    }
                    hide();
                })
            },
            is_armed: {
                let sec = Rc::downgrade(&sections);
                Rc::new(move |id: &str| sec.upgrade().is_some_and(|s| is_armed(&s, id)))
            },
            on_settings: on_settings.clone(),
        };
        let search_sheet = SearchSheet::new(&launcher, quick_host);

        // Track `#viewfinder` explicitly so backdrop-click ignores it even when
        // docked (non-`.ui-card`) inside `QuakeCurtain`.
        surface.track_card(&viewfinder.root);

        // ── Mount all children on SpatialStage ────────
        // Mount `quake` before `#viewfinder` so the docked viewfinder paints
        // above the curtain's reserved top band and receives pointer input.
        quake.mount(&stage, initial_geom);
        stage.add(&viewfinder.root, initial_geom.viewfinder_rest);
        stage.add(search_sheet.widget(), initial_geom.search_pose());
        stage.add(&page_slab, initial_geom.page_slab);
        cinemascope.mount(&stage);
        grading.mount(&stage);
        monolith.mount(&stage, initial_geom);

        search_sheet.set_visible(false, initial_geom);

        // Multi-card surface fades the whole stage through Reveal.
        surface.set_content(&stage);

        // ── Shared phase layout driver ───────────────────────────────────────
        let apply_phase: Rc<dyn Fn(Phase, bool)> = {
            let stage_w = stage.downgrade();
            let vf_root_w = viewfinder.root.downgrade();
            let vf = viewfinder.clone();
            let search_sheet = search_sheet.clone();
            let cinemascope = cinemascope.clone();
            let grading = grading.clone();
            let monolith = monolith.clone();
            let quake = quake.clone();
            let page_slab_w = page_slab.downgrade();
            let pager_w = Rc::downgrade(&pager);
            let veil = veil.clone();
            let surface = surface.clone();
            let last_geom = last_geom.clone();
            Rc::new(move |phase: Phase, animate: bool| {
                if cinemascope.is_zooming() {
                    return;
                }
                let (Some(stage), Some(vf_root), Some(page_slab)) = (
                    stage_w.upgrade(),
                    vf_root_w.upgrade(),
                    page_slab_w.upgrade(),
                ) else {
                    return;
                };
                let g = last_geom.get();
                let cur_vf = stage.pose(&vf_root).unwrap_or(g.viewfinder_rest);
                let cur_vf_y = cur_vf.y;
                vf_root.set_visible(true);

                // Viewfinder rest prominence, flush-top QuakeCurtain docking
                // (single `[0, 0, R, R]` glass slab), morphing glyph, and mode chip.
                ui::set_viewfinder_rest(&vf, phase == Phase::Rest);
                ui::set_viewfinder_docked(&vf, phase == Phase::QuakeCurtain);
                if phase != Phase::QuakeCurtain {
                    ui::set_viewfinder_ghost(&vf, None);
                }
                ui::set_viewfinder_glyph(&vf, phase.glyph(), phase != Phase::Rest);
                let page_chip = (phase == Phase::SpatialPage)
                    .then(|| pager_w.upgrade().and_then(|p| p.page_prefix()))
                    .flatten();
                ui::set_viewfinder_chip(&vf, page_chip.or_else(|| phase.chip()));

                // Calm atmospheric depth veil behind glass slabs (zero desktop
                // geometry shift or window scaling in every phase).
                veil.set_phase(phase, surface.is_shown(), animate);

                let move_slab = |w: &gtk4::Box, target: Pose| {
                    if animate {
                        stage.animate_to(w, target);
                    } else {
                        stage.set_pose(w, target);
                    }
                };

                match phase {
                    Phase::Rest => {
                        search_sheet.set_visible(false, g);
                        cinemascope.set_visible(false, g, animate, cur_vf);
                        grading.set_visible(false, g, animate);
                        monolith.set_visible(false, g, animate, cur_vf_y);
                        quake.set_visible(false, g, animate);
                        page_slab.set_visible(false);
                        move_slab(&vf_root, g.viewfinder_rest);
                    }
                    Phase::SpatialPage => {
                        search_sheet.set_visible(false, g);
                        cinemascope.set_visible(false, g, animate, cur_vf);
                        grading.set_visible(false, g, animate);
                        monolith.set_visible(false, g, animate, cur_vf_y);
                        quake.set_visible(false, g, animate);
                        let was_hidden = !page_slab.is_visible();
                        if was_hidden && animate {
                            stage.set_pose(&page_slab, g.enter_from_below(g.page_slab, cur_vf_y));
                        }
                        page_slab.set_visible(true);
                        move_slab(&vf_root, g.viewfinder_page);
                        move_slab(&page_slab, g.page_slab);
                    }
                    Phase::CinemaScope => {
                        search_sheet.set_visible(false, g);
                        grading.set_visible(false, g, animate);
                        monolith.set_visible(false, g, animate, cur_vf_y);
                        quake.set_visible(false, g, animate);
                        page_slab.set_visible(false);
                        move_slab(&vf_root, g.viewfinder_cinema);
                        cinemascope.set_visible(true, g, animate, cur_vf);
                    }
                    Phase::GradingRail => {
                        search_sheet.set_visible(false, g);
                        cinemascope.set_visible(false, g, animate, cur_vf);
                        monolith.set_visible(false, g, animate, cur_vf_y);
                        quake.set_visible(false, g, animate);
                        page_slab.set_visible(false);
                        move_slab(&vf_root, g.viewfinder_grading);
                        grading.set_visible(true, g, animate);
                    }
                    Phase::Monolith => {
                        search_sheet.set_visible(false, g);
                        cinemascope.set_visible(false, g, animate, cur_vf);
                        grading.set_visible(false, g, animate);
                        quake.set_visible(false, g, animate);
                        page_slab.set_visible(false);
                        move_slab(&vf_root, g.viewfinder_monolith);
                        monolith.set_visible(true, g, animate, cur_vf_y);
                    }
                    Phase::QuakeCurtain => {
                        search_sheet.set_visible(false, g);
                        cinemascope.set_visible(false, g, animate, cur_vf);
                        grading.set_visible(false, g, animate);
                        monolith.set_visible(false, g, animate, cur_vf_y);
                        page_slab.set_visible(false);
                        quake.set_visible(true, g, animate);
                        move_slab(&vf_root, g.viewfinder_quake);
                    }
                    Phase::Search => {
                        cinemascope.set_visible(false, g, animate, cur_vf);
                        grading.set_visible(false, g, animate);
                        monolith.set_visible(false, g, animate, cur_vf_y);
                        quake.set_visible(false, g, animate);
                        page_slab.set_visible(false);
                        let was_hidden = !search_sheet.widget().is_visible();
                        let search_target = g.search_pose();
                        if was_hidden && animate {
                            stage.set_pose(
                                search_sheet.widget(),
                                g.enter_from_below(search_target, cur_vf_y),
                            );
                        }
                        search_sheet.set_visible(true, g);
                        move_slab(&vf_root, g.viewfinder_search);
                        move_slab(search_sheet.widget(), search_target);
                    }
                }
            })
        };

        // Fire animated morphs whenever PhaseController commits a new phase.
        {
            let apply = Rc::downgrade(&apply_phase);
            phase_ctrl.set_on_phase(move |phase| {
                if let Some(apply) = apply.upgrade() {
                    apply(phase, true);
                }
            });
        }

        // Responsive stage resize hook: snaps poses before children allocate so
        // the very first frame on any output resolution lands cleanly.
        {
            let last_geom = last_geom.clone();
            let phase_ctrl = phase_ctrl.clone();
            let apply = Rc::downgrade(&apply_phase);
            stage.connect_resize(move |w, h| {
                last_geom.set(StageGeometry::compute(f64::from(w), f64::from(h)));
                if let Some(apply) = apply.upgrade() {
                    apply(phase_ctrl.phase(), false);
                }
            });
        }

        // ── Shared dismiss path ──────────────────────────────────────────────
        let hide_menu: Rc<dyn Fn()> = {
            let surface = surface.clone();
            let veil = veil.clone();
            let phase_ctrl = phase_ctrl.clone();
            let search_sheet = search_sheet.clone();
            let cinemascope = cinemascope.clone();
            let grading = grading.clone();
            let monolith = monolith.clone();
            let quake = quake.clone();
            Rc::new(move || {
                phase_ctrl.cancel_pending();
                search_sheet.stop_capture();
                search_sheet.commit_preview();
                cinemascope.stop_capture();
                grading.commit_and_exit();
                monolith.reset();
                quake.cancel_stream();
                veil.fade_out();
                surface.hide();
            })
        };
        sections.notifications.set_on_activate(hide_menu.clone());

        // Window lifecycle: network watch + veil sync on map + cleanup on unmap.
        {
            let n = network.clone();
            let surface = surface.clone();
            let veil = veil.clone();
            let phase_ctrl = phase_ctrl.clone();
            window.connect_map(move |_| {
                n.set_helm_shown(true);
                if surface.is_shown() {
                    veil.set_monitor(surface.monitor().as_ref());
                    veil.set_phase(phase_ctrl.phase(), true, true);
                }
            });
        }
        {
            let n = network.clone();
            let veil = veil.clone();
            let phase_ctrl = phase_ctrl.clone();
            let search_sheet = search_sheet.clone();
            let cinemascope = cinemascope.clone();
            let grading = grading.clone();
            let monolith = monolith.clone();
            let quake = quake.clone();
            window.connect_unmap(move |_| {
                n.set_helm_shown(false);
                phase_ctrl.cancel_pending();
                search_sheet.stop_capture();
                search_sheet.commit_preview();
                search_sheet.set_alt_hints(false);
                cinemascope.stop_capture();
                cinemascope.set_alt_hints(false);
                grading.commit_and_exit();
                grading.set_alt_hints(false);
                monolith.reset();
                quake.cancel_stream();
                quake.set_alt_hints(false);
                veil.hide_now();
            });
        }

        // ── Wire LauncherView snapshots -> SearchSheet + CinemaScope + Grading + Monolith + Quake ──
        {
            let surface = surface.clone();
            let search_sheet = search_sheet.clone();
            let cinemascope = cinemascope.clone();
            let grading = grading.clone();
            let monolith = monolith.clone();
            let quake = quake.clone();
            let phase_ctrl = phase_ctrl.clone();
            let pager_w = Rc::downgrade(&pager);
            let network = network.clone();
            let last_geom = last_geom.clone();
            launcher.set_on_results(move |snap: &SearchSnapshot| {
                if !surface.is_shown() {
                    return;
                }
                let Some(pager) = pager_w.upgrade() else {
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
                let route = resolve(text);
                let is_colon = text.trim_start().starts_with(':');
                let routes_page = match route {
                    Route::Prefixes => {
                        pager.show_typed("prefixes");
                        true
                    }
                    Route::Deck(page) => {
                        if page == "wifi" && pager.page().as_deref() != Some("wifi") {
                            network.trigger_scan();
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
                };

                // When inside CinemaScope on a non-prefix non-empty query,
                // narrow the window deck live unless the user replaced the
                // base query completely (in which case return to Search).
                if phase_ctrl.phase() == Phase::CinemaScope
                    && !routes_page
                    && !text.trim().is_empty()
                    && phase::PhaseMachine::explicit_prefix(text, false).is_none()
                {
                    if cinemascope.on_query(text) {
                        return;
                    }
                    cinemascope.stop_capture();
                    phase_ctrl.force(Phase::Search);
                }

                let clear_setting = grading::has_clear_control(snap);
                let any_setting = grading::has_any_control(snap);
                let natural_calc = posture_launcher::looks_like_arithmetic(text);
                let calc_like = phase::looks_calc_like(text);
                let trimmed_start = text.trim_start();
                let is_calc_prefix = trimmed_start.starts_with('=');
                let is_quake_prefix = trimmed_start.starts_with('>');

                if !routes_page && !text.trim().is_empty() {
                    if is_quake_prefix || phase_ctrl.phase() == Phase::QuakeCurtain {
                        quake.update(snap);
                    }
                    if is_calc_prefix
                        || natural_calc
                        || calc_like
                        || phase_ctrl.phase() == Phase::Monolith
                    {
                        monolith.update(snap);
                    }
                    if !is_quake_prefix && !is_calc_prefix {
                        search_sheet.update(snap);
                        if clear_setting || phase_ctrl.phase() == Phase::GradingRail {
                            grading.update(snap, last_geom.get().grading_max_pods);
                        }
                    }
                } else if phase_ctrl.phase() == Phase::QuakeCurtain {
                    quake.cancel_stream();
                }

                let signals = QuerySignals {
                    clear_setting,
                    any_setting,
                    natural_calc,
                    calc_like,
                    routes_page,
                    has_app_match: snap.results.iter().any(|r| {
                        r.provider == "desktopapplications" || r.provider == WINDOW_PROVIDER
                    }),
                };
                phase_ctrl.on_query(text, signals);
            });
        }

        // ── Settings prefixes & rows ─────────────────────────────────────────
        {
            let on_settings = on_settings.clone();
            sections
                .display
                .set_on_arrange(move || on_settings(Open::Pane("displays")));
        }
        {
            let on_settings = on_settings.clone();
            let entry = launcher.entry().clone();
            launcher.set_on_setting(move |id| open_setting(&on_settings, &entry, id));
        }
        {
            let hide = hide_menu.clone();
            launcher.set_on_activate(move || hide());
        }

        // ── Backdrop click outside all glass slabs → dismiss ─────────────────
        {
            let hide = hide_menu.clone();
            surface.connect_backdrop_click(move || hide());
        }

        // ── Keys (Capture on SearchEntry, Bubble on Window) ──────────────────
        install_keys(
            &window,
            &launcher,
            &pager,
            &phase_ctrl,
            &search_sheet,
            &cinemascope,
            &grading,
            &monolith,
            &quake,
            &sections,
            &on_settings,
            hide_menu,
        );

        // ── Each page's default control ──────────────────────────────────────
        {
            let s = Rc::downgrade(&sections);
            let prefix_list = prefix_list.clone();
            *pager.defaults.borrow_mut() = Some(Rc::new(move |page: &str| {
                let s = s.upgrade()?;
                match page {
                    "wifi" => s.network.first_network(),
                    "bluetooth" => s.bluetooth.first_device(),
                    "clipboard" => s.clipboard.first_entry(),
                    "media" => s.media.play_pause(),
                    "power" => s.power.mode_choice().map(|w| (w, None)),
                    "prefixes" => first_focusable(prefix_list.upcast_ref()).map(|w| (w, None)),
                    "displays" => {
                        first_focusable(s.display.widget().upcast_ref()).map(|w| (w, None))
                    }
                    "audio" => first_focusable(s.audio.widget().upcast_ref()).map(|w| (w, None)),
                    "notifications" => {
                        first_focusable(s.notifications.widget().upcast_ref()).map(|w| (w, None))
                    }
                    _ => None,
                }
            }));
        }

        // ── Quick controls & session actions offered in SearchSheet ──────────
        {
            let list = {
                let weak = Rc::downgrade(&sections);
                let entry = launcher.entry().downgrade();
                move || {
                    let query = entry
                        .upgrade()
                        .map(|e| e.text().to_string())
                        .unwrap_or_default();
                    weak.upgrade()
                        .map(|s| deck_actions(&s, &query))
                        .unwrap_or_default()
                }
            };
            let run = {
                let weak = Rc::downgrade(&sections);
                let launcher = Rc::downgrade(&launcher);
                let window = window.clone();
                let store = store.clone();
                move |id: &str| match (weak.upgrade(), launcher.upgrade()) {
                    (Some(s), Some(l)) => run_deck_action(&s, &window, &store, &l, id),
                    _ => Ran::Hide,
                }
            };
            launcher.set_actions(list, run);
        }

        Self {
            surface,
            sections,
            launcher,
            on_settings,
            opened,
            pager,
            phase_ctrl,
            search_sheet,
            cinemascope,
            grading,
            monolith,
            quake,
            veil,
            apply_phase,
        }
    }

    pub fn window(&self) -> &gtk4::Window {
        self.surface.window()
    }

    /// Run `f` once the next hide has finished (`Surface::connect_hidden`).
    pub fn connect_hidden(&self, f: impl Fn() + 'static) {
        self.surface.connect_hidden(f);
    }

    pub fn toggle(&self) {
        log::debug!(
            "helm: toggle (shown {}, visible {})",
            self.surface.is_shown(),
            self.surface.window().is_visible()
        );
        if self.surface.is_shown() && self.surface.window().is_visible() {
            self.hide();
        } else {
            self.opened.set(Some(std::time::Instant::now()));
            self.pager.clear_page();
            self.phase_ctrl.reset();
            self.search_sheet.reset();
            self.cinemascope.reset();
            self.grading.reset();
            self.monolith.reset();
            self.quake.reset();
            self.pager.quiet.set(true);
            self.launcher.reset();
            self.pager.quiet.set(false);
            (self.apply_phase)(Phase::Rest, false);
            self.surface.show_on_focused_output();
            self.veil.set_monitor(self.surface.monitor().as_ref());
            // The idle pill is veiled too: fade it in with the pill's reveal.
            self.veil.set_phase(Phase::Rest, true, true);
            self.launcher.focus_entry();

            // Harness hooks for dev/render.sh visual verification.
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
                    let search_sheet = self.search_sheet.clone();
                    let cinemascope = self.cinemascope.clone();
                    let grading = self.grading.clone();
                    let monolith = self.monolith.clone();
                    let quake = self.quake.clone();
                    let phase_ctrl = self.phase_ctrl.clone();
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
        self.surface.is_shown() && self.surface.window().is_visible()
    }

    pub fn hide(&self) {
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
        if self.is_shown() {
            self.surface.hide();
        }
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
        self.phase_ctrl.cancel_pending();
        self.search_sheet.stop_capture();
        self.search_sheet.commit_preview();
        self.cinemascope.stop_capture();
        self.grading.commit_and_exit();
        self.monolith.reset();
        self.quake.cancel_stream();
        self.veil.hide_now();
        self.surface.teardown();
    }
}
