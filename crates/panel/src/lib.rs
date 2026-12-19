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

mod cinemascope;
mod grading;
mod monolith;
mod phase;
mod quake;
mod search_sheet;
mod veil;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;

use cinemascope::CinemaScope;
use grading::GradingRail;
use monolith::Monolith;
use phase::{Phase, PhaseController, QuerySignals, StageGeometry};
use quake::QuakeCurtain;
use search_sheet::{QuickHost, SearchSheet};
use swaypplet_launcher::route::{self, Route};
use swaypplet_launcher::{LauncherView, Ran, SearchSnapshot, WINDOW_PROVIDER};
use swaypplet_notifyd::store::NotificationStore;
use swaypplet_settings::Open;
use swaypplet_ui::anim;
use swaypplet_ui::shell::Surface;
use swaypplet_ui::ui::{self, Kind, Pose, SpatialStage, Text, Tone};
use swaypplet_widgets::PageDefault;
use swaypplet_widgets::backup::BackupSection;
use swaypplet_widgets::{
    audio::AudioSection, bluetooth::BluetoothSection, brightness::BrightnessSection,
    clipboard::ClipboardSection, display::DisplaySection, media::MediaSection,
    network::NetworkSection, notifications::NotificationsSection, power, power::PowerSection,
    tiles, users::UserSection,
};
use veil::StageVeil;

/// A page of the Helm: its stack name, its title, and the omnibox prefixes that
/// open it as they are typed. The one registry of pages: the router, the
/// launcher's page rows, the prefix list, and the page headers all read it.
#[derive(Debug, Clone, Copy)]
struct PageDef {
    name: &'static str,
    title: &'static str,
    prefixes: &'static [&'static str],
}

const PAGES: &[PageDef] = &[
    PageDef {
        name: "wifi",
        title: "Wi-Fi & network",
        prefixes: &[
            ":wifi",
            ":net",
            ":vpn",
            ":ovpn",
            ":openvpn",
            ":wg",
            ":wireguard",
        ],
    },
    PageDef {
        name: "bluetooth",
        title: "Bluetooth",
        prefixes: &[":bt", ":blue"],
    },
    PageDef {
        name: "displays",
        title: "Displays",
        prefixes: &[":disp", ":screen"],
    },
    PageDef {
        name: "audio",
        title: "Sound",
        prefixes: &[":audio", ":vol", ":sound", ":sink", ":mic"],
    },
    PageDef {
        name: "clipboard",
        title: "Clipboard",
        prefixes: &[":clip", ":cb"],
    },
    PageDef {
        name: "notifications",
        title: "Notifications",
        prefixes: &[":notif", ":quiet", ":dnd"],
    },
    PageDef {
        name: "power",
        title: "Power & system",
        prefixes: &[":power", ":sys"],
    },
    PageDef {
        name: "media",
        title: "Now playing",
        prefixes: &[":media", ":music"],
    },
    // A bare `:` (Route::Prefixes); no prefix of its own.
    PageDef {
        name: "prefixes",
        title: "Prefixes",
        prefixes: &[],
    },
];

/// The pages a prefix opens, as the router reads them.
const ROUTED: usize = PAGES.len() - 1;
const DECKS: [(&[&str], &str); ROUTED] = {
    let mut table: [(&[&str], &str); ROUTED] = [(&[], ""); ROUTED];
    let mut i = 0;
    while i < ROUTED {
        table[i] = (PAGES[i].prefixes, PAGES[i].name);
        i += 1;
    }
    table
};

/// Where `text` goes, against this surface's pages and settings' panes.
fn resolve(text: &str) -> Route<'_> {
    route::resolve(text, &DECKS, &swaypplet_settings::PANE_PREFIXES)
}

/// What settings opens for `route`, if it is one of settings' own.
fn settings_open(route: Route<'_>) -> Option<Open> {
    match route {
        Route::Pane(pane) => Some(Open::Pane(pane)),
        Route::Settings => Some(Open::Last),
        _ => None,
    }
}

/// What settings opens for typed `text` (`:glass`, `:set`), if it is a
/// settings prefix: for `swaypplet page`, which opens settings for one
/// without building the Helm.
pub fn settings_route(text: &str) -> Option<Open> {
    settings_open(resolve(text))
}

/// Opens settings' own surface; the app hides the Helm first.
pub type OnSettings = Rc<dyn Fn(Open)>;

/// The services the Helm reads, started once by the app and handed to each
/// Helm it builds.
#[derive(Clone)]
pub struct HelmServices {
    pub audio: Rc<swaypplet_audio::AudioService>,
    pub bluetooth: Rc<swaypplet_devices::bluetooth::BluetoothService>,
    pub mpris: Rc<swaypplet_system::mpris::MprisService>,
    pub backup: Rc<swaypplet_system::backup::BackupStatusService>,
}

impl HelmServices {
    pub fn start(audio: Rc<swaypplet_audio::AudioService>) -> Self {
        HelmServices {
            audio,
            bluetooth: swaypplet_devices::bluetooth::BluetoothService::start(),
            mpris: swaypplet_system::mpris::MprisService::start(),
            backup: swaypplet_system::backup::BackupStatusService::start(),
        }
    }
}

// ── Quick-control live state (widget-free at Rest) ───────────────────────────

/// Cached state of one quick-action switch (`Wi-Fi`, `Bluetooth`, `Night Light`,
/// `No Sleep`, `No Lock`) surfaced in the Search sheet without keeping hidden
/// FlightDeck widgets alive at rest.
struct SwitchEntry {
    spec: tiles::TileSpec,
    active: Cell<bool>,
    status: RefCell<String>,
}

impl SwitchEntry {
    fn new(spec: tiles::TileSpec) -> Rc<Self> {
        Rc::new(Self {
            spec,
            active: Cell::new(false),
            status: RefCell::new(String::new()),
        })
    }

    fn refresh(self: &Rc<Self>) {
        if matches!(self.spec.label, "Wi-Fi" | "Bluetooth") {
            return;
        }
        let read = self.spec.read_state.clone();
        let on_state = self.spec.on_state.clone();
        let weak = Rc::downgrade(self);
        swaypplet_base_core::spawn::spawn_work(
            move || read(),
            move |state| {
                let Some(entry) = weak.upgrade() else { return };
                let on = matches!(state, tiles::TileState::Active);
                entry.active.set(on);
                if let Some(cb) = on_state {
                    cb(on);
                }
            },
        );
        match &self.spec.status {
            Some(tiles::Status::Main(f)) => {
                *self.status.borrow_mut() = f();
            }
            Some(tiles::Status::Worker(f)) => {
                let f = f.clone();
                let weak = Rc::downgrade(self);
                swaypplet_base_core::spawn::spawn_work(
                    move || f(),
                    move |text| {
                        if let Some(entry) = weak.upgrade() {
                            *entry.status.borrow_mut() = text;
                        }
                    },
                );
            }
            None => {}
        }
    }

    fn toggle(self: &Rc<Self>) {
        let next = !self.active.get();
        self.active.set(next);
        let action = self.spec.action.clone();
        let on_state = self.spec.on_state.clone();
        let weak = Rc::downgrade(self);
        swaypplet_base_core::spawn::spawn_work(
            move || action(next),
            move |ok| {
                if let Some(entry) = weak.upgrade() {
                    if !ok {
                        entry.active.set(!next);
                    } else if let Some(cb) = on_state {
                        cb(next);
                    }
                }
            },
        );
    }
}

// ── Sections bundle ───────────────────────────────────────────────────────────

struct Sections {
    audio: AudioSection,
    brightness: BrightnessSection,
    network: NetworkSection,
    bluetooth: Rc<BluetoothSection>,
    display: DisplaySection,
    media: MediaSection,
    notifications: NotificationsSection,
    clipboard: ClipboardSection,
    power: PowerSection,
    users: UserSection,
    backup: BackupSection,
    switches: Vec<Rc<SwitchEntry>>,
    store: Rc<RefCell<NotificationStore>>,
    /// A typed log out, restart or shut down waiting for its second Enter,
    /// and until when (`ui::ARMED`).
    armed: Cell<Option<(&'static str, std::time::Instant)>>,
}

impl Sections {
    fn refresh(&self) {
        self.audio.refresh();
        self.brightness.refresh();
        self.network.refresh();
        self.bluetooth.refresh();
        self.display.refresh();
        self.media.refresh();
        self.notifications.refresh();
        self.clipboard.refresh();
        self.power.refresh();
        self.users.refresh();
        self.backup.refresh();
        for sw in &self.switches {
            sw.refresh();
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

/// Rest viewfinder placeholder (spec §3.2).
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
        launcher.set_headless_list(true);
        launcher.set_pages(
            PAGES[..ROUTED]
                .iter()
                .map(|p| swaypplet_launcher::Page::new(p.title, p.prefixes))
                .chain(
                    swaypplet_settings::prefixes()
                        .map(|(prefixes, title)| swaypplet_launcher::Page::new(&title, prefixes)),
                )
                .collect(),
        );

        let field = launcher.detach_entry();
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
        let veil = StageVeil::new(window.application().as_ref());
        {
            let veil = veil.clone();
            swaypplet_ui::theme::watch_reloads(&stage, move |_| {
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
                    t.elapsed().as_secs_f64() * 1000.0 < anim::ms(swaypplet_tokens::motion::ENTER)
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
                settle.slide_to_with(0.0, swaypplet_tokens::motion::ENTER, anim::decelerate);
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
                    let which = swaypplet_system::inhibit::Inhibitor::ALL
                        .into_iter()
                        .find(|w| w.label() == label);
                    if let Some(which) = which {
                        if let Some(s) = sec.upgrade()
                            && let Some(sw) = s.switches.iter().find(|sw| sw.spec.label == label)
                        {
                            sw.active.set(true);
                        }
                        swaypplet_base_core::spawn::spawn_work(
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
                let natural_calc = swaypplet_launcher::looks_like_arithmetic(text);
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
            launcher.set_on_enter(move |text| match settings_open(resolve(text)) {
                Some(open) => {
                    on_settings(open);
                    true
                }
                None => false,
            });
        }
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
                    "displays" => s.display.extra_screen_first().map(|w| (w, None)),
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
            if let Ok(v) = std::env::var("SWAYPPLET_PANEL_CINEMASCOPE")
                && !v.is_empty()
            {
                let cinemascope = self.cinemascope.clone();
                let q = std::env::var("SWAYPPLET_PANEL_QUERY").unwrap_or_default();
                glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
                    cinemascope.open_all(q);
                });
            }
            if let Ok(spec) = std::env::var("SWAYPPLET_PANEL_DOOR")
                && let Some((door, prefix)) = spec.split_once(':')
                && let Route::Deck(page) = resolve(prefix)
            {
                let door = if door == "pointer" {
                    Door::Pointer
                } else {
                    Door::Outside
                };
                let pager = self.pager.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    pager.show(page, door)
                });
            }
            if let Ok(query) = std::env::var("SWAYPPLET_PANEL_QUERY")
                && !query.is_empty()
            {
                let entry = self.launcher.entry().clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    entry.set_text(&query)
                });
                if let Ok(v) = std::env::var("SWAYPPLET_PANEL_ACTIVATE")
                    && !v.is_empty()
                {
                    let ms = v.parse::<u64>().ok().filter(|ms| *ms > 1).unwrap_or(1800);
                    let launcher = self.launcher.clone();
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
                        } else if !search_sheet.activate_selected() {
                            launcher.press_enter();
                        }
                    });
                }
                if let Ok(v) = std::env::var("SWAYPPLET_PANEL_STREAM")
                    && !v.is_empty()
                {
                    let quake = self.quake.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(650),
                        move || {
                            quake.run_stream();
                        },
                    );
                }
                if let Ok(v) = std::env::var("SWAYPPLET_PANEL_COMPARE")
                    && !v.is_empty()
                {
                    let grading = self.grading.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(850),
                        move || {
                            grading.toggle_compare();
                        },
                    );
                }
            }

            // Defer section refreshes until after the enter reveal finishes.
            let sections = Rc::downgrade(&self.sections);
            let pager = Rc::downgrade(&self.pager);
            glib::timeout_add_local_once(
                std::time::Duration::from_millis(
                    (anim::ms(swaypplet_tokens::motion::ENTER) + 60.0) as u64,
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

    /// Open what a launcher result names: a settings row or a Helm page.
    pub fn open_setting(&self, id: &str) {
        if !id.starts_with(':') || settings_open(resolve(id)).is_some() {
            open_setting(&self.on_settings, self.launcher.entry(), id);
            return;
        }
        self.open_page(id);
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
        self.veil.teardown();
        self.surface.teardown();
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────────

fn open_setting(on_settings: &OnSettings, entry: &gtk4::SearchEntry, id: &str) {
    if let Some(text) = id.strip_prefix('?') {
        on_settings(Open::Search(text.to_string()));
    } else if let Some(open) = settings_open(resolve(id)) {
        on_settings(open);
    } else if id.starts_with(':') {
        entry.set_text(id);
        entry.set_position(-1);
    } else {
        on_settings(Open::Row(id.to_string()));
    }
}

fn build_prefix_list() -> gtk4::Box {
    let list = ui::vbox(1);
    list.add_css_class("prefix-list");

    let hint = ui::text(
        "Type one of these after the colon to open its page; a settings one opens on Enter. Anything else searches.",
        Text::Caption,
        Tone::Faint,
    );
    hint.set_wrap(true);
    hint.add_css_class("prefix-hint");
    list.append(&hint);

    let rows: Vec<(String, String)> = PAGES[..ROUTED]
        .iter()
        .map(|p| (p.prefixes.join("  "), p.title.to_string()))
        .chain(swaypplet_settings::prefixes().map(|(prefixes, title)| (prefixes.join("  "), title)))
        .chain(std::iter::once((
            route::SETTINGS.join("  "),
            "Settings, as it was".to_string(),
        )))
        .collect();
    for (prefixes, title) in rows {
        let row = ui::hbox(4);
        row.add_css_class("prefix-row");
        let page = ui::text(&title, Text::Body, Tone::Fg);
        page.set_width_chars(22);
        page.set_xalign(0.0);
        page.set_valign(gtk4::Align::Start);
        let keys = ui::text(&prefixes, Text::Label, Tone::Muted);
        ui::set_mono(&keys, true);
        keys.set_hexpand(true);
        keys.set_wrap(true);
        keys.set_valign(gtk4::Align::Start);
        row.append(&page);
        row.append(&keys);
        list.append(&row);
    }
    list
}

fn build_page(
    title: &str,
    content: &impl IsA<gtk4::Widget>,
    on_back: impl Fn() + 'static,
) -> (gtk4::Box, gtk4::Button) {
    let container = ui::vbox(3);
    container.add_css_class("helm-subsheet");

    let header = ui::hbox(3);
    header.add_css_class("subsheet-header");

    let back_btn = ui::button_with(
        ui::Face::Label("← Back (Esc)"),
        Kind::Secondary,
        ui::Size::Small,
    );
    back_btn.set_valign(gtk4::Align::Center);
    back_btn.connect_clicked(move |_| on_back());
    header.append(&back_btn);

    let title_lbl = ui::text(title, Text::Title, Tone::Fg);
    title_lbl.set_hexpand(true);
    title_lbl.set_halign(gtk4::Align::Start);
    header.append(&title_lbl);
    container.append(&header);

    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_width(false)
        .vexpand(true)
        .min_content_height(0)
        .child(content)
        .build();
    container.append(&ui::scroll_fade(&scroller));

    (container, back_btn)
}

fn inhibitor_of(spec: &tiles::TileSpec) -> Option<swaypplet_system::inhibit::Inhibitor> {
    swaypplet_system::inhibit::Inhibitor::ALL
        .into_iter()
        .find(|w| w.label() == spec.label)
}

fn synonyms(label: &str) -> &'static [&'static str] {
    match label {
        "Night Light" => &["night shift", "warm", "blue light", "gamma"],
        "No Sleep" => &["caffeine", "keep awake", "awake", "inhibit"],
        "No Lock" => &["presentation", "keep unlocked", "inhibit"],
        _ => &[],
    }
}

fn state_line_str(on: bool, status: &str) -> String {
    let state = if on { "On" } else { "Off" };
    if status.is_empty() {
        state.to_string()
    } else if status.starts_with(state) {
        status.to_string()
    } else {
        format!("{state} · {status}")
    }
}

/// Whether `query` explicitly mentions a timed duration (e.g. `"no sleep for 1 hour"`,
/// `"no sleep 30m"`, `"caffeine 2h"`). Plain `"no sleep"` / `"caffeine"` / `"no lock"`
/// queries keep a single switch row whose durations live in the Docked Context Tray.
pub(crate) fn query_mentions_duration(query: &str) -> bool {
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .any(|w| {
            matches!(
                w,
                "for"
                    | "min"
                    | "mins"
                    | "minute"
                    | "minutes"
                    | "h"
                    | "hr"
                    | "hrs"
                    | "hour"
                    | "hours"
            ) || w.starts_with(|c: char| c.is_ascii_digit())
        })
}

fn duration_shorthand(minutes: u32) -> &'static str {
    match minutes {
        30 => "30m",
        60 => "1h",
        120 => "2h",
        240 => "4h",
        _ => "",
    }
}

fn deck_actions(sections: &Sections, query: &str) -> Vec<swaypplet_launcher::Action> {
    use swaypplet_launcher::Action;
    let emit_durations = query_mentions_duration(query);
    let mut out = Vec::new();
    for sw in &sections.switches {
        let status = sw.status.borrow();
        out.push(Action::new(
            &format!("tile:{}", sw.spec.label),
            sw.spec.label,
            &state_line_str(sw.active.get(), &status),
            synonyms(sw.spec.label),
        ));
        if emit_durations && inhibitor_of(&sw.spec).is_some() {
            for (label, minutes) in tiles::DURATIONS {
                let Some(m) = minutes else { continue };
                let short = duration_shorthand(m);
                let mut syns: Vec<&str> = synonyms(sw.spec.label).to_vec();
                if !short.is_empty() {
                    syns.push(short);
                }
                out.push(Action::new(
                    &format!("for:{}:{m}", sw.spec.label),
                    &format!("{} for {label}", sw.spec.label),
                    "Then off by itself",
                    &syns,
                ));
            }
        }
    }
    let (dnd_on, dnd_text) = tiles::dnd_view(&sections.store.borrow());
    out.push(Action::new(
        "dnd",
        "Quiet",
        &state_line_str(dnd_on, &dnd_text),
        &["dnd", "do not disturb", "silence", "notifications"],
    ));
    out.extend([
        Action::new(
            "shot:region",
            "Screenshot a region",
            "Drag a rectangle; a click takes the screen",
            &["capture", "snip", "print"],
        ),
        Action::new(
            "shot:window",
            "Screenshot a window",
            "Pick one from a live grid",
            &["capture", "print"],
        ),
        Action::new(
            "shot:pick",
            "Pick a colour",
            "The colour under the pointer",
            &["color", "picker", "eyedropper", "loupe"],
        ),
        Action::new(
            "shot:record",
            "Record the screen",
            "A region, as video",
            &["screencast", "video", "capture"],
        ),
        Action::new(
            "session:lock",
            "Lock",
            "Lock the screen now",
            &["lock screen"],
        ),
        Action::new(
            "session:suspend",
            "Suspend",
            "Sleep now; the session stays",
            &["sleep"],
        ),
        Action::new(
            "session:logout",
            "Log out",
            confirm_line(sections, "session:logout", "log out"),
            &["logout", "sign out", "exit"],
        )
        .whole_words(),
        Action::new(
            "session:reboot",
            "Restart",
            confirm_line(sections, "session:reboot", "restart"),
            &["reboot"],
        )
        .whole_words(),
        Action::new(
            "session:poweroff",
            "Shut down",
            confirm_line(sections, "session:poweroff", "shut down"),
            &["shutdown", "power off", "poweroff"],
        )
        .whole_words(),
    ]);
    out
}

fn is_armed(sections: &Sections, id: &str) -> bool {
    sections
        .armed
        .get()
        .is_some_and(|(armed, until)| armed == id && std::time::Instant::now() < until)
}

fn confirm_line(sections: &Sections, id: &str, verb: &str) -> &'static str {
    confirm_text(is_armed(sections, id), verb)
}

fn confirm_text(armed: bool, verb: &str) -> &'static str {
    match (armed, verb) {
        (true, "restart") => "Press Enter again to restart now",
        (true, "log out") => "Press Enter again to log out",
        (true, _) => "Press Enter again to shut down now",
        (false, _) => "Enter, then Enter again to confirm",
    }
}

fn run_deck_action(
    sections: &Sections,
    window: &gtk4::Window,
    store: &Rc<RefCell<NotificationStore>>,
    launcher: &Rc<LauncherView>,
    id: &str,
) -> Ran {
    use swaypplet_system::session::Session;
    log::debug!("helm: action {id}");
    if let Some(label) = id.strip_prefix("tile:") {
        if let Some(sw) = sections.switches.iter().find(|s| s.spec.label == label) {
            sw.toggle();
        }
        return Ran::Hide;
    }
    if let Some((label, minutes)) = id.strip_prefix("for:").and_then(|r| r.rsplit_once(':')) {
        let which = swaypplet_system::inhibit::Inhibitor::ALL
            .into_iter()
            .find(|w| w.label() == label);
        if let (Some(which), Ok(m)) = (which, minutes.parse::<u32>()) {
            swaypplet_base_core::spawn::spawn_work(move || which.arm_for(true, Some(m)), |_| {});
        }
        return Ran::Hide;
    }
    let shot_of = |kind| {
        shot(window, store, kind);
        Ran::Away
    };
    let confirmed = |id: &'static str, session: Session| {
        if is_armed(sections, id) {
            sections.armed.set(None);
            session.run();
            return Ran::Hide;
        }
        sections
            .armed
            .set(Some((id, std::time::Instant::now() + ui::ARMED)));
        let entry = launcher.entry().clone();
        glib::timeout_add_local_once(ui::ARMED, move || {
            entry.emit_by_name::<()>("search-changed", &[]);
        });
        Ran::Stay
    };
    match id {
        "dnd" => {
            let mut st = store.borrow_mut();
            let now = st.is_dnd();
            st.set_dnd(!now);
            Ran::Hide
        }
        "shot:region" => shot_of(swaypplet_screenshot::screenshot::Shot::Region),
        "shot:window" => shot_of(swaypplet_screenshot::screenshot::Shot::Window),
        "shot:pick" => shot_of(swaypplet_screenshot::screenshot::Shot::Pick),
        "shot:record" => shot_of(swaypplet_screenshot::screenshot::Shot::Record),
        "session:lock" => {
            Session::Lock.run();
            Ran::Hide
        }
        "session:suspend" => {
            Session::Suspend.run();
            Ran::Hide
        }
        "session:logout" => confirmed("session:logout", Session::Logout),
        "session:reboot" => confirmed("session:reboot", Session::Reboot),
        "session:poweroff" => confirmed("session:poweroff", Session::Poweroff),
        _ => {
            log::warn!("helm: no action {id}");
            Ran::Hide
        }
    }
}

fn shot(
    window: &gtk4::Window,
    store: &Rc<RefCell<NotificationStore>>,
    shot: swaypplet_screenshot::screenshot::Shot,
) {
    let Some(app) = window.application() else {
        return;
    };
    window.set_visible(false);
    let store = store.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
        swaypplet_screenshot::screenshot::take(&app, &store, shot);
    });
}

// ── Pager (SpatialPage routing & defaults) ───────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Typed,
    Pointer,
    Outside,
}

type Defaults = Rc<dyn Fn(&str) -> Option<PageDefault>>;

struct Pager {
    stack: gtk4::Stack,
    entry: gtk4::SearchEntry,
    phase_ctrl: PhaseController,
    door: Cell<Door>,
    quiet: Cell<bool>,
    marked: RefCell<Option<gtk4::Widget>>,
    defaults: RefCell<Option<Defaults>>,
    backs: RefCell<Vec<(&'static str, gtk4::Button)>>,
}

thread_local! {
    static PAGER: RefCell<std::rc::Weak<Pager>> = const { RefCell::new(std::rc::Weak::new()) };
}

impl Pager {
    fn page(&self) -> Option<String> {
        self.stack
            .visible_child_name()
            .map(|n| n.to_string())
            .filter(|n| n != "launcher")
    }

    fn page_prefix(&self) -> Option<&'static str> {
        let name = self.page()?;
        PAGES
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| p.prefixes.first().copied())
            .or((name == "prefixes").then_some(":"))
    }

    fn default(&self) -> Option<PageDefault> {
        let page = self.page()?;
        let f = self.defaults.borrow().clone()?;
        f(&page)
    }

    fn unmark(&self) {
        if let Some(w) = self.marked.borrow_mut().take() {
            ui::set_pick(&w, false);
        }
    }

    fn set_text(&self, text: &str) {
        self.quiet.set(true);
        self.entry.set_text(text);
        self.entry.set_position(-1);
        self.quiet.set(false);
    }

    fn show_typed(&self, name: &str) {
        if self.page().as_deref() == Some(name) && self.door.get() == Door::Typed {
            return;
        }
        self.unmark();
        self.door.set(Door::Typed);
        for (page, back) in self.backs.borrow().iter() {
            if *page == name {
                back.set_label("← Back (Esc)");
            }
        }
        self.stack.set_visible_child_name(name);
        ui::entry::set_ghost(&self.entry, None, FIELD_PLACEHOLDER);
        self.remark();
    }

    fn show(&self, name: &str, door: Door) {
        if name == "launcher" {
            self.back();
            return;
        }
        if door != Door::Typed && self.page().as_deref() == Some(name) {
            self.back();
            return;
        }
        self.unmark();
        self.door.set(door);
        for (page, back) in self.backs.borrow().iter() {
            if *page == name {
                back.set_label(if door == Door::Outside {
                    "Close (Esc)"
                } else {
                    "← Back (Esc)"
                });
            }
        }
        self.stack.set_visible_child_name(name);
        self.phase_ctrl.force(Phase::SpatialPage);
        match door {
            Door::Typed => {
                ui::entry::set_ghost(&self.entry, None, FIELD_PLACEHOLDER);
                self.remark();
            }
            Door::Pointer | Door::Outside => {
                self.set_text("");
                let ghost = PAGES
                    .iter()
                    .find(|p| p.name == name)
                    .and_then(|p| p.prefixes.first().copied());
                ui::entry::set_ghost(&self.entry, ghost, FIELD_PLACEHOLDER);
                match self.default() {
                    Some((w, _)) => {
                        w.grab_focus();
                    }
                    None => {
                        self.entry.grab_focus();
                    }
                }
                if let Some(win) = self
                    .entry
                    .root()
                    .and_then(|r| r.downcast::<gtk4::Window>().ok())
                {
                    win.set_focus_visible(false);
                }
            }
        }
    }

    fn remark(&self) {
        if self.door.get() != Door::Typed || self.marked.borrow().is_some() {
            return;
        }
        if let Some((w, _)) = self.default() {
            ui::set_pick(&w, true);
            *self.marked.borrow_mut() = Some(w);
        }
    }

    fn clear_page(&self) {
        self.unmark();
        self.take_focus();
        self.door.set(Door::Typed);
        ui::entry::set_ghost(&self.entry, None, FIELD_PLACEHOLDER);
        self.stack.set_visible_child_name("launcher");
    }

    /// Focus out of the page and into the field, before the page hides.
    /// GTK (4.22) holds a widget hidden with the focus in it until the next
    /// frame (`move_focus_widget`), and when a second one is hidden before
    /// that frame (the slab, right after) it forgets to let go of the first:
    /// the page then outlived the Helm, for good.
    fn take_focus(&self) {
        let focus = self.stack.root().and_then(|r| r.focus());
        if focus.is_some_and(|f| f.is_ancestor(&self.stack)) {
            self.entry.grab_focus();
        }
    }

    /// Clear page & query, glide back to Rest, and return focus to `#viewfinder`.
    fn back(&self) {
        self.clear_page();
        self.set_text("");
        self.phase_ctrl.reset();
        self.entry.grab_focus();
    }

    fn enter_page(&self, enter: bool) {
        let default = self.default();
        if enter
            && self.door.get() == Door::Typed
            && let Some((_, Some(act))) = &default
        {
            act();
            return;
        }
        self.unmark();
        show_ring(&self.entry);
        match default {
            Some((w, _)) => {
                w.grab_focus();
            }
            None => {
                if let Some(page) = self.stack.visible_child() {
                    page.child_focus(gtk4::DirectionType::TabForward);
                }
            }
        }
    }
}

// ── Layered Esc Unwind & Keyboard Contract ───────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Take back an armed destructive confirmation; focus stays.
    Disarm,
    /// Exit Docked Context Tray focus back to `#viewfinder`.
    ExitTray,
    /// Exit CinemaScope drilldown back to Search.
    ExitCinemaScope,
    /// Clear query / exit page and glide back to Rest pill (`24vh`).
    BackToRest,
    /// Dismiss Helm (`Reveal::hide()` and fade out `StageVeil`).
    Close,
}

/// Layered `Esc` unwind ladder:
/// Disarm -> ExitTray -> ExitCinemaScope -> BackToRest -> Close.
fn escape_step(
    armed: bool,
    tray_focused: bool,
    phase: Phase,
    door: Door,
    query_non_empty: bool,
) -> Step {
    if armed {
        return Step::Disarm;
    }
    if tray_focused && phase == Phase::Search {
        return Step::ExitTray;
    }
    if phase == Phase::CinemaScope {
        return Step::ExitCinemaScope;
    }
    if phase == Phase::SpatialPage && door == Door::Outside && !query_non_empty {
        return Step::Close;
    }
    if phase != Phase::Rest || query_non_empty {
        return Step::BackToRest;
    }
    Step::Close
}

/// Map `Alt+1..9` (never bare digits) to a `0..=8` direct-fire index.
fn alt_digit(key: gtk4::gdk::Key, mods: gtk4::gdk::ModifierType) -> Option<usize> {
    use gtk4::gdk::{Key, ModifierType as M};
    if !mods.contains(M::ALT_MASK)
        || mods.intersects(M::CONTROL_MASK | M::SUPER_MASK | M::META_MASK)
    {
        return None;
    }
    match key {
        Key::_1 | Key::KP_1 => Some(0),
        Key::_2 | Key::KP_2 => Some(1),
        Key::_3 | Key::KP_3 => Some(2),
        Key::_4 | Key::KP_4 => Some(3),
        Key::_5 | Key::KP_5 => Some(4),
        Key::_6 | Key::KP_6 => Some(5),
        Key::_7 | Key::KP_7 => Some(6),
        Key::_8 | Key::KP_8 => Some(7),
        Key::_9 | Key::KP_9 => Some(8),
        _ => None,
    }
}

fn is_alt_key(key: gtk4::gdk::Key) -> bool {
    matches!(key, gtk4::gdk::Key::Alt_L | gtk4::gdk::Key::Alt_R)
}

#[allow(clippy::too_many_arguments)]
fn install_keys(
    window: &gtk4::Window,
    launcher: &Rc<LauncherView>,
    pager: &Rc<Pager>,
    phase_ctrl: &PhaseController,
    search_sheet: &SearchSheet,
    cinemascope: &CinemaScope,
    grading: &GradingRail,
    monolith: &Monolith,
    quake: &QuakeCurtain,
    sections: &Rc<Sections>,
    on_settings: &OnSettings,
    hide: Rc<dyn Fn()>,
) {
    use gtk4::gdk::{Key, ModifierType};
    use gtk4::glib::Propagation;

    let ladder: Rc<dyn Fn()> = {
        let sections = Rc::downgrade(sections);
        let pager = Rc::downgrade(pager);
        let phase_ctrl = phase_ctrl.clone();
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        let entry = launcher.entry().downgrade();
        let hide = hide.clone();
        Rc::new(move || {
            let armed = sections.upgrade().is_some_and(|s| {
                s.armed
                    .get()
                    .is_some_and(|(_, until)| std::time::Instant::now() < until)
            });
            let query_non_empty = entry.upgrade().is_some_and(|e| !e.text().trim().is_empty());
            let door = pager.upgrade().map_or(Door::Typed, |p| p.door.get());
            let tray_focused = search_sheet.is_tray_focused();
            match escape_step(
                armed,
                tray_focused,
                phase_ctrl.phase(),
                door,
                query_non_empty,
            ) {
                Step::Disarm => {
                    if let Some(s) = sections.upgrade() {
                        s.armed.set(None);
                    }
                    if let Some(e) = entry.upgrade() {
                        e.emit_by_name::<()>("search-changed", &[]);
                    }
                }
                Step::ExitTray => {
                    search_sheet.set_tray_focus(false);
                }
                Step::ExitCinemaScope => {
                    cinemascope.stop_capture();
                    if query_non_empty {
                        phase_ctrl.force(Phase::Search);
                    } else {
                        phase_ctrl.reset();
                    }
                }
                Step::BackToRest => {
                    search_sheet.set_tray_focus(false);
                    quake.cancel_stream();
                    monolith.reset();
                    if let Some(p) = pager.upgrade() {
                        p.back();
                    } else {
                        phase_ctrl.reset();
                    }
                }
                Step::Close => {
                    search_sheet.set_tray_focus(false);
                    quake.cancel_stream();
                    monolith.reset();
                    hide();
                }
            }
        })
    };

    // Capture-phase controller on `#viewfinder`'s SearchEntry.
    {
        let ladder = ladder.clone();
        launcher.install_key_controller(move || ladder());
    }
    {
        let entry_w = launcher.entry().downgrade();
        let pager_w = Rc::downgrade(pager);
        let phase_ctrl = phase_ctrl.clone();
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let grading = grading.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        let on_settings = on_settings.clone();
        let hide = hide.clone();
        launcher.set_key_intercept(move |key, mods| {
            // Ctrl+, opens SettingsWindow and hides Helm.
            if key == Key::comma && mods.contains(ModifierType::CONTROL_MASK) {
                on_settings(Open::Last);
                return Propagation::Stop;
            }
            // Alt+B toggles Compare (Before) inside GradingRail.
            if phase_ctrl.phase() == Phase::GradingRail
                && mods.contains(ModifierType::ALT_MASK)
                && matches!(key, Key::b | Key::B)
            {
                grading.toggle_compare();
                return Propagation::Stop;
            }
            // Alt+1..9 direct fire (never bare digits).
            if let Some(idx) = alt_digit(key, mods)
                && phase_ctrl.phase() != Phase::Rest
                && phase_ctrl.phase() != Phase::SpatialPage
            {
                let _ = match phase_ctrl.phase() {
                    Phase::CinemaScope => cinemascope.activate_index(idx),
                    Phase::GradingRail => grading.activate_index(idx),
                    Phase::Monolith => idx < 5 && monolith.recall_index(idx),
                    Phase::QuakeCurtain => idx < 5 && quake.select_shard_index(idx),
                    _ => search_sheet.activate_index(idx),
                };
                return Propagation::Stop;
            }

            let Some(entry) = entry_w.upgrade() else {
                return Propagation::Proceed;
            };
            let Some(pager) = pager_w.upgrade() else {
                return Propagation::Proceed;
            };

            if phase_ctrl.phase() == Phase::SpatialPage {
                let into_controls = key == Key::F6
                    || (key == Key::Down && mods.contains(ModifierType::CONTROL_MASK));
                return match key {
                    Key::Return | Key::KP_Enter => {
                        pager.enter_page(true);
                        Propagation::Stop
                    }
                    _ if into_controls || matches!(key, Key::Down | Key::Tab) => {
                        pager.enter_page(false);
                        Propagation::Stop
                    }
                    Key::Up | Key::ISO_Left_Tab => Propagation::Stop,
                    _ => Propagation::Proceed,
                };
            }

            let ctrl = mods.contains(ModifierType::CONTROL_MASK);
            let alt = mods.contains(ModifierType::ALT_MASK);
            let shift = mods.contains(ModifierType::SHIFT_MASK);
            let move_down = key == Key::Down || (ctrl && matches!(key, Key::n | Key::j));
            let move_up = key == Key::Up || (ctrl && matches!(key, Key::p | Key::k));

            if phase_ctrl.phase() == Phase::CinemaScope {
                let at_end = entry.position() as usize >= entry.text().chars().count();
                let step_left = (key == Key::Left && (at_end || alt)) || (ctrl && key == Key::h);
                let step_right = (key == Key::Right && (at_end || alt)) || (ctrl && key == Key::l);
                if step_left {
                    cinemascope.step(-1, true);
                    return Propagation::Stop;
                }
                if step_right {
                    cinemascope.step(1, true);
                    return Propagation::Stop;
                }
                if move_up {
                    cinemascope.cycle_workspace(-1);
                    return Propagation::Stop;
                }
                if move_down {
                    cinemascope.cycle_workspace(1);
                    return Propagation::Stop;
                }
                return match key {
                    Key::Tab => {
                        cinemascope.step(1, true);
                        Propagation::Stop
                    }
                    Key::ISO_Left_Tab => {
                        cinemascope.stop_capture();
                        if !entry.text().trim().is_empty() {
                            phase_ctrl.force(Phase::Search);
                        } else {
                            phase_ctrl.reset();
                        }
                        Propagation::Stop
                    }
                    Key::Return | Key::KP_Enter => {
                        cinemascope.activate_active();
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            if phase_ctrl.phase() == Phase::GradingRail {
                let at_end = entry.position() as usize >= entry.text().chars().count();
                let step_left = (key == Key::Left && (at_end || alt)) || (ctrl && key == Key::h);
                let step_right = (key == Key::Right && (at_end || alt)) || (ctrl && key == Key::l);
                if step_left {
                    grading.adjust_active(-1, shift);
                    return Propagation::Stop;
                }
                if step_right {
                    grading.adjust_active(1, shift);
                    return Propagation::Stop;
                }
                if move_down || key == Key::Tab {
                    grading.step_pod(1);
                    return Propagation::Stop;
                }
                if move_up || key == Key::ISO_Left_Tab {
                    grading.step_pod(-1);
                    return Propagation::Stop;
                }
                return match key {
                    Key::Return | Key::KP_Enter => {
                        if shift {
                            grading.open_active_in_settings();
                        } else {
                            grading.activate_active();
                        }
                        Propagation::Stop
                    }
                    Key::space if ctrl => {
                        grading.activate_active();
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            if phase_ctrl.phase() == Phase::Monolith {
                if move_down {
                    monolith.step(1);
                    return Propagation::Stop;
                }
                if move_up {
                    monolith.step(-1);
                    return Propagation::Stop;
                }
                return match key {
                    Key::Tab => {
                        let _ = monolith.recall_selected();
                        Propagation::Stop
                    }
                    Key::Return | Key::KP_Enter => {
                        if monolith.copy_active() && shift {
                            hide();
                        }
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            if phase_ctrl.phase() == Phase::QuakeCurtain {
                if ctrl && matches!(key, Key::c | Key::C) && quake.stop_stream() {
                    return Propagation::Stop;
                }
                if move_down {
                    quake.step_shard(1);
                    return Propagation::Stop;
                }
                if move_up {
                    quake.step_shard(-1);
                    return Propagation::Stop;
                }
                return match key {
                    Key::Tab => {
                        let _ = quake.accept_ghost();
                        Propagation::Stop
                    }
                    Key::ISO_Left_Tab => {
                        quake.step_shard(-1);
                        Propagation::Stop
                    }
                    Key::Return | Key::KP_Enter => {
                        if ctrl {
                            let _ = quake.run_stream();
                        } else {
                            let _ = quake.exec_and_hide();
                        }
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            if phase_ctrl.phase() == Phase::Rest {
                return match key {
                    Key::Tab | Key::ISO_Left_Tab | Key::Up | Key::Down => Propagation::Stop,
                    Key::Return | Key::KP_Enter => {
                        if let Some(open) = settings_open(resolve(entry.text().trim())) {
                            on_settings(open);
                        }
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            // ── Phase::Search keyboard contract ──
            if move_down {
                if !phase_ctrl.commit_pending() {
                    search_sheet.move_selection(1);
                }
                return Propagation::Stop;
            }
            if move_up {
                search_sheet.move_selection(-1);
                return Propagation::Stop;
            }

            // Alt+←/→ adjusts a live slider or >3-choice segmented setting in the tray.
            if alt && matches!(key, Key::Left | Key::Right) {
                let dir = if key == Key::Left { -1 } else { 1 };
                if search_sheet.adjust_tray_alt(dir, shift) {
                    return Propagation::Stop;
                }
            }

            // Docked Context Tray navigation (`→` at end of entry enters tray;
            // bare `←` when not in tray always moves text caret normally).
            if search_sheet.is_tray_focused() {
                match key {
                    Key::Left => {
                        search_sheet.step_tray(-1, shift);
                        return Propagation::Stop;
                    }
                    Key::Right => {
                        search_sheet.step_tray(1, shift);
                        return Propagation::Stop;
                    }
                    Key::Shift_L
                    | Key::Shift_R
                    | Key::Control_L
                    | Key::Control_R
                    | Key::Alt_L
                    | Key::Alt_R
                    | Key::Super_L
                    | Key::Super_R
                    | Key::Meta_L
                    | Key::Meta_R
                    | Key::Escape
                    | Key::Return
                    | Key::KP_Enter
                    | Key::Tab
                    | Key::ISO_Left_Tab => {}
                    _ => {
                        // Any typed character, BackSpace, or Delete exits tray_focus
                        // back to the search entry naturally.
                        search_sheet.set_tray_focus(false);
                        return Propagation::Proceed;
                    }
                }
            } else if key == Key::Right && !alt && !ctrl {
                let at_end = entry.position() as usize >= entry.text().chars().count();
                if at_end && search_sheet.enter_tray() {
                    return Propagation::Stop;
                }
            }

            match key {
                Key::Tab => {
                    phase_ctrl.commit_pending();
                    if phase_ctrl.phase() == Phase::Search
                        && let Some(trigger) = search_sheet.cinema_trigger()
                    {
                        cinemascope.open(trigger, entry.text().to_string());
                    }
                    Propagation::Stop
                }
                Key::ISO_Left_Tab => Propagation::Stop,
                Key::Return | Key::KP_Enter => {
                    if shift && search_sheet.open_selected_setting() {
                        return Propagation::Stop;
                    }
                    if let Some(open) = settings_open(resolve(entry.text().trim())) {
                        on_settings(open);
                    } else {
                        search_sheet.activate_selected();
                    }
                    Propagation::Stop
                }
                _ => Propagation::Proceed,
            }
        });
    }

    // Bubble-phase controller on Window (Esc ladder, Alt keycap illumination,
    // Ctrl+,, F6 back to viewfinder, printable-key forwarding).
    let keys = gtk4::EventControllerKey::new();
    {
        let launcher_w = Rc::downgrade(launcher);
        let phase_ctrl = phase_ctrl.clone();
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let grading = grading.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        let on_settings = on_settings.clone();
        let ladder = ladder.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if is_alt_key(key) {
                search_sheet.set_alt_hints(true);
                cinemascope.set_alt_hints(true);
                grading.set_alt_hints(true);
                monolith.set_alt_hints(true);
                quake.set_alt_hints(true);
                return Propagation::Proceed;
            }
            if key == Key::comma && mods.contains(ModifierType::CONTROL_MASK) {
                on_settings(Open::Last);
                return Propagation::Stop;
            }
            if phase_ctrl.phase() == Phase::GradingRail
                && mods.contains(ModifierType::ALT_MASK)
                && matches!(key, Key::b | Key::B)
            {
                grading.toggle_compare();
                return Propagation::Stop;
            }
            if let Some(idx) = alt_digit(key, mods)
                && phase_ctrl.phase() != Phase::Rest
                && phase_ctrl.phase() != Phase::SpatialPage
            {
                let _ = match phase_ctrl.phase() {
                    Phase::CinemaScope => cinemascope.activate_index(idx),
                    Phase::GradingRail => grading.activate_index(idx),
                    Phase::Monolith => idx < 5 && monolith.recall_index(idx),
                    Phase::QuakeCurtain => idx < 5 && quake.select_shard_index(idx),
                    _ => search_sheet.activate_index(idx),
                };
                return Propagation::Stop;
            }
            let Some(launcher) = launcher_w.upgrade() else {
                return Propagation::Proceed;
            };
            let entry = launcher.entry();
            match key {
                Key::Escape => {
                    ladder();
                    Propagation::Stop
                }
                Key::F6 => {
                    show_ring(entry);
                    launcher.focus_entry();
                    Propagation::Stop
                }
                _ => {
                    let Some(c) = typed_char(key, mods) else {
                        return Propagation::Proceed;
                    };
                    let mut text = entry.text().to_string();
                    text.push(c);
                    entry.set_text(&text);
                    if phase_ctrl.phase() != Phase::SpatialPage {
                        entry.grab_focus();
                    }
                    entry.set_position(-1);
                    Propagation::Stop
                }
            }
        });
    }
    {
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let grading = grading.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        keys.connect_key_released(move |_, key, _, _| {
            if is_alt_key(key) {
                search_sheet.set_alt_hints(false);
                cinemascope.set_alt_hints(false);
                grading.set_alt_hints(false);
                monolith.set_alt_hints(false);
                quake.set_alt_hints(false);
            }
        });
    }
    window.add_controller(keys);

    // Clear Alt keycap glow if the surface loses focus while Alt is held.
    {
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let grading = grading.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        window.connect_is_active_notify(move |w| {
            if !w.is_active() {
                search_sheet.set_alt_hints(false);
                cinemascope.set_alt_hints(false);
                grading.set_alt_hints(false);
                monolith.set_alt_hints(false);
                quake.set_alt_hints(false);
            }
        });
    }

    // Focus trace for headless render harness (`dev/render.sh`).
    window.connect_focus_widget_notify(|w| {
        if !log::log_enabled!(target: "swaypplet::focus", log::Level::Debug) {
            return;
        }
        let Some(f) = gtk4::prelude::GtkWindowExt::focus(w) else {
            log::debug!(target: "swaypplet::focus", "Helm: focus → none");
            return;
        };
        let mut name = None;
        let mut up = Some(f.clone());
        while let Some(x) = up.take() {
            name = x
                .downcast_ref::<gtk4::Button>()
                .and_then(|b| b.label())
                .map(|l| l.to_string())
                .or_else(|| x.tooltip_text().map(|t| t.to_string()));
            if name.is_some() {
                break;
            }
            up = x.parent();
        }
        log::debug!(
            target: "swaypplet::focus",
            "Helm: focus → {} {:?} {}",
            f.type_(),
            f.css_classes(),
            name.unwrap_or_default()
        );
    });
}

fn first_focusable(w: &gtk4::Widget) -> Option<gtk4::Widget> {
    let mut c = w.first_child();
    while let Some(child) = c {
        if child.is_visible() && child.is_sensitive() {
            if child.is_focusable() && child.can_focus() {
                return Some(child);
            }
            if let Some(found) = first_focusable(&child) {
                return Some(found);
            }
        }
        c = child.next_sibling();
    }
    None
}

fn show_ring(w: &impl IsA<gtk4::Widget>) {
    if let Some(win) = w.root().and_then(|r| r.downcast::<gtk4::Window>().ok()) {
        win.set_focus_visible(true);
    }
}

fn typed_char(key: gtk4::gdk::Key, mods: gtk4::gdk::ModifierType) -> Option<char> {
    use gtk4::gdk::ModifierType as M;
    if mods.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::META_MASK) {
        return None;
    }
    key.to_unicode().filter(|c| !c.is_control() && *c != ' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Helm is dropped once it stays closed and built again on the next
    /// open: every page, Triptych rebuild, and SpatialStage slab goes with it,
    /// and every shared service subscription returns to its baseline.
    #[test]
    fn a_dropped_helm_is_freed() {
        use swaypplet_ui::gtk_test::{settle, wait_until};
        swaypplet_ui::gtk_test::run("helm freed", || {
            swaypplet_settings::install_search();
            let app = gtk4::Application::builder()
                .application_id("dev.swaypplet.test.helm")
                .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            let _ = app.register(gtk4::gio::Cancellable::NONE);
            let services = HelmServices {
                audio: swaypplet_audio::AudioService::fixture(Default::default()),
                bluetooth: swaypplet_devices::bluetooth::BluetoothService::fixture(
                    Default::default(),
                ),
                mpris: swaypplet_system::mpris::MprisService::fixture(None),
                backup: swaypplet_system::backup::BackupStatusService::start(),
            };
            let store = Rc::new(RefCell::new(NotificationStore::new()));
            let slots = |s: &HelmServices| {
                [
                    ("audio", s.audio.changes().len()),
                    ("audio level", s.audio.level_changes().len()),
                    ("bluetooth", s.bluetooth.changes().len()),
                    ("mpris", s.mpris.changes().len()),
                    ("backup", s.backup.changes().len()),
                    ("notifications", store.borrow().change_slots()),
                ]
            };
            let before = slots(&services);
            let surface =
                swaypplet_ui::shell::Surface::builder(&app, swaypplet_ui::shell::Namespace::Panel)
                    .fill()
                    .over_exclusive_zones()
                    .multi_card()
                    .build();
            let panel = Panel::new(surface, store.clone(), &services, Rc::new(|_| {}));
            panel.toggle();
            assert_eq!(panel.phase_ctrl.phase(), Phase::Rest);

            for page in PAGES {
                panel.pager.show(page.name, Door::Outside);
                assert_eq!(panel.phase_ctrl.phase(), Phase::SpatialPage);
                settle(30);
            }
            panel.pager.back();
            assert_eq!(panel.phase_ctrl.phase(), Phase::Rest);

            // elephant answers the empty query the Helm opened on when it
            // can, seconds late on a loaded machine: that must not close a
            // page opened since. A reset asks again and reports at once.
            panel.pager.show("displays", Door::Outside);
            panel.launcher.reset();
            assert_eq!(panel.pager.page().as_deref(), Some("displays"));
            assert_eq!(panel.phase_ctrl.phase(), Phase::SpatialPage);
            // Back with the focus in the page, and no frame between the page
            // hiding and its slab: GTK kept the page (`Pager::take_focus`).
            let focused = panel.window().root().and_then(|r| r.focus());
            assert!(
                focused.is_some_and(|f| f.is_ancestor(&panel.pager.stack)),
                "the page's default holds the focus"
            );
            panel.pager.back();
            assert_eq!(panel.phase_ctrl.phase(), Phase::Rest);

            // Non-visual setting ("24h") stays in Phase::Search (never jumps to
            // GradingRail), renders inline, and toggles in place without closing.
            panel.launcher.entry().set_text("24h");
            wait_until("\"24h\" searches", || {
                panel.phase_ctrl.phase() == Phase::Search
            });
            // Past the dwell that would latch GradingRail: it must not.
            settle(250);
            assert_eq!(panel.phase_ctrl.phase(), Phase::Search);
            assert!(!swaypplet_ui::theme::is_preview_instant());
            assert!(!panel.search_sheet.is_tray_visible_for_test());

            // Folded inhibitor ("no sleep") shows a single row + Docked Context Tray
            // with keyboard focus enter/step/exit.
            panel.launcher.entry().set_text("no sleep");
            wait_until("\"no sleep\" shows its tray", || {
                panel.phase_ctrl.phase() == Phase::Search
                    && panel.search_sheet.is_tray_visible_for_test()
            });
            assert!(panel.search_sheet.enter_tray());
            assert!(panel.search_sheet.is_tray_focused());
            assert!(panel.search_sheet.step_tray(1, false));
            assert!(panel.search_sheet.step_tray(-1, false));
            // Stepping left from chip 0 exits tray focus cleanly.
            assert!(panel.search_sheet.step_tray(-1, false));
            assert!(!panel.search_sheet.is_tray_focused());

            // Type a clear visual setting query to exercise Search -> 160 ms dwell
            // -> DaVinci GradingRail, PreviewGuard, pods, and Compare (Before).
            panel.launcher.entry().set_text("dark");
            wait_until("\"dark\" opens GradingRail", || {
                panel.phase_ctrl.phase() == Phase::GradingRail
                    && swaypplet_ui::theme::is_preview_instant()
                    && panel.grading.pod_count_for_test() >= 3
            });
            panel.grading.step_pod(1);
            panel.grading.toggle_compare();
            assert!(panel.grading.is_comparing());
            panel.grading.toggle_compare();
            assert!(!panel.grading.is_comparing());
            settle(40);

            // Switch to another grading domain ("blur" -> glass pods) to
            // exercise pod rebuild and verify zero leaked widgets. Note that
            // GTK4's `set_text` deletes then inserts, so with `search_delay(0)`
            // the query passes through `""` -> `Triptych` and re-arms the
            // 160 ms Tier-2 dwell before latching back into `GradingRail`.
            panel.launcher.entry().set_text("blur");
            assert_ne!(panel.phase_ctrl.phase(), Phase::GradingRail);
            wait_until("\"blur\" opens GradingRail", || {
                panel.phase_ctrl.phase() == Phase::GradingRail
                    && panel.grading.pod_count_for_test() >= 3
            });

            // Exercise CinemaScope Workspace Rail, panoramic cards, gliding, and
            // clean teardown (toplevel_id: None so no compositor capture spawns
            // inside the unit test, while all UI widgets/handlers are created).
            panel.cinemascope.load_fixture_for_test(
                vec!["1".into(), "2".into()],
                vec![
                    swaypplet_launcher::WindowEntry {
                        con_id: 101,
                        toplevel_id: None,
                        app_id: "firefox".into(),
                        app_name: "Firefox".into(),
                        title: "Swaypplet PR #81".into(),
                        workspace: "1".into(),
                        output: "HEADLESS-1".into(),
                        local_rect: (0, 30, 720, 870),
                        output_size: (1440, 900),
                    },
                    swaypplet_launcher::WindowEntry {
                        con_id: 102,
                        toplevel_id: None,
                        app_id: "Alacritty".into(),
                        app_name: "Alacritty".into(),
                        title: "cargo test".into(),
                        workspace: "2".into(),
                        output: "HEADLESS-1".into(),
                        local_rect: (720, 30, 720, 870),
                        output_size: (1440, 900),
                    },
                ],
            );
            assert_eq!(panel.phase_ctrl.phase(), Phase::CinemaScope);
            panel.cinemascope.step(1, true);
            panel.cinemascope.cycle_workspace(1);
            settle(50);

            // Exercise Braun Calculator Monolith: explicit `=` prefix (0 ms),
            // copy toast, recent calculation tape, and natural arithmetic dwell.
            panel.launcher.entry().set_text("=2*21");
            wait_until("\"=2*21\" answers 42", || {
                panel.phase_ctrl.phase() == Phase::Monolith
                    && panel.monolith.answer_text_for_test() == "42"
            });
            assert_eq!(panel.monolith.source_text_for_test(), "Local · 0 ms");
            assert!(panel.monolith.copy_active());
            assert!(panel.monolith.is_copied_toast_visible_for_test());
            assert!(panel.monolith.tape_len_for_test() >= 1);
            panel.monolith.step(1);
            settle(30);

            panel.launcher.entry().set_text("sqrt 16");
            wait_until("\"sqrt 16\" answers 4", || {
                panel.phase_ctrl.phase() == Phase::Monolith
                    && panel.monolith.answer_text_for_test() == "4"
            });

            // Run `cmd` once the curtain has taken it from the entry, and the
            // pid of the child once it is up.
            let run_once_typed = |cmd: &str| {
                wait_until("QuakeCurtain takes the command", || {
                    panel.phase_ctrl.phase() == Phase::QuakeCurtain
                        && panel.quake.command_for_test() == cmd
                });
                assert!(panel.quake.run_stream());
            };
            let started_pid = || {
                wait_until("the stream's child starts", || {
                    panel.quake.stream_pid_for_test().is_some()
                });
                panel.quake.stream_pid_for_test().unwrap()
            };

            // Exercise flush-top QuakeCurtain: `[0, 0, R, R]` radii, ghost
            // completion, live CommandStream stdout/stderr, auto-kill on new
            // query, and auto-kill on Panel drop.
            panel.launcher.entry().set_text(">git st");
            wait_until("\">git st\" opens QuakeCurtain with a ghost", || {
                panel.phase_ctrl.phase() == Phase::QuakeCurtain
                    && panel.quake.ghost_for_test().is_some()
            });
            let card_r = f64::from(swaypplet_tokens::radius("card"));
            assert_eq!(
                panel.quake.glass_radius_for_test(),
                Some([0.0, 0.0, card_r, card_r])
            );
            assert!(panel.quake.accept_ghost());
            settle(30);

            panel
                .launcher
                .entry()
                .set_text(">echo phase4-out; echo phase4-err >&2");
            run_once_typed("echo phase4-out; echo phase4-err >&2");
            wait_until("stdout and stderr stream in", || {
                let streamed = panel.quake.buffer_text_for_test();
                streamed.contains("phase4-out") && streamed.contains("phase4-err")
            });

            // Start a long-running stream and verify a new query auto-kills it.
            panel.launcher.entry().set_text(">sleep 60");
            run_once_typed("sleep 60");
            let first_pid = started_pid();
            panel.launcher.entry().set_text(">sleep 60 # replaced");
            wait_until("a new query kills the stream before it", || {
                !swaypplet_base_core::process::is_alive(first_pid)
            });

            // Clear query back to Rest, verify PreviewGuard released cleanly,
            // then settle deferred section refreshes.
            panel.launcher.entry().set_text("");
            wait_until("an empty query rests", || {
                panel.phase_ctrl.phase() == Phase::Rest
            });
            settle(600);
            assert_eq!(panel.phase_ctrl.phase(), Phase::Rest);
            assert!(!swaypplet_ui::theme::is_preview_instant());
            assert_eq!(swaypplet_ambient::gamma::active_preview_kelvin(), None);

            // Also verify dropping Panel while inside GradingRail cleans up
            // PreviewGuard without leaking instant-preview state.
            panel.launcher.entry().set_text("night light");
            wait_until("\"night light\" opens GradingRail", || {
                panel.phase_ctrl.phase() == Phase::GradingRail
                    && swaypplet_ui::theme::is_preview_instant()
            });

            // And verify dropping Panel with an active QuakeCurtain stream
            // auto-kills the child process and frees every widget.
            panel.launcher.entry().set_text(">sleep 60");
            run_once_typed("sleep 60");
            assert!(!swaypplet_ui::theme::is_preview_instant());
            let dropped_pid = started_pid();

            let watched = swaypplet_ui::gtk_test::watch(panel.window());
            let watched_veil = panel
                .veil
                .window_for_test()
                .map(|w| swaypplet_ui::gtk_test::watch(&w));
            drop(panel);
            watched.assert_gone_within("the Helm", 10_000);
            if let Some(wv) = watched_veil {
                wv.assert_gone_within("the Helm veil", 10_000);
            }
            wait_until("dropping the Helm kills its stream", || {
                !swaypplet_base_core::process::is_alive(dropped_pid)
            });
            assert!(!swaypplet_ui::theme::is_preview_instant());
            assert_eq!(swaypplet_ambient::gamma::active_preview_kelvin(), None);
            assert_eq!(slots(&services), before, "the services' subscriptions");
        });
    }

    #[test]
    fn a_session_ender_asks_for_a_second_enter() {
        assert_eq!(
            confirm_text(false, "log out"),
            "Enter, then Enter again to confirm"
        );
        assert_eq!(
            confirm_text(true, "log out"),
            "Press Enter again to log out"
        );
        assert_eq!(
            confirm_text(true, "restart"),
            "Press Enter again to restart now"
        );
        assert_eq!(
            confirm_text(true, "shut down"),
            "Press Enter again to shut down now"
        );
        assert_eq!(ui::ARMED, std::time::Duration::from_secs(3));
    }

    #[test]
    fn layered_escape_unwinds_in_exact_order() {
        use Door::*;
        // 1. Disarm always comes first.
        assert_eq!(
            escape_step(true, true, Phase::Search, Typed, true),
            Step::Disarm
        );
        assert_eq!(
            escape_step(true, false, Phase::CinemaScope, Typed, true),
            Step::Disarm
        );
        // 2. Exit Docked Context Tray focus before clearing Search.
        assert_eq!(
            escape_step(false, true, Phase::Search, Typed, true),
            Step::ExitTray
        );
        // 3. CinemaScope unwinds back to Search.
        assert_eq!(
            escape_step(false, false, Phase::CinemaScope, Typed, true),
            Step::ExitCinemaScope
        );
        // 4. Outside-opened SpatialPage with empty query closes directly.
        assert_eq!(
            escape_step(false, false, Phase::SpatialPage, Outside, false),
            Step::Close
        );
        // 5. Typed/Pointer SpatialPage or any non-Rest search phase unwinds to Rest.
        assert_eq!(
            escape_step(false, false, Phase::SpatialPage, Typed, true),
            Step::BackToRest
        );
        assert_eq!(
            escape_step(false, false, Phase::SpatialPage, Pointer, false),
            Step::BackToRest
        );
        assert_eq!(
            escape_step(false, false, Phase::Search, Typed, true),
            Step::BackToRest
        );
        assert_eq!(
            escape_step(false, false, Phase::GradingRail, Typed, true),
            Step::BackToRest
        );
        // 6. Rest with empty query closes Helm.
        assert_eq!(
            escape_step(false, false, Phase::Rest, Typed, false),
            Step::Close
        );
    }

    #[test]
    fn duration_folding_only_emits_explicit_duration_rows_when_typed() {
        // Plain inhibitor queries fold into the single switch row (durations in tray).
        for q in ["no sleep", "caffeine", "no lock", "keep awake", "inhibit"] {
            assert!(
                !query_mentions_duration(q),
                "plain query {q:?} must fold duration rows"
            );
        }
        // Explicit duration queries still match directly for keyboard power-users.
        for q in [
            "no sleep for 1 hour",
            "no sleep for 1h",
            "no sleep 30m",
            "no sleep 30 min",
            "no lock for 2 hours",
            "caffeine 4h",
        ] {
            assert!(
                query_mentions_duration(q),
                "explicit duration query {q:?} must emit duration rows"
            );
        }
    }

    #[test]
    fn alt_digit_requires_alt_and_rejects_bare_digits() {
        use gtk4::gdk::{Key, ModifierType as M};
        assert_eq!(alt_digit(Key::_1, M::ALT_MASK), Some(0));
        assert_eq!(alt_digit(Key::_9, M::ALT_MASK), Some(8));
        assert_eq!(alt_digit(Key::KP_3, M::ALT_MASK), Some(2));
        // Bare digits must never fire (keeps arithmetic safe).
        assert_eq!(alt_digit(Key::_1, M::empty()), None);
        assert_eq!(alt_digit(Key::_2, M::CONTROL_MASK), None);
        assert_eq!(alt_digit(Key::_2, M::ALT_MASK | M::CONTROL_MASK), None);
    }

    #[test]
    fn only_plain_characters_go_to_the_field() {
        use gtk4::gdk::{Key, ModifierType as M};
        assert_eq!(typed_char(Key::a, M::empty()), Some('a'));
        assert_eq!(typed_char(Key::colon, M::SHIFT_MASK), Some(':'));
        assert_eq!(typed_char(Key::space, M::empty()), None);
        assert_eq!(typed_char(Key::Return, M::empty()), None);
        assert_eq!(typed_char(Key::Escape, M::empty()), None);
        assert_eq!(typed_char(Key::a, M::CONTROL_MASK), None);
        assert_eq!(typed_char(Key::Down, M::empty()), None);
    }

    #[test]
    fn prefixes_route_to_their_page_and_settings_is_not_a_page() {
        assert_eq!(resolve(":wifi"), Route::Deck("wifi"));
        assert_eq!(resolve(":vpn"), Route::Deck("wifi"));
        assert_eq!(resolve(":mic"), Route::Deck("audio"));
        assert_eq!(resolve(":notif"), Route::Deck("notifications"));
        assert_eq!(resolve(":quiet"), Route::Deck("notifications"));
        assert_eq!(resolve(":dnd"), Route::Deck("notifications"));
        assert_eq!(resolve(":shot"), Route::Pane("alerts"));
        assert_eq!(resolve(":capture"), Route::Pane("alerts"));
        assert_eq!(resolve(":glass"), Route::Pane("glass"));
        assert_eq!(resolve(":wallpaper"), Route::Pane("look"));
        assert_eq!(resolve(":sleep"), Route::Pane("idle"));
        assert_eq!(resolve(":settings"), Route::Settings);
        assert_eq!(resolve(":nothing"), Route::Unknown);
        assert!(matches!(resolve("firefox"), Route::Query(_)));
    }

    #[test]
    fn enter_opens_settings_only_for_its_own_prefixes() {
        assert_eq!(settings_open(resolve(":glass")), Some(Open::Pane("glass")));
        assert_eq!(settings_open(resolve(":pref")), Some(Open::Last));
        assert_eq!(settings_open(resolve(":wifi")), None);
        assert_eq!(settings_open(resolve("firefox")), None);
    }

    #[test]
    fn every_prefix_routes_to_its_own_page() {
        for page in &PAGES[..ROUTED] {
            for p in page.prefixes {
                assert_eq!(resolve(p), Route::Deck(page.name), "{p}");
            }
        }
        for (prefixes, pane) in swaypplet_settings::PANE_PREFIXES {
            for p in prefixes {
                assert_eq!(resolve(p), Route::Pane(pane), "{p}");
            }
        }
    }

    #[test]
    fn every_quick_search_result_opens_a_page() {
        for q in swaypplet_settings_kit::search::QUICK {
            assert!(
                matches!(resolve(q.prefix), Route::Deck(_)),
                "{} routes nowhere",
                q.prefix
            );
        }
    }

    #[test]
    fn no_prefix_is_claimed_by_two_pages() {
        let mut seen = std::collections::HashSet::new();
        for page in PAGES {
            for p in page.prefixes {
                assert!(seen.insert(*p), "{p} is claimed twice");
            }
        }
        for (prefixes, _) in swaypplet_settings::prefixes() {
            for p in prefixes {
                assert!(seen.insert(*p), "{p} is claimed by a page and a tab");
            }
        }
    }
}
