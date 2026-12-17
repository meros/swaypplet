//! Pilot's Helm: centered command cockpit and optical HUD fusing an instant
//! app launcher with glanceable telemetry pills, deep sub-sheet utility decks,
//! and flight action switches.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_launcher::route::{self, Route};
use swaypplet_launcher::{LauncherView, Ran};
use swaypplet_notifyd::store::NotificationStore;
use swaypplet_settings::Open;
use swaypplet_ui::anim;
use swaypplet_ui::shell::Surface;
use swaypplet_ui::ui::icons;
use swaypplet_ui::{
    ui,
    ui::{Kind, Text, Tone},
};
use swaypplet_widgets::backup::BackupSection;
use swaypplet_widgets::{
    audio::AudioSection, bluetooth::BluetoothSection, brightness::BrightnessSection,
    clipboard::ClipboardSection, display::DisplaySection, media::MediaSection,
    network::NetworkSection, notifications::NotificationsSection, power, power::PowerSection,
    tiles, users::UserSection,
};
// A page's default control (spec §4.1) and what Enter does there, if it
// acts on Enter at all.
use swaypplet_widgets::PageDefault;

/// What the Helm card asks for on a screen with room for it: a launcher's
/// width, room for the four switches at their natural widths on one line,
/// and the width it renders at, since no row wants more. The results list
/// is read at one glance and the card stands on the screen rather than
/// across it (macOS Control Center, Raycast). One strip of every control
/// on a card about 1300 px wide was the other answer the 2026-09
/// alternatives zoo rendered (docs/alternatives-zoo.html); the owner chose
/// this one.
///
/// One height per output (the fixed stage, docs/helm/spec.md §2.2): the
/// chrome around the deck stack is measured, and the stack gets a list's
/// room past its own minimum, 280 on an output at least 950 tall and 232
/// below it, never under 80; under 120 with full pads the card goes
/// compact. It does not change between search and a page, or while typing.
const HELM_CARD_SIZE: swaypplet_ui::shell::fit::CardSize = swaypplet_ui::shell::fit::CardSize {
    width: 800,
    height: swaypplet_ui::shell::fit::Height::Stage(swaypplet_ui::shell::fit::StageRule {
        list_full: 220,
        list_short: 176,
        short_below: 950,
        list_min: 80,
        compact_under: 120,
    }),
};

/// A page of the Helm: its stack name, its title (plain words, one heading
/// per sheet, R1-17) and the omnibox prefixes that open it as they are
/// typed. Settings' panes carry their own (`swaypplet_settings::PANE_PREFIXES`)
/// and open settings' own surface, read by the same router
/// (`swaypplet_launcher::route`), on Enter rather than as they are typed,
/// since that closes the Helm; `:set` alone opens it as it was. A bare `:`
/// lists all of them on the `prefixes` page, which is built from this table
/// so the list cannot go stale. The one registry of pages: the router, the
/// launcher's page rows, the prefix list and the page headers all read it.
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

/// Where `text` goes, against this card's pages and settings' panes.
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
/// Helm it builds: the Helm is dropped while it is closed, and a service
/// started per build would start its threads and bus connections again on
/// every open.
#[derive(Clone)]
pub struct HelmServices {
    pub audio: Rc<swaypplet_audio::AudioService>,
    pub bluetooth: Rc<swaypplet_devices::bluetooth::BluetoothService>,
    pub mpris: Rc<swaypplet_system::mpris::MprisService>,
    pub backup: Rc<swaypplet_system::backup::BackupStatusService>,
}

impl HelmServices {
    /// Start every one of them.
    pub fn start(audio: Rc<swaypplet_audio::AudioService>) -> Self {
        HelmServices {
            audio,
            bluetooth: swaypplet_devices::bluetooth::BluetoothService::start(),
            // Its own MPRIS connection, as the bar has: one D-Bus match
            // set, and the panel is not tied to any one bar.
            mpris: swaypplet_system::mpris::MprisService::start(),
            // Its own watcher: the panel outlives no bar process in
            // particular, and the status directory is two small files.
            backup: swaypplet_system::backup::BackupStatusService::start(),
        }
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
    /// Quick-strip toggle tiles (Night Light, Caffeine, etc.)
    tiles: RefCell<Vec<TileEntry>>,
    /// A typed log out, restart or shut down waiting for its second Enter,
    /// and until when (`ui::ARMED`).
    armed: std::cell::Cell<Option<(&'static str, std::time::Instant)>>,
    /// The DND tile and the store it shows, for its status on open.
    dnd: RefCell<Option<(ui::SplitTile, Rc<RefCell<NotificationStore>>)>>,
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
        for (btn, spec, status) in self.tiles.borrow().iter() {
            // Wi-Fi and Bluetooth follow their sections, which push.
            if follows_section(spec) {
                continue;
            }
            tiles::init_tile_state(btn, spec);
            if let Some(status) = status {
                tiles::refresh_status(status, spec);
            }
        }
        if let Some((dnd, store)) = self.dnd.borrow().as_ref() {
            let (on, text) = tiles::dnd_view(&store.borrow());
            dnd.toggle.set_active(on);
            ui::set_tile_status(dnd, &text);
        }
    }
}

// ── Panel (Pilot's Helm HUD) ──────────────────────────────────────────────────

pub struct Panel {
    /// The layer surface, built by the caller (`app::panel_surface`): its
    /// root is the full-screen backdrop, its card the Helm.
    surface: Surface,
    sections: Rc<Sections>,
    launcher: Rc<LauncherView>,
    on_settings: OnSettings,
    /// When the surface last began to open: a page switch inside its
    /// entrance gets no settle of its own.
    opened: Rc<std::cell::Cell<Option<std::time::Instant>>>,
    pager: Rc<Pager>,
    now_playing: Rc<swaypplet_widgets::media::NowPlayingLine>,
}

/// How far a page's content settles from (spec §8).
const PAGE_SETTLE: f64 = 8.0;

impl Panel {
    pub fn new(
        surface: Surface,
        store: Rc<RefCell<NotificationStore>>,
        services: &HelmServices,
        on_settings: OnSettings,
    ) -> Self {
        let audio_service = services.audio.clone();
        let window = surface.window().clone();

        // ── Backdrop (full-screen transparent click-catcher) ────────────────
        // The Surface's root, which carries the design system's base type
        // and colour (on the window's child, not the window: the GTK theme's
        // `window.background` outranks a class on the window node).
        let backdrop = surface.root().clone();
        backdrop.set_hexpand(true);
        backdrop.set_vexpand(true);

        // ── Top spacer (positions Helm at the optical foveal sweet spot ~25-28%) ──
        // Height and the card's width both come from
        // swaypplet_ui::shell::fit::install_monitor_fit below, against the output the
        // window lands on.
        let top_spacer = ui::vbox(0);
        backdrop.prepend(&top_spacer);

        // ── Root container (the floating glass Helm card) ─────────────────────
        let root = surface.card().clone();
        root.set_halign(gtk4::Align::Center);
        root.set_valign(gtk4::Align::Start);
        root.add_css_class("helm-card");

        // ── Build sections ───────────────────────────────────────────────────
        let audio = AudioSection::new(audio_service.clone());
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

        let launcher = Rc::new(LauncherView::new());
        // The pages this card routes to, for the launcher to offer by name.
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

        // ── The stage (docs/helm/spec.md §4, §8) ──────────────────────────────
        // Search (the results, the deck under them) or a page, under the
        // field. A page takes the whole stage: the results and the deck go
        // until Esc. The switch is one frame; what moves is an 8 px settle
        // of the stage's content (below), never a crossfade, which would
        // fade the fills.
        let deck_stack = gtk4::Stack::new();
        deck_stack.set_transition_type(gtk4::StackTransitionType::None);
        deck_stack.set_hhomogeneous(true);
        deck_stack.set_vhomogeneous(true);
        deck_stack.add_css_class("helm-deck-stack");

        let search_page = ui::vbox(0);
        search_page.add_css_class("helm-launcher-stage");
        launcher.widget().set_vexpand(true);
        search_page.append(launcher.widget());
        deck_stack.add_named(&search_page, Some("launcher"));

        // The field stands above the stage, whatever the stage shows.
        let field = launcher.detach_entry();
        field.add_css_class("helm-field");
        field.set_placeholder_text(Some(FIELD_PLACEHOLDER));

        // Every door into a page, and every way back, goes through here.
        let pager = Rc::new(Pager {
            stack: deck_stack.clone(),
            entry: field.clone(),
            door: std::cell::Cell::new(Door::Typed),
            quiet: std::cell::Cell::new(false),
            marked: RefCell::default(),
            defaults: RefCell::default(),
            backs: RefCell::default(),
        });
        PAGER.with(|p| *p.borrow_mut() = Rc::downgrade(&pager));
        let return_to_search = {
            let pager = pager.clone();
            Rc::new(move || pager.back())
        };

        // The pages, from the one registry.
        let power_container = ui::vbox(4);
        // The session's enders first: what the page is for (R1-7).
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
            let ret = return_to_search.clone();
            let (sheet, back) = build_page(page.title, &content, move || ret());
            pager.backs.borrow_mut().push((page.name, back));
            deck_stack.add_named(&sheet, Some(page.name));
        }

        // ── Levels: volume and brightness, in the band under the tiles ───────
        let levels = build_levels(&audio_service, &audio, &brightness, &deck_stack);

        // ── Bottom Action Flight Deck ─────────────────────────────────────────
        // Each deck tile is kept beside its spec so `refresh` can re-read it
        // when the menu opens.
        let FlightDeck {
            root: flight_deck,
            fold,
            narrow,
            tiles: tile_pairs,
            dnd: dnd_tile,
        } = build_flight_deck(
            &window,
            &store,
            &deck_stack,
            &on_settings,
            &levels,
            &network,
            &bluetooth,
        );

        // The deck belongs to search: a page takes its room too.
        // The Now-playing line over the tiles, latched per open (spec §3.3);
        // the stage's height is fixed, so it is taken from the list.
        let now_playing = {
            let stack = deck_stack.clone();
            media.now_playing_line(move || flip(&stack, "media"))
        };
        now_playing.root.set_margin_top(swaypplet_tokens::space(3));
        now_playing.root.set_margin_bottom(0);
        search_page.append(&now_playing.root);
        {
            let np = now_playing.clone();
            window.connect_unmap(move |_| np.release());
        }
        search_page.append(&flight_deck);
        let foot = Rc::new(Foot::new());
        search_page.append(&foot.root);

        // The settle: the stage's content arrives 8 px off and comes to
        // rest, forward from below on `enter`, back from above on `exit`
        // (spec §8). Clipped, so the 8 px never draws over the field. None
        // while the surface itself is entering: its 24 px rise is enough.
        let settle = anim::SlideBin::new();
        settle.set_child(&deck_stack);
        settle.set_overflow(gtk4::Overflow::Hidden);
        let opened: Rc<std::cell::Cell<Option<std::time::Instant>>> = Rc::default();
        {
            let (settle, opened) = (settle.clone(), opened.clone());
            let was = Rc::new(RefCell::new(Some("launcher".to_string())));
            deck_stack.connect_visible_child_name_notify(move |stack| {
                let now = stack.visible_child_name().map(|n| n.to_string());
                let before = was.replace(now.clone());
                if before == now {
                    return;
                }
                let entering = opened.get().is_some_and(|t| {
                    t.elapsed().as_secs_f64() * 1000.0 < anim::ms(swaypplet_tokens::motion::ENTER)
                });
                log::debug!(
                    "helm: page {before:?} → {now:?}{}",
                    if entering {
                        " (entering: no settle)"
                    } else {
                        ""
                    }
                );
                if entering {
                    settle.jump_to(0.0);
                    return;
                }
                if now.as_deref() == Some("launcher") {
                    settle.jump_to(-PAGE_SETTLE);
                    settle.slide_to_with(0.0, swaypplet_tokens::motion::EXIT, anim::accelerate);
                } else {
                    settle.jump_to(PAGE_SETTLE);
                    settle.slide_to_with(0.0, swaypplet_tokens::motion::ENTER, anim::decelerate);
                }
            });
        }

        // ── Assemble Content ─────────────────────────────────────────────────
        let content = ui::vbox(0);
        content.append(&field);
        content.append(&settle);
        root.append(&content);

        // `root`, not the slide bin around it, is what carries the size
        // request: the bin lays its child out with a BinLayout, so a request
        // on the bin would be overridden by the child's own.
        //
        // The deck stack is the stage: the fit gives it one height per
        // output, and every list on it scrolls inside that from a small
        // minimum, so no page can make the card grow.
        launcher.scroller().set_min_content_height(0);
        // Compact (spec §2.4, R2-5): the foot and the Now-playing line go;
        // at rest every control stays on screen, and while a query is typed
        // the band (levels and actions) gives its room to the results,
        // closing the durations fold first. Set as widget properties, from
        // inside the fit's measurement (`StageFit`).
        let is_compact = Rc::new(std::cell::Cell::new(false));
        let band_for_query: Rc<dyn Fn()> = {
            let (is_compact, fold, entry) = (is_compact.clone(), fold.clone(), field.clone());
            let typed = Rc::new(std::cell::Cell::new(false));
            Rc::new(move || {
                let now = is_compact.get() && !entry.text().is_empty();
                // Only on empty ↔ non-empty: one change per query, not per key.
                if typed.replace(now) == now && fold.root.is_visible() != now {
                    return;
                }
                if now {
                    fold.close();
                }
                fold.root.set_visible(!now);
            })
        };
        {
            let b = band_for_query.clone();
            field.connect_changed(move |_| b());
        }
        let compact = {
            let (is_compact, foot, np, band) = (
                is_compact.clone(),
                foot.clone(),
                now_playing.clone(),
                band_for_query.clone(),
            );
            move |c: bool| {
                is_compact.set(c);
                foot.root.set_visible(!c);
                np.set_allowed(!c);
                band();
            }
        };
        deck_stack.set_vexpand(false);
        swaypplet_ui::shell::fit::install_monitor_fit(
            &window,
            &top_spacer,
            &root,
            HELM_CARD_SIZE,
            Some(Rc::new(move |fit: swaypplet_ui::shell::fit::StageFit| {
                narrow(fit.narrow);
                compact(fit.compact);
            })),
            swaypplet_ui::shell::fit::Part::Stage(deck_stack.upcast_ref()),
        );

        // Enter/exit transition for the glass menu: fast pane tint,
        // full-length content fade, the short settle the Surface was built
        // with (motion on glass, anim.rs).
        surface.set_content(&content);

        // Shared dismiss path: fade the menu out, then unmap.
        let hide_menu = {
            let surface = surface.clone();
            Rc::new(move || surface.hide())
        };
        // A notification clicked through to its sender takes the panel away.
        notifications.set_on_activate(hide_menu.clone());

        // ── Prefix routing from Omnibox ──────────────────────────────────────
        {
            let deck_stack_c = deck_stack.clone();
            let network_c = network.clone();
            let pager = pager.clone();
            launcher.entry().connect_search_changed(move |entry| {
                // The field changed by this code (a door clearing it) is
                // not typing; anything else makes the door Typed (R3-12).
                if pager.quiet.get() {
                    return;
                }
                match resolve(&entry.text()) {
                    Route::Prefixes => pager.show("prefixes", Door::Typed),
                    Route::Deck(page) => {
                        if deck_stack_c.visible_child_name().as_deref() == Some(page)
                            && pager.door.get() == Door::Typed
                        {
                            return;
                        }
                        if page == "wifi" {
                            network_c.trigger_scan();
                        }
                        pager.show(page, Door::Typed);
                    }
                    Route::Query(_)
                        if deck_stack_c.visible_child_name().as_deref() != Some("launcher") =>
                    {
                        pager.to_search();
                    }
                    // A settings prefix waits for Enter; an unknown one
                    // leaves the page as it is.
                    _ => {}
                }
            });
        }

        // ── A settings prefix, on Enter ──────────────────────────────────────
        // Taken before the selected row, which for `:capture` would be the
        // region shot its synonym matches, and for `:set` an app.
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

        // ── Arrange displays… on the displays page ───────────────────────────
        {
            let on_settings = on_settings.clone();
            display.set_on_arrange(move || on_settings(Open::Pane("displays")));
        }

        // ── Settings rows and pages from the launcher ────────────────────────
        {
            let on_settings = on_settings.clone();
            let entry = launcher.entry().clone();
            launcher.set_on_setting(move |id| open_setting(&on_settings, &entry, id));
        }

        // ── Launcher activation + Esc hide the menu / return to search ───────
        {
            let hide = hide_menu.clone();
            launcher.set_on_activate(move || hide());
        }

        // ── Backdrop click → dismiss ─────────────────────────────────────────
        // A hit test rather than a claiming gesture on the card, which can
        // starve the controls inside it (see Surface::connect_backdrop_click).
        {
            let hide = hide_menu.clone();
            surface.connect_backdrop_click(move || hide());
        }

        // ── Sections bundle ──────────────────────────────────────────────────
        let sections = Rc::new(Sections {
            audio,
            brightness,
            network,
            bluetooth,
            display,
            media,
            notifications,
            clipboard,
            power,
            users,
            backup,
            tiles: RefCell::new(tile_pairs),
            armed: std::cell::Cell::new(None),
            dnd: RefCell::new(Some((dnd_tile, store.clone()))),
        });

        // ── Keys ─────────────────────────────────────────────────────────────
        install_keys(
            &window,
            &launcher,
            &pager,
            &sections,
            &fold,
            hide_menu.clone(),
        );

        // The foot's hints follow focus, the selected row and the page.
        {
            let update: Rc<dyn Fn()> = {
                let (foot, pager) = (foot.clone(), pager.clone());
                let window = window.clone();
                let selected = Rc::new(std::cell::Cell::new(None::<swaypplet_launcher::Selected>));
                let sel = selected.clone();
                let update = Rc::new(move || {
                    let focus = gtk4::prelude::GtkWindowExt::focus(&window);
                    foot.show(spot(&pager, focus.as_ref(), sel.get()));
                });
                {
                    let update = update.clone();
                    launcher.set_on_selection(move |s| {
                        selected.set(s);
                        update();
                    });
                }
                update
            };
            let u = update.clone();
            window.connect_focus_widget_notify(move |_| u());
            let u = update.clone();
            deck_stack.connect_visible_child_name_notify(move |_| u());
            let u = update.clone();
            launcher.entry().connect_changed(move |_| u());
        }

        // Each page's default control (spec §4.1).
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
                    // No mode to choose: focus stays in the field.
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

        // ── What the deck does, by name: "no sleep", "dnd", "lock" ───────────
        {
            let list = {
                let weak = Rc::downgrade(&sections);
                move || weak.upgrade().map(|s| deck_actions(&s)).unwrap_or_default()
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
            now_playing,
        }
    }

    pub fn window(&self) -> &gtk4::Window {
        self.surface.window()
    }

    /// Run `f` once the next hide has finished: the app drops a Helm that
    /// stays closed (`Surface::connect_hidden`).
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
            self.surface.hide();
        } else {
            self.opened.set(Some(std::time::Instant::now()));
            self.now_playing.latch();
            self.pager.to_search();
            self.launcher.reset();
            // Pinned where it opens, so an output coming or going (an extra
            // screen for a cast) cannot move it (`Surface::show_on_focused_output`).
            self.surface.show_on_focused_output();
            self.launcher.focus_entry();
            // Harness hook: the nested session in dev/render.sh has no
            // keyboard, so `SWAYPPLET_PANEL_QUERY` types an omnibox prefix
            // (":wifi") on open, for a shot of that sub-sheet.
            // `SWAYPPLET_PANEL_DOOR=outside::disp` (or `pointer::wifi`)
            // opens on that page through that door instead, the way the
            // bar's glyph or a chevron would.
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
                // `SWAYPPLET_PANEL_ACTIVATE=1` then presses Enter 1.5 s
                // later, or that many milliseconds after opening when it is
                // a larger number: a result opened, a settings row among
                // them, or settings itself for a settings prefix, timed to
                // land between the harness's shots.
                if let Ok(v) = std::env::var("SWAYPPLET_PANEL_ACTIVATE")
                    && !v.is_empty()
                {
                    let ms = v.parse::<u64>().ok().filter(|ms| *ms > 1).unwrap_or(1800);
                    // Through Enter's own path, so a shot of it is a test of
                    // it: the hook once opened settings by itself, and a
                    // settings prefix that Enter never reached looked fine.
                    let launcher = self.launcher.clone();
                    glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
                        launcher.press_enter()
                    });
                }
            }
            // The section reads land as widget churn (sysfs, clipboard rows,
            // wallpaper rescans, eight worker threads); measured on open they
            // cost 2-11 ms on the main thread right where the fade needs the
            // frame clock, and the elephant rebuild collides with them. Run
            // them once the enter transition is over.
            let sections = self.sections.clone();
            let pager = self.pager.clone();
            glib::timeout_add_local_once(
                std::time::Duration::from_millis(
                    (anim::ms(swaypplet_tokens::motion::ENTER) + 60.0) as u64,
                ),
                move || {
                    sections.refresh();
                    pager.remark();
                },
            );
        }
    }

    /// Open on the notification centre: the quiet summary card's click
    /// (`swaypplet_notifyd::context`).
    pub fn show_notifications(&self) {
        if !(self.surface.is_shown() && self.surface.window().is_visible()) {
            self.toggle();
        }
        // An outside door: the page as it is, the field empty with the
        // ghost, and Esc closing the Helm (R2-13).
        self.pager.show("notifications", Door::Outside);
    }

    /// Open what a launcher result names (`swaypplet_settings_kit::search`):
    /// a settings row in settings, or a Helm page, opening the Helm first.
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
        // An outside door: no text typed (R2-13).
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
    /// The Helm goes with its last handle, window and tree, even though
    /// its handlers hold one another (`Surface::teardown`).
    fn drop(&mut self) {
        self.surface.teardown();
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// A launcher result that opens something: a settings pane or row, in
/// settings; a Helm page by its prefix, which the omnibox routes like a
/// typed one.
fn open_setting(on_settings: &OnSettings, entry: &gtk4::SearchEntry, id: &str) {
    if let Some(text) = id.strip_prefix('?') {
        // Settings, searching for `text` (a way forward, when nothing
        // matched).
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

/// Every prefix the omnibox knows, one row per page, from the same tables
/// the router reads.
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
        // The page first, in a fixed gutter, because that is what the list
        // is scanned by; what you type for it beside it, in the mono keys
        // are set in, a level quieter, wrapping where a page has many.
        let page = ui::text(&title, Text::Body, Tone::Fg);
        page.set_width_chars(22);
        page.set_xalign(0.0);
        page.set_valign(gtk4::Align::Start);
        let keys = ui::text(&prefixes, Text::Label, Tone::Muted);
        swaypplet_ui::ui::set_mono(&keys, true);
        keys.set_hexpand(true);
        keys.set_wrap(true);
        keys.set_valign(gtk4::Align::Start);
        row.append(&page);
        row.append(&keys);
        list.append(&row);
    }
    list
}

/// A page: its header (Back with its key, the title at 18/600) over its
/// content, which scrolls from nothing inside the stage.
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

    // From nothing: the stage's height is the fit's, and the page scrolls
    // inside it.
    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_width(false)
        .vexpand(true)
        .min_content_height(0)
        .child(content)
        .build();
    // Rows dissolve into the card where the page runs on, rather than being
    // cut by the stage's straight edge above the card's round corners.
    container.append(&ui::scroll_fade(&scroller));

    (container, back_btn)
}

/// Flip the deck between `page` and the launcher, and say whether it is now
/// on `page`.
/// One deck tile the panel re-reads on open: its toggle, its spec, and its
/// status line when it has one.
type TileEntry = (gtk4::ToggleButton, tiles::TileSpec, Option<gtk4::Label>);

/// The inhibitor a deck spec switches, if it is one.
fn inhibitor_of(spec: &tiles::TileSpec) -> Option<swaypplet_system::inhibit::Inhibitor> {
    swaypplet_system::inhibit::Inhibitor::ALL
        .into_iter()
        .find(|w| w.label() == spec.label)
}

/// Put a built split tile on the deck (through `add`, the strip's or the
/// grid's own append) and in the refresh list.
fn push_tile(
    tile: ui::SplitTile,
    spec: tiles::TileSpec,
    tile_pairs: &mut Vec<TileEntry>,
    add: &dyn Fn(&gtk4::Box),
) {
    if !follows_section(&spec) {
        tiles::init_tile_state(&tile.toggle, &spec);
        tiles::refresh_status(&tile.status, &spec);
    }
    add(&tile.root);
    tile_pairs.push((tile.toggle, spec, Some(tile.status)));
}

/// A pointer door: show `page`, or, pressed again, go back to search.
fn flip(stack: &gtk4::Stack, page: &str) {
    let shown = PAGER.with(|p| {
        p.borrow()
            .upgrade()
            .map(|pager| pager.show(page, Door::Pointer))
            .is_some()
    });
    if !shown {
        stack.set_visible_child_name(page);
    }
}

/// The Helm's deck as [`build_flight_deck`] hands it over.
struct FlightDeck {
    root: gtk4::Box,
    fold: Rc<tiles::DurationFold>,
    /// Lays the actions out for a narrow card, or back.
    narrow: Rc<dyn Fn(bool)>,
    /// Each deck tile beside its spec, for `refresh` to re-read on open.
    tiles: Vec<TileEntry>,
    /// The Quiet split tile, which follows the notification store.
    dnd: ui::SplitTile,
}

fn build_flight_deck(
    window: &gtk4::Window,
    store: &Rc<RefCell<NotificationStore>>,
    deck_stack: &gtk4::Stack,
    on_settings: &OnSettings,
    levels: &gtk4::Box,
    network: &NetworkSection,
    bluetooth: &Rc<BluetoothSection>,
) -> FlightDeck {
    let mut tile_pairs: Vec<TileEntry> = Vec::new();
    // The switches: one line of the grid, at equal widths; the actions and
    // the session take the next.
    // Six split tiles, 3 × 2 at equal widths (spec §3.4): Wi-Fi,
    // Bluetooth, Night Light; No Sleep, No Lock, Quiet.
    let switches = gtk4::Grid::new();
    switches.set_column_homogeneous(true);
    switches.set_row_spacing(swaypplet_tokens::space(3) as u32);
    switches.set_column_spacing(swaypplet_tokens::space(3) as u32);
    switches.set_hexpand(true);
    switches.add_css_class("deck-switches");
    let add_switch: Box<dyn Fn(&gtk4::Box)> = {
        let switches = switches.clone();
        let next = std::cell::Cell::new(0);
        Box::new(move |w| {
            let n = next.get();
            switches.attach(w, n % 3, n / 3, 1, 1);
            next.set(n + 1);
        })
    };

    // Wi-Fi and Bluetooth: the body switches the radio, the chevron opens
    // the page, the status line comes from the section (always live for
    // Bluetooth; for Wi-Fi while the Helm is shown, R3-11).
    {
        let spec = tiles::wifi_spec();
        let (stack, net) = (deck_stack.clone(), network.clone());
        let tile = tiles::build_split(&spec, move |_| {
            net.trigger_scan();
            flip(&stack, "wifi");
        });
        ui::set_detail(&tile, ui::Detail::Page("Wi-Fi & network"));
        let (status, body) = (tile.status.clone(), tile.toggle.clone());
        network.connect_tile_status(move |text, on| tile_follow("Wi-Fi", &body, &status, text, on));
        push_tile(tile, spec, &mut tile_pairs, &add_switch);
    }
    {
        let spec = tiles::bluetooth_spec();
        let stack = deck_stack.clone();
        let tile = tiles::build_split(&spec, move |_| flip(&stack, "bluetooth"));
        ui::set_detail(&tile, ui::Detail::Page("Bluetooth"));
        let (status, body) = (tile.status.clone(), tile.toggle.clone());
        bluetooth.connect_tile_status(move |text, on| {
            tile_follow("Bluetooth", &body, &status, text, on)
        });
        push_tile(tile, spec, &mut tile_pairs, &add_switch);
    }

    // The durations for the timed switches fold out under the deck; one
    // fold, shared by both (`tiles::DurationFold`).
    let fold = tiles::DurationFold::new();
    {
        // Folded away whenever the panel closes, so it never reopens stale.
        let fold = fold.clone();
        window.connect_unmap(move |_| fold.close());
    }
    {
        // The Wi-Fi tile's status needs the network watch while the Helm is
        // up, and nothing at rest (R3-11).
        let n = network.clone();
        window.connect_map(move |_| n.set_helm_shown(true));
        let n = network.clone();
        window.connect_unmap(move |_| n.set_helm_shown(false));
    }

    // Night Light + the session inhibitors, in the order tiles.rs gives
    // them, as split tiles: the body toggles, the chevron opens the detail
    // (the display page; a duration for the inhibitors), and the line under
    // the name says why the tile is in its state.
    for spec in tiles::deck_specs() {
        let detail: Box<dyn Fn(&gtk4::Button)> = match inhibitor_of(&spec) {
            Some(which) => {
                let entry: Rc<RefCell<Option<(gtk4::ToggleButton, gtk4::Label)>>> = Rc::default();
                let tile = {
                    let entry = entry.clone();
                    let spec_c = spec.clone();
                    let fold = fold.clone();
                    tiles::build_split(&spec, move |anchor| {
                        let entry = entry.clone();
                        let spec_c = spec_c.clone();
                        fold.toggle(anchor, which, move |ok| {
                            if let (true, Some((toggle, status))) = (ok, entry.borrow().as_ref()) {
                                toggle.set_active(true);
                                tiles::refresh_status(status, &spec_c);
                            }
                        });
                    })
                };
                *entry.borrow_mut() = Some((tile.toggle.clone(), tile.status.clone()));
                ui::set_detail(&tile, ui::Detail::Fold);
                // Harness hook: `SWAYPPLET_PANEL_FOLD=no-sleep` opens that
                // switch's durations once the panel is up, for a shot of the
                // fold (the nested session has no pointer).
                // "No Sleep" or "no-sleep": the dash form keeps a space out
                // of dev/render-all.sh's env field.
                let asked = std::env::var("SWAYPPLET_PANEL_FOLD")
                    .map(|v| v.replace('-', " "))
                    .unwrap_or_default();
                if asked.eq_ignore_ascii_case(which.label()) {
                    let detail = tile.detail.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(600),
                        move || {
                            detail.emit_clicked();
                        },
                    );
                }
                push_tile(tile, spec, &mut tile_pairs, &add_switch);
                continue;
            }
            // Night Light: the chevron is how warm, which is a setting; the
            // body is on or off.
            None => {
                let on_settings = on_settings.clone();
                let warmth = swaypplet_settings_kit::search::Target::Row(
                    "look",
                    "Night light",
                    "Night warmth",
                )
                .id();
                Box::new(move |_: &gtk4::Button| on_settings(Open::Row(warmth.clone())))
            }
        };
        let tile = tiles::build_split(&spec, detail);
        ui::set_detail(&tile, ui::Detail::Leave("Night Light"));
        push_tile(tile, spec, &mut tile_pairs, &add_switch);
    }

    // DND: the chevron opens the notification centre.
    let dnd = {
        let stack_c = deck_stack.clone();
        tiles::build_dnd_split(store.clone(), move |_| {
            flip(&stack_c, "notifications");
        })
    };
    ui::set_detail(&dnd, ui::Detail::Page("Notifications"));
    add_switch(&dnd.root);

    // The actions line (spec §3.6): quiet verbs, no fill strip. Left: the
    // three shots and Clipboard ›; right: Settings ↗, Lock and Power ›.
    // The shots and Lock hide the Helm in one frame (§7.4); the session's
    // enders live on the Power page (R1-7).
    let actions = ui::hbox(1);
    actions.set_valign(gtk4::Align::Center);
    let shot_verb = |glyph: &str, label: &str, kind| {
        let window = window.clone();
        let store = store.clone();
        let b = verb_button(glyph, label, None);
        b.connect_clicked(move |_| {
            window.set_visible(false);
            shot(&window, &store, kind);
        });
        b
    };
    actions.append(&shot_verb(
        "󰄀",
        "Screenshot",
        swaypplet_screenshot::screenshot::Shot::Region,
    ));
    actions.append(&shot_verb(
        "󰏘",
        "Pick colour",
        swaypplet_screenshot::screenshot::Shot::Pick,
    ));
    actions.append(&shot_verb(
        "󰑋",
        "Record",
        swaypplet_screenshot::screenshot::Shot::Record,
    ));
    let clip = verb_button("󰅍", "Clipboard", Some("›"));
    {
        let stack_c = deck_stack.clone();
        clip.connect_clicked(move |_| flip(&stack_c, "clipboard"));
    }
    actions.append(&clip);

    let session = ui::hbox(1);
    session.set_valign(gtk4::Align::Center);
    let settings_btn = verb_button("󰒓", "Settings", Some("↗"));
    {
        let on_settings = on_settings.clone();
        settings_btn.connect_clicked(move |_| on_settings(Open::Last));
    }
    session.append(&settings_btn);
    let lock = verb_button("󰌾", "Lock", None);
    {
        let window = window.clone();
        lock.connect_clicked(move |_| {
            window.set_visible(false);
            swaypplet_system::session::Session::Lock.run();
        });
    }
    session.append(&lock);
    let power_btn = verb_button("󰐥", "Power", Some("›"));
    {
        let stack_c = deck_stack.clone();
        power_btn.connect_clicked(move |_| flip(&stack_c, "power"));
    }
    session.append(&power_btn);

    let spacer = ui::hbox(0);
    spacer.set_hexpand(true);

    // The tiles, then the band: the levels, then the actions left and the
    // session right. The durations fold slides over the band, not under
    // the deck, so the card keeps its height (spec §3.8).
    let deck = ui::vbox(3);
    deck.append(&switches);
    let band = ui::vbox(3);
    band.append(levels);
    let second = ui::hbox(3);
    second.append(&actions);
    second.append(&spacer);
    second.append(&session);
    band.append(&second);
    fold.set_band(&band);
    deck.append(&fold.root);
    deck.set_hexpand(true);
    deck.add_css_class("helm-action-deck");
    // Under 720 the actions take two lines, the left group then the right;
    // nothing becomes an icon (R2-15). The fit says when (`StageFit`).
    let narrow: Rc<dyn Fn(bool)> = Rc::new(move |narrow| {
        second.set_orientation(if narrow {
            gtk4::Orientation::Vertical
        } else {
            gtk4::Orientation::Horizontal
        });
        spacer.set_visible(!narrow);
        session.set_halign(if narrow {
            gtk4::Align::End
        } else {
            gtk4::Align::Fill
        });
    });
    FlightDeck {
        root: deck,
        fold,
        narrow,
        tiles: tile_pairs,
        dnd,
    }
}

/// Where focus is, for the foot's hints (spec §3.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    /// The field, empty, on search.
    Rest,
    /// The field with a query; the selected row's offer.
    Results { windows: bool },
    /// The field, on a page it typed.
    PageTyped,
    /// A control on a page; reached from outside or not.
    Page { outside: bool },
    /// The tiles, the levels or the actions.
    Controls,
}

/// The foot's hints for `spot`: at most four key and word pairs. At rest
/// only two, `:` pages and `Ctrl ↓` controls (R2-2); Tab only where it does
/// something, an app with a window open (R3-14).
fn foot_hints(spot: Spot) -> Vec<(&'static str, &'static str)> {
    match spot {
        Spot::Rest => vec![(":", "pages"), ("Ctrl ↓", "controls")],
        Spot::Results { windows } => {
            let mut h = vec![("↵", "open")];
            if windows {
                h.push(("Tab", "windows"));
            }
            h.push(("Ctrl ↓", "controls"));
            h.push(("Esc", "close"));
            h
        }
        Spot::PageTyped => vec![("↓", "into the page"), ("Esc", "back")],
        Spot::Page { outside } => vec![
            ("Tab", "next"),
            ("Esc", if outside { "close" } else { "back" }),
        ],
        Spot::Controls => vec![("↵", "toggle"), ("F6", "search"), ("Esc", "close")],
    }
}

/// Where `focus` is, from what the pager and the field say.
fn spot(
    pager: &Pager,
    focus: Option<&gtk4::Widget>,
    selected: Option<swaypplet_launcher::Selected>,
) -> Spot {
    let in_field = focus.is_some_and(|f| {
        f.is_ancestor(&pager.entry) || f == pager.entry.upcast_ref::<gtk4::Widget>()
    });
    match (pager.page(), in_field) {
        (Some(_), true) => Spot::PageTyped,
        (Some(_), false) => Spot::Page {
            outside: pager.door.get() == Door::Outside,
        },
        (None, true) if pager.entry.text().is_empty() => Spot::Rest,
        (None, true) => Spot::Results {
            windows: selected.is_some_and(|s| s.windows),
        },
        (None, false) => Spot::Controls,
    }
}

/// The foot (spec §3.7): one quiet status line on the left, and up to four
/// hints on the right from a fixed pool of caps that only change label.
struct Foot {
    root: gtk4::Box,
    status: gtk4::Label,
    slots: Vec<(gtk4::Box, gtk4::Label, gtk4::Label)>,
    shown: std::cell::Cell<Option<Spot>>,
}

impl Foot {
    fn new() -> Self {
        let root = ui::hbox(4);
        root.set_margin_top(swaypplet_tokens::space(3));
        root.set_margin_start(swaypplet_tokens::space(2));
        root.set_margin_end(swaypplet_tokens::space(2));
        root.set_halign(gtk4::Align::Center);
        let status = ui::text("", Text::Caption, Tone::Faint);
        status.set_hexpand(true);
        status.set_xalign(0.0);
        status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        status.set_visible(false);
        root.append(&status);
        let slots = (0..4)
            .map(|_| {
                let slot = ui::hbox(2);
                let cap = ui::key_quiet("");
                let word = ui::text("", Text::Caption, Tone::Faint);
                slot.append(&cap);
                slot.append(&word);
                root.append(&slot);
                (slot, cap, word)
            })
            .collect();
        let foot = Foot {
            root,
            status,
            slots,
            shown: std::cell::Cell::new(None),
        };
        foot.show(Spot::Rest);
        foot
    }

    /// The hints for `spot`, touching only what changed.
    fn show(&self, spot: Spot) {
        if self.shown.replace(Some(spot)) == Some(spot) {
            return;
        }
        let hints = foot_hints(spot);
        for (i, (slot, cap, word)) in self.slots.iter().enumerate() {
            match hints.get(i) {
                Some((k, w)) => {
                    if cap.label() != *k {
                        cap.set_label(k);
                    }
                    if word.label() != *w {
                        word.set_label(w);
                    }
                    slot.set_visible(true);
                }
                None => slot.set_visible(false),
            }
        }
    }

    /// The quiet line on the left: empty centers the hints cleanly at the
    /// foot of the card; non-empty shows status left and hints right.
    #[allow(dead_code)]
    fn set_status(&self, text: &str) {
        self.status.set_label(text);
        let has_status = !text.is_empty();
        self.status.set_visible(has_status);
        self.root.set_halign(if has_status {
            gtk4::Align::Fill
        } else {
            gtk4::Align::Center
        });
    }
}

/// A quiet verb on the actions line (spec §3.6): a faint glyph and a quiet
/// regular-weight word at label size, lifting to ink on hover, with `trail`
/// (› a page, ↗ leaves the card) after.
fn verb_button(glyph: &str, label: &str, trail: Option<&str>) -> gtk4::Button {
    let line = ui::hbox(2);
    let g = gtk4::Label::new(Some(glyph));
    ui::glyph::adopt(&g, Text::Body, Tone::Faint);
    line.append(&g);
    line.append(&ui::text(label, Text::Label, Tone::Fg));
    if let Some(t) = trail {
        line.append(&ui::text(t, Text::Caption, Tone::Faint));
    }
    let btn = ui::button_with(
        ui::Face::Child(line.upcast_ref()),
        Kind::Flat,
        ui::Size::Small,
    );
    ui::set_quiet(&btn, true);
    btn
}

/// The band's levels (spec §3.5): volume (its glyph mutes, its chevron
/// opens Sound) and brightness (an inert sun, its chevron opens Displays),
/// side by side at equal widths, each on its page's adjustment so the page
/// sliders and the OSD keys move them too. Without a backlight the
/// brightness slider gives way to "No backlight"; its chevron stays.
fn build_levels(
    service: &Rc<swaypplet_audio::AudioService>,
    audio: &AudioSection,
    brightness: &BrightnessSection,
    stack: &gtk4::Stack,
) -> gtk4::Box {
    let row = ui::hbox(3);
    row.set_homogeneous(true);

    // ── Volume ──
    let speaker = gtk4::Label::new(Some(icons::SPEAKER_HIGH));
    ui::glyph::adopt(&speaker, Text::TitleSm, Tone::Muted);
    let mute = ui::button_with(
        ui::Face::Icon {
            child: speaker.upcast_ref(),
            tooltip: "Mute",
        },
        Kind::Flat,
        ui::Size::Small,
    );
    ui::set_quiet(&mute, true);
    mute.set_valign(gtk4::Align::Center);
    let adj = audio.output_volume_scale().adjustment();
    let volume = ui::level(&mute, &adj, "Open Sound");
    {
        let service = service.clone();
        mute.connect_clicked(move |_| service.toggle_mute());
    }
    let show_volume = {
        let (value, scale, mute, speaker, service) = (
            volume.value.clone(),
            volume.scale.clone(),
            mute.clone(),
            speaker.clone(),
            service.clone(),
        );
        move |adj: &gtk4::Adjustment| {
            // The adjustment is in percent, 0–150 with boost.
            let pct = adj.value().round();
            value.set_label(&format!("{pct} %"));
            ui::set_over_range(&scale, pct > 100.0);
            let muted = service.output_muted().unwrap_or(false);
            ui::set_muted(&scale, muted);
            speaker.set_label(if muted {
                icons::SPEAKER_MUTED
            } else {
                icons::SPEAKER_HIGH
            });
            mute.set_tooltip_text(Some(if muted { "Unmute" } else { "Mute" }));
        }
    };
    show_volume(&adj);
    {
        let show = show_volume.clone();
        adj.connect_value_changed(move |a| show(a));
    }
    {
        // Until the band goes: the Helm is dropped while it is closed. The
        // handler holds the band's widgets, which disposing the tree lets go
        // of (`Surface::teardown`), and the slot leaves with the root.
        let (show, adj) = (show_volume, adj.clone());
        service
            .changes()
            .subscribe(move || show(&adj))
            .bind(&volume.root);
    }
    {
        let stack = stack.clone();
        volume.open.connect_clicked(move |_| flip(&stack, "audio"));
    }
    row.append(&volume.root);

    // ── Brightness ──
    let sun = gtk4::Label::new(Some(icons::BRIGHTNESS));
    ui::glyph::adopt(&sun, Text::TitleSm, Tone::Faint);
    sun.set_width_request(24);
    sun.set_halign(gtk4::Align::Center);
    sun.set_valign(gtk4::Align::Center);
    let badj = brightness.brightness_scale().adjustment();
    let bright = ui::level(&sun, &badj, "Open Displays");
    {
        let value = bright.value.clone();
        let show = move |a: &gtk4::Adjustment| value.set_label(&format!("{} %", a.value().round()));
        show(&badj);
        badj.connect_value_changed(move |a| show(a));
    }
    let none = ui::text("No backlight", Text::Label, Tone::Muted);
    none.set_hexpand(true);
    none.set_xalign(0.0);
    none.set_visible(false);
    bright.root.insert_child_after(&none, Some(&sun));
    {
        let (scale, value, none) = (bright.scale.clone(), bright.value.clone(), none.clone());
        brightness.connect_backlight(move |present| {
            scale.set_visible(present);
            value.set_visible(present);
            none.set_visible(!present);
        });
    }
    {
        let stack = stack.clone();
        bright
            .open
            .connect_clicked(move |_| flip(&stack, "displays"));
    }
    row.append(&bright.root);
    row
}

/// Wi-Fi and Bluetooth: their state and status come from their sections'
/// pushes, not from a read of their own.
fn follows_section(spec: &tiles::TileSpec) -> bool {
    matches!(spec.label, "Wi-Fi" | "Bluetooth")
}

/// A tile that follows its section: the state the section read (unless a
/// toggle of the tile's own is in flight) and its status line, empty
/// hiding it. An unavailable tile keeps its reason.
fn tile_follow(
    label: &str,
    body: &gtk4::ToggleButton,
    status: &gtk4::Label,
    text: &str,
    on: Option<bool>,
) {
    match on {
        // Nothing to switch: unavailable, the reason on its line.
        None => {
            body.set_active(false);
            ui::set_unavailable(body, Some(tiles::unavailable_reason(label)));
            return;
        }
        Some(on) => {
            ui::set_unavailable(body, None);
            if !body.has_css_class("loading") && body.is_active() != on {
                body.set_active(on);
            }
        }
    }
    status.set_label(text);
    status.set_visible(!text.is_empty());
}

/// Words a deck switch also answers to, beyond its name.
fn synonyms(label: &str) -> &'static [&'static str] {
    match label {
        "Night Light" => &["night shift", "warm", "blue light", "gamma"],
        "No Sleep" => &["caffeine", "keep awake", "awake", "inhibit"],
        "No Lock" => &["presentation", "keep unlocked", "inhibit"],
        _ => &[],
    }
}

/// A switch's state for its row: on or off, and the tile's reason.
fn state_line(on: bool, status: Option<&gtk4::Label>) -> String {
    let state = if on { "On" } else { "Off" };
    match status.map(|l| l.text()).filter(|t| !t.is_empty()) {
        // A status that says the state already ("Off · from 22:00").
        Some(why) if why.starts_with(state) => why.to_string(),
        Some(why) => format!("{state} · {why}"),
        None => state.to_string(),
    }
}

/// Everything the deck does, as launcher rows: its switches in the state
/// they are in now, the timed ones for a while, its shots, and the
/// session. The deck stays for the pointer; this is the same set for the
/// keyboard, run by the same code (`run_deck_action`).
fn deck_actions(sections: &Sections) -> Vec<swaypplet_launcher::Action> {
    use swaypplet_launcher::Action;
    let mut out = Vec::new();
    for (toggle, spec, status) in sections.tiles.borrow().iter() {
        out.push(Action::new(
            &format!("tile:{}", spec.label),
            spec.label,
            &state_line(toggle.is_active(), status.as_ref()),
            synonyms(spec.label),
        ));
        if inhibitor_of(spec).is_some() {
            for (label, minutes) in tiles::DURATIONS {
                let Some(m) = minutes else { continue };
                out.push(Action::new(
                    &format!("for:{}:{m}", spec.label),
                    &format!("{} for {label}", spec.label),
                    "Then off by itself",
                    synonyms(spec.label),
                ));
            }
        }
    }
    if let Some((dnd, _)) = sections.dnd.borrow().as_ref() {
        out.push(Action::new(
            "dnd",
            "Quiet",
            &state_line(dnd.toggle.is_active(), Some(&dnd.status)),
            &["dnd", "do not disturb", "silence", "notifications"],
        ));
    }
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

/// Whether `id` waits for its second Enter now.
fn is_armed(sections: &Sections, id: &str) -> bool {
    sections
        .armed
        .get()
        .is_some_and(|(armed, until)| armed == id && std::time::Instant::now() < until)
}

/// The row's line for a confirmed action: what the first Enter does, or,
/// once armed, what the second will.
fn confirm_line(sections: &Sections, id: &str, verb: &str) -> &'static str {
    confirm_text(is_armed(sections, id), verb)
}

/// `confirm_line`'s words, from whether the row is armed.
fn confirm_text(armed: bool, verb: &str) -> &'static str {
    match (armed, verb) {
        (true, "restart") => "Press Enter again to restart now",
        (true, "log out") => "Press Enter again to log out",
        (true, _) => "Press Enter again to shut down now",
        (false, _) => "Enter, then Enter again to confirm",
    }
}

/// Run a deck action by its row's identifier (`deck_actions`), and say
/// what is left: hide, nothing (a shot hides the Helm at once, so the
/// capture does not hold it), or stay (a restart waiting for its second
/// Enter).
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
        // The tile's own click: its action, its state, its status line.
        if let Some((toggle, _, _)) = sections
            .tiles
            .borrow()
            .iter()
            .find(|(_, s, _)| s.label == label)
        {
            toggle.emit_clicked();
        }
        return Ran::Hide;
    }
    if let Some((label, minutes)) = id.strip_prefix("for:").and_then(|r| r.rsplit_once(':')) {
        let which = swaypplet_system::inhibit::Inhibitor::ALL
            .into_iter()
            .find(|w| w.label() == label);
        if let (Some(which), Ok(m)) = (which, minutes.parse::<u32>()) {
            swaypplet_base::spawn::spawn_work(move || which.arm_for(true, Some(m)), |_| {});
        }
        return Ran::Hide;
    }
    let shot_of = |kind| {
        shot(window, store, kind);
        Ran::Away
    };
    // Log out, restart and shut down act on the second Enter within
    // `ui::ARMED`, the window every confirm in the shell has;
    // the first arms the row, which says so, and the arm lapses by itself.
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
            if let Some((dnd, _)) = sections.dnd.borrow().as_ref() {
                dnd.toggle.emit_clicked();
            }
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

/// Hand a shot to `screenshot`, which owns the whole flow.
///
/// The panel is dismissed first, and not because it would be untidy in the
/// picture: the selector freezes the screen, so a panel still mapped would be
/// frozen into it and then covered by the selector showing that frozen copy.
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
    // One frame for the unmap to reach the compositor before the capture
    // does. Anything shorter races the surface the capture must not contain.
    glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
        swaypplet_screenshot::screenshot::take(&app, &store, shot);
    });
}

// ── Footer action implementations ─────────────────────────────────────────────

// ── Keys ──────────────────────────────────────────────────────────────────────

/// How a page was reached, which decides where Esc goes from it
/// (spec §6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    /// A prefix typed in the field.
    Typed,
    /// A chevron, a level, an action.
    Pointer,
    /// From outside the Helm: the bar, the quiet card, settings search.
    Outside,
}

/// Each page's default, by page name.
type Defaults = Rc<dyn Fn(&str) -> Option<PageDefault>>;

/// The Helm's placeholder when no ghost stands in it.
const FIELD_PLACEHOLDER: &str = "Search apps, windows, settings…";

/// Where the stage is and how it got there (spec §4.1, §6.4). Every door
/// comes through [`Pager::show`]: a typed prefix, a chevron or a ribbon
/// pill, and the doors from outside (the bar, the quiet card, settings).
struct Pager {
    stack: gtk4::Stack,
    entry: gtk4::SearchEntry,
    door: std::cell::Cell<Door>,
    /// Set while this code changes the field, which is not typing.
    quiet: std::cell::Cell<bool>,
    /// The default a typed door marked with the selection fill.
    marked: RefCell<Option<gtk4::Widget>>,
    /// Each page's default, read when the page shows.
    defaults: RefCell<Option<Defaults>>,
    /// Each page's Back, which reads Close on a page reached from outside.
    backs: RefCell<Vec<(&'static str, gtk4::Button)>>,
}

thread_local! {
    /// The one Helm's pager, for the doors built far from it (`flip`).
    /// Weak: the Helm is dropped while it is closed, and rebuilt.
    static PAGER: RefCell<std::rc::Weak<Pager>> = const { RefCell::new(std::rc::Weak::new()) };
}

impl Pager {
    fn page(&self) -> Option<String> {
        self.stack
            .visible_child_name()
            .map(|n| n.to_string())
            .filter(|n| n != "launcher")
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

    /// Set the field's text without it counting as typing.
    fn set_text(&self, text: &str) {
        self.quiet.set(true);
        self.entry.set_text(text);
        self.entry.set_position(-1);
        self.quiet.set(false);
    }

    /// Show page `name`, reached through `door`.
    fn show(&self, name: &str, door: Door) {
        if name == "launcher" {
            self.back();
            return;
        }
        // A door pressed again behaves like Esc: there is no flip back
        // that keeps what was typed (requirements §4.3).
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
        match door {
            // The field keeps focus, its caret and its ring; the default
            // takes the selection fill, and Enter or ↓ go to it.
            Door::Typed => {
                swaypplet_ui::ui::entry::set_ghost(&self.entry, None, FIELD_PLACEHOLDER);
                self.remark();
            }
            // Real focus on the default, its ring waiting for the first
            // key; the empty field shows the prefix that would have typed
            // this door.
            Door::Pointer | Door::Outside => {
                self.set_text("");
                let ghost = PAGES
                    .iter()
                    .find(|p| p.name == name)
                    .and_then(|p| p.prefixes.first().copied());
                swaypplet_ui::ui::entry::set_ghost(&self.entry, ghost, FIELD_PLACEHOLDER);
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

    /// Mark a typed page's default again, once the page has its rows: a
    /// page typed before the sections' first read had none to mark.
    fn remark(&self) {
        if self.door.get() != Door::Typed || self.marked.borrow().is_some() {
            return;
        }
        let d = self.default();
        log::debug!(
            "helm: default for {:?}: {:?}",
            self.page(),
            d.as_ref()
                .map(|(w, a)| (w.type_(), w.css_classes(), a.is_some()))
        );
        if let Some((w, _)) = d {
            ui::set_pick(&w, true);
            *self.marked.borrow_mut() = Some(w);
        }
    }

    /// Back to search, the field cleared and focused.
    fn back(&self) {
        self.to_search();
        self.set_text("");
        self.entry.grab_focus();
    }

    /// Search again, keeping what was typed (plain text on a page returns
    /// to search, H-N13).
    fn to_search(&self) {
        self.unmark();
        self.door.set(Door::Typed);
        swaypplet_ui::ui::entry::set_ghost(&self.entry, None, FIELD_PLACEHOLDER);
        self.stack.set_visible_child_name("launcher");
    }

    /// The field's Enter or ↓ on a page: act on the default when the page
    /// was typed and its default acts on Enter and `enter` is the key; else
    /// move real focus to it (or into the page).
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

/// What one press of Esc does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Take back an armed question; focus stays.
    Disarm,
    /// Fold away the open fold and focus its anchor.
    CloseFold,
    /// Leave the page for search, with the field cleared and focused.
    BackToSearch,
    /// Close the Helm.
    Close,
}

/// The Esc ladder (spec §6.3): the nearest thing open goes first.
fn escape_step(armed: bool, in_fold: bool, page: bool, door: Door) -> Step {
    match (armed, in_fold, page, door) {
        (true, ..) => Step::Disarm,
        (_, true, ..) => Step::CloseFold,
        (_, _, true, Door::Typed | Door::Pointer) => Step::BackToSearch,
        _ => Step::Close,
    }
}

/// The Helm's keys (spec §6). The omnibox keys stay on the field, where
/// the launcher takes them, so a page's controls keep GTK's own focus
/// movement and activation. Around them:
/// - in the field, on a page, ↓ Tab and Enter move into the page (Enter
///   never runs the search row hidden behind it); Ctrl ↓ or F6 go into
///   the controls: the page, or on search the first tile;
/// - anywhere, Esc takes the ladder (`escape_step`) once nothing inside
///   took it (an armed button, a rename field), F6 goes back to the field,
///   and a printable key that no control took goes to the field.
#[allow(clippy::too_many_arguments)]
fn install_keys(
    window: &gtk4::Window,
    launcher: &Rc<LauncherView>,
    pager: &Rc<Pager>,
    sections: &Rc<Sections>,
    fold: &Rc<tiles::DurationFold>,
    hide: Rc<dyn Fn()>,
) {
    let deck_stack = &pager.stack;
    use gtk4::gdk::{Key, ModifierType};
    use gtk4::glib::Propagation;

    // The page on show, if search is not.
    let page_of = |stack: &gtk4::Stack| {
        (stack.visible_child_name().as_deref() != Some("launcher"))
            .then(|| stack.visible_child())
            .flatten()
    };

    let ladder: Rc<dyn Fn()> = {
        let (stack, sections, fold) = (deck_stack.clone(), sections.clone(), fold.clone());
        let pager = pager.clone();
        let entry = launcher.entry().clone();
        Rc::new(move || {
            let armed = sections
                .armed
                .get()
                .is_some_and(|(_, until)| std::time::Instant::now() < until);
            let page = page_of(&stack).is_some();
            match escape_step(armed, fold.is_open(), page, pager.door.get()) {
                Step::Disarm => {
                    sections.armed.set(None);
                    // The row reads its line again: the question goes.
                    entry.emit_by_name::<()>("search-changed", &[]);
                }
                Step::CloseFold => fold.close_to_anchor(),
                Step::BackToSearch => pager.back(),
                Step::Close => hide(),
            }
        })
    };

    // In the field.
    {
        let ladder = ladder.clone();
        launcher.install_key_controller(move || ladder());
    }
    {
        let (stack, sections) = (deck_stack.clone(), Rc::downgrade(sections));
        let entry = launcher.entry().clone();
        let pager = pager.clone();
        launcher.set_key_intercept(move |key, mods| {
            // The field routes 150 ms after the last key (GtkSearchEntry's
            // delay); a key that came sooner still means the page typed.
            let text = entry.text();
            if let Some(want) = routed_page(&text)
                && stack.visible_child_name().as_deref() != Some(want)
            {
                entry.emit_by_name::<()>("search-changed", &[]);
            }
            let into_controls =
                key == Key::F6 || (key == Key::Down && mods.contains(ModifierType::CONTROL_MASK));
            match page_of(&stack) {
                Some(_) => match key {
                    // Enter acts on the default when it acts on Enter (a
                    // typed door only); else it, ↓, Tab, Ctrl ↓ and F6 move
                    // into the page, at its default (spec §4.1, §6.2).
                    Key::Return | Key::KP_Enter => {
                        pager.enter_page(true);
                        Propagation::Stop
                    }
                    _ if into_controls || matches!(key, Key::Down | Key::Tab) => {
                        pager.enter_page(false);
                        Propagation::Stop
                    }
                    // Nothing above the field to go to, and no search
                    // row to move on a page.
                    Key::Up | Key::ISO_Left_Tab => Propagation::Stop,
                    _ => Propagation::Proceed,
                },
                None if into_controls => {
                    // The first tile body that can hold focus (one whose
                    // service is missing is insensitive).
                    if let Some(s) = sections.upgrade() {
                        let tiles = s.tiles.borrow();
                        if let Some((body, ..)) = tiles.first() {
                            show_ring(body);
                        }
                        let _ = tiles.iter().any(|(body, ..)| body.grab_focus());
                    }
                    Propagation::Stop
                }
                None => Propagation::Proceed,
            }
        });
    }

    // Anywhere else, once the focused control has had the key.
    let keys = gtk4::EventControllerKey::new();
    let (stack, launcher) = (deck_stack.clone(), Rc::downgrade(launcher));
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(launcher) = launcher.upgrade() else {
            return Propagation::Proceed;
        };
        let entry = launcher.entry();
        match key {
            Key::Escape => {
                ladder();
                Propagation::Stop
            }
            Key::F6 if page_of(&stack).is_none() => {
                show_ring(entry);
                launcher.focus_entry();
                Propagation::Stop
            }
            _ => {
                let Some(c) = typed_char(key, mods) else {
                    return Propagation::Proceed;
                };
                // Typing goes on in the field: a prefix may keep the page,
                // plain text returns to search (H-N13).
                let mut text = entry.text().to_string();
                text.push(c);
                entry.set_text(&text);
                if page_of(&stack).is_none() {
                    entry.grab_focus();
                }
                entry.set_position(-1);
                Propagation::Stop
            }
        }
    });
    window.add_controller(keys);

    // Where focus went, for the render harness (`dev/render.sh` turns this
    // target on): a nested session shows no ring, so a keyboard check reads
    // the focus from here. Only on a change, so nothing runs at rest.
    window.connect_focus_widget_notify(|w| {
        if !log::log_enabled!(target: "swaypplet::focus", log::Level::Debug) {
            return;
        }
        let Some(f) = gtk4::prelude::GtkWindowExt::focus(w) else {
            log::debug!(target: "swaypplet::focus", "Helm: focus → none");
            return;
        };
        // The nearest name a person would read: a label, a tooltip.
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

/// The first control under `w` that can hold focus, depth first.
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

/// Focus moved by a key: the window shows its ring (GTK turns it on for
/// Tab and the arrows, not for a grab).
fn show_ring(w: &impl IsA<gtk4::Widget>) {
    if let Some(win) = w.root().and_then(|r| r.downcast::<gtk4::Window>().ok()) {
        win.set_focus_visible(true);
    }
}

/// The page a field's text shows, where it decides one: search for a
/// query, a deck page for its prefix.
fn routed_page(text: &str) -> Option<&'static str> {
    match resolve(text) {
        Route::Prefixes => Some("prefixes"),
        Route::Deck(page) => Some(page),
        Route::Query(_) => Some("launcher"),
        _ => None,
    }
}

/// The character a key types, if it types one the field should get:
/// no modifier but Shift, and not Space, which activates the control it
/// is on.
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

    /// The Helm is dropped once it stays closed and built again on the
    /// next open (the app's `surfaces.rs`): every page, opened, goes with
    /// it, and so do the subscriptions it took on the services it shares
    /// with the next one.
    #[test]
    fn a_dropped_helm_is_freed() {
        swaypplet_ui::gtk_test::run("helm freed", || {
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
                    .card(ui::Card::Floating)
                    .slide(gtk4::Orientation::Vertical, anim::SLIDE_PX)
                    .scatter()
                    .build();
            let panel = Panel::new(surface, store.clone(), &services, Rc::new(|_| {}));
            panel.toggle();
            for page in PAGES {
                panel.pager.show(page.name, Door::Outside);
                swaypplet_ui::gtk_test::settle(30);
            }
            panel.pager.to_search();
            panel.launcher.entry().set_text("term");
            // The open's section reads land after the entrance.
            swaypplet_ui::gtk_test::settle(600);
            let watched = swaypplet_ui::gtk_test::watch(panel.window());
            drop(panel);
            watched.assert_gone_within("the Helm", 10_000);
            assert_eq!(slots(&services), before, "the services' subscriptions");
        });
    }

    #[test]
    fn the_foot_hints_what_the_keys_do_there() {
        assert_eq!(
            foot_hints(Spot::Rest),
            [(":", "pages"), ("Ctrl ↓", "controls")]
        );
        // Tab only where it lists windows (R3-14).
        assert!(
            !foot_hints(Spot::Results { windows: false })
                .iter()
                .any(|(k, _)| *k == "Tab")
        );
        assert!(foot_hints(Spot::Results { windows: true }).contains(&("Tab", "windows")));
        assert!(foot_hints(Spot::Page { outside: true }).contains(&("Esc", "close")));
        assert!(foot_hints(Spot::Page { outside: false }).contains(&("Esc", "back")));
        for spot in [
            Spot::Rest,
            Spot::Results { windows: true },
            Spot::PageTyped,
            Spot::Page { outside: false },
            Spot::Controls,
        ] {
            assert!(foot_hints(spot).len() <= 4, "{spot:?}");
        }
    }

    #[test]
    fn a_session_ender_asks_for_a_second_enter() {
        // H-D3: the first Enter arms; the row then says what the second does.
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
        // One window for every confirm in the shell (R3-7).
        assert_eq!(ui::ARMED, std::time::Duration::from_secs(3));
    }

    #[test]
    fn escape_takes_the_nearest_thing_first() {
        use Door::*;
        // An armed question goes before a fold, a page or the Helm.
        for door in [Typed, Pointer, Outside] {
            assert_eq!(escape_step(true, true, true, door), Step::Disarm);
            assert_eq!(escape_step(true, false, false, door), Step::Disarm);
            assert_eq!(escape_step(false, true, true, door), Step::CloseFold);
            assert_eq!(escape_step(false, true, false, door), Step::CloseFold);
            // On search, wherever focus is, Esc closes.
            assert_eq!(escape_step(false, false, false, door), Step::Close);
        }
        // A page reached from inside goes back to search; from outside,
        // Esc closes the Helm.
        assert_eq!(escape_step(false, false, true, Typed), Step::BackToSearch);
        assert_eq!(escape_step(false, false, true, Pointer), Step::BackToSearch);
        assert_eq!(escape_step(false, false, true, Outside), Step::Close);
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
        // Quiet is a switch on the notifications page (R3-8).
        assert_eq!(resolve(":quiet"), Route::Deck("notifications"));
        assert_eq!(resolve(":dnd"), Route::Deck("notifications"));
        // A shot still opens Alerts, where the shot settings live.
        assert_eq!(resolve(":shot"), Route::Pane("alerts"));
        assert_eq!(resolve(":capture"), Route::Pane("alerts"));
        // Settings' prefixes open its own surface, not a deck page.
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
