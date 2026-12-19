//! The Wi-Fi page: the radios, the connection in use, the networks in
//! range, VPNs, Tailscale, saved networks and the wired adapters.
//!
//! One source of truth, [`Snapshot`], read whole from NetworkManager
//! (`swaypplet_devices::network::snapshot`) whenever it signals a change
//! (`swaypplet_devices::network::watch`), and only while the page is on
//! screen.
//! Nothing polls. Opening the page draws what NetworkManager already knows
//! at once, then asks for a scan; the rows are kept per network and updated
//! in place (`wifi.rs`), so a list that is being scanned does not jump, and
//! a password being typed survives every update.
//!
//! A join is followed through the device's own states ("Getting an
//! address…") and ends in NetworkManager's reason when it fails ("Wrong
//! password" opens the password field again, with the text still in it).
//!
//! `SWAYPPLET_NET_FIXTURE=<state>` draws a canned state instead
//! (`swaypplet_devices::network::fixture`) and makes every action a no-op, so the
//! render harness can show "connecting" or "sign-in required" without
//! touching the machine's network.

mod extras;
mod interfaces;
mod vpn;
mod wifi;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Button, Label, ListBox, RevealerTransitionType, Spinner, Switch};

use swaypplet_base_core::spawn::spawn_work;
use swaypplet_devices::network::{
    ActiveConnection, ConnectivityState, ICON_DISCONNECTED, ICON_ETHERNET, NmResult, display_name,
    fixture, signal_icon, snapshot, watch,
};
use swaypplet_devices::network::{
    model,
    model::{Failure, Snapshot},
};
use swaypplet_devices::network::{tailscale, tailscale::Status};
use swaypplet_ui::ui;

use extras::{Saved, SavedAsk, Tailscale, TailscaleAsk};
use wifi::{Ask, WifiRow};

/// How long after the last change signal the page rereads: a scan or a
/// join is a burst of signals, and one read covers the burst.
const SETTLE_MS: u64 = 120;

/// How long a scan may take before the spinner gives up on it.
const SCAN_PATIENCE_S: u32 = 8;

/// Rows shown before "Show all".
const FIRST_ROWS: usize = 8;

/// A signal is only coloured when it is a problem: weak is a warning, none
/// is danger, and anything usable stays in the icon's own tone.
/// The Wi-Fi tile's status line (spec §9.1): the network in use, joining,
/// not connected; off, or off while a cable carries the traffic; airplane
/// mode. Empty when there is nothing to say (the service down: the tile
/// is unavailable and says why itself).
pub fn wifi_tile_status(s: &Snapshot) -> String {
    if !s.available || !s.has_wifi {
        return String::new();
    }
    if model::airplane(s) {
        return "Airplane mode".to_string();
    }
    if !s.wifi_enabled {
        return match s.active {
            ActiveConnection::Ethernet { .. } => "Off · on Ethernet".to_string(),
            _ => "Off".to_string(),
        };
    }
    if let Some(a) = &s.activating {
        return format!("Joining {}…", a.ssid);
    }
    match &s.active {
        ActiveConnection::Wifi { ssid, .. } => ssid.clone(),
        _ => "Not connected".to_string(),
    }
}

/// What the page says in place of the networks, if it has none to show.
fn off_note(s: &Snapshot) -> Option<(&'static str, &'static str)> {
    if !s.available {
        Some((
            "The network service isn't answering",
            "Wi-Fi settings return when it does",
        ))
    } else if !s.has_wifi {
        Some(("No Wi-Fi hardware", "Wired connections still work"))
    } else if s.wifi_blocked {
        Some((
            "Wi-Fi is off at a hardware switch",
            "Turn it on with the switch or key on the computer",
        ))
    } else if !s.wifi_enabled {
        Some(("Wi-Fi is off", "Turn it on to see networks in range"))
    } else {
        None
    }
}

fn signal_tone(strength: u8) -> ui::Tone {
    match strength {
        0..=20 => ui::Tone::Danger,
        21..=40 => ui::Tone::Warning,
        _ => ui::Tone::Fg,
    }
}

/// A network glyph at title size, in the tone its signal earns.
fn set_signal_glyph(icon: &Label, glyph: &str, tone: ui::Tone) {
    icon.set_label(glyph);
    ui::glyph::adopt(icon, ui::Text::Title, tone);
}

/// The connection in use: its row, a line for a sign-in page, and the
/// details and switches that open under it.
struct Current {
    card: gtk4::Box,
    row: ui::Row,
    spinner: Spinner,
    disconnect: Button,
    portal: gtk4::Box,
    lines: gtk4::Box,
    metered_row: gtk4::Box,
    metered: Switch,
    powersave_row: gtk4::Box,
    powersave: Switch,
}

struct Inner {
    /// The Helm's Wi-Fi tile's status line, told on every draw.
    tile_status: crate::TileStatus,
    /// The Helm is shown: the watch runs (R3-11), for the tile's status;
    /// the page's rows and scan still wait for the page.
    helm_shown: Cell<bool>,
    /// The page is on screen.
    page_shown: Cell<bool>,
    section: ui::Section,
    fixture: Option<String>,
    snap: RefCell<Snapshot>,
    syncing: Cell<bool>,

    wifi_row: gtk4::Box,
    wifi_switch: Switch,
    airplane_row: gtk4::Box,
    airplane: Switch,
    off_note: gtk4::Box,
    off_title: Label,
    off_sub: Label,
    /// The radios' group: gone when it has no row to show.
    radios: gtk4::Box,
    current: Current,

    list_box: gtk4::Box,
    list: ListBox,
    rows: RefCell<HashMap<String, WifiRow>>,
    order: RefCell<Vec<String>>,
    empty: Label,
    more: Button,
    show_all: Cell<bool>,
    scan_spinner: Spinner,
    scan_btn: Button,
    scanning: Cell<bool>,
    scan_from: Cell<i64>,

    vpn_box: gtk4::Box,
    vpns: vpn::VpnList,
    tailscale: Tailscale,
    ts_status: RefCell<Option<Status>>,
    saved: Saved,
    adapters_box: gtk4::Box,
    adapters: interfaces::Adapters,

    /// The network a join was asked for, until it is up or has failed.
    joining: RefCell<Option<String>>,
    failure: RefCell<Option<Failure>>,
    watch: RefCell<Option<watch::Watch>>,
    reading: Cell<bool>,
    reread: Cell<bool>,
    settle: swaypplet_base_core::spawn::Timeout,
}

#[derive(Clone)]
pub struct NetworkSection(Rc<Inner>);

impl NetworkSection {
    pub fn new() -> Self {
        let section = ui::section(ICON_DISCONNECTED, "Wi-Fi", "Disconnected");
        ui::glyph::adopt(&section.icon, ui::Text::Title, ui::Tone::Fg);
        let body = ui::vbox(4);
        section.body.append(&body);

        // ── The radios ──────────────────────────────────────────────────
        let radios = ui::group(0);
        let (wifi, wifi_switch) = ui::switch_row("Wi-Fi", "");
        wifi.icon.set_label(signal_icon(100));
        wifi.icon.set_visible(true);
        ui::glyph::adopt(&wifi.icon, ui::Text::Title, ui::Tone::Fg);
        let (air, airplane) = ui::switch_row("Airplane mode", "Wi-Fi and Bluetooth off");
        air.icon.set_label("󰀝");
        air.icon.set_visible(true);
        ui::glyph::adopt(&air.icon, ui::Text::Title, ui::Tone::Fg);
        radios.append(&wifi.root);
        radios.append(&air.root);
        body.append(&radios);

        let off_note = ui::vbox(1);
        off_note.add_css_class("network-disabled");
        let off_title = ui::text("Wi-Fi is off", ui::Text::Body, ui::Tone::Fg);
        ui::set_weight(&off_title, ui::Weight::Strong);
        let off_sub = ui::text(
            "Turn it on to see networks in range",
            ui::Text::Label,
            ui::Tone::Muted,
        );
        off_note.append(&off_title);
        off_note.append(&off_sub);
        off_note.set_visible(false);
        body.append(&off_note);

        // ── The connection in use ───────────────────────────────────────
        let card = ui::group(1);
        card.add_css_class("network-hero");
        let row = ui::row(ICON_DISCONNECTED, "", "");
        ui::glyph::adopt(&row.icon, ui::Text::Title, ui::Tone::Fg);
        let spinner = Spinner::new();
        spinner.set_visible(false);
        let disconnect = ui::button_with(
            ui::Face::Label("Disconnect"),
            ui::Kind::Secondary,
            ui::Size::Small,
        );
        let details_btn =
            ui::button_with(ui::Face::Label("Details"), ui::Kind::Flat, ui::Size::Small);
        row.end.append(&spinner);
        row.end.append(&disconnect);
        row.end.append(&details_btn);
        card.append(&row.root);

        let portal = ui::hbox(3);
        portal.add_css_class("network-hero-line");
        let portal_text = ui::text(
            "This network wants you to sign in",
            ui::Text::Label,
            ui::Tone::Warning,
        );
        portal_text.set_hexpand(true);
        portal_text.set_xalign(0.0);
        let portal_btn = ui::button_with(
            ui::Face::Label("Sign in"),
            ui::Kind::Primary,
            ui::Size::Small,
        );
        portal.append(&portal_text);
        portal.append(&portal_btn);
        portal.set_visible(false);
        card.append(&portal);

        let details = ui::revealer(
            RevealerTransitionType::SlideDown,
            swaypplet_tokens::motion::EXPAND,
        );
        let tray = ui::vbox(2);
        tray.append(&ui::separator(gtk4::Orientation::Horizontal));
        let lines = ui::vbox(1);
        lines.add_css_class("network-hero-line");
        tray.append(&lines);
        let (metered_r, metered) =
            ui::switch_row("Metered connection", "Apps hold back big downloads on it");
        let (ps_r, powersave) = ui::switch_row("Power saving", "Saves battery, adds latency");
        tray.append(&metered_r.root);
        tray.append(&ps_r.root);
        details.set_child(Some(&tray));
        card.append(&details);
        {
            let d = details.clone();
            details_btn.connect_clicked(move |b| {
                let open = !d.reveals_child();
                d.set_reveal_child(open);
                b.set_label(if open { "Less" } else { "Details" });
            });
        }
        card.set_visible(false);
        body.append(&card);

        // ── Networks in range ───────────────────────────────────────────
        let list_box = ui::vbox(2);
        let head = ui::hbox(2);
        let heading = ui::heading("Networks");
        heading.set_hexpand(true);
        heading.set_xalign(0.0);
        let scan_spinner = Spinner::new();
        scan_spinner.set_visible(false);
        let scan_btn = ui::button_with(ui::Face::Label("Scan"), ui::Kind::Flat, ui::Size::Small);
        head.append(&heading);
        head.append(&scan_spinner);
        head.append(&scan_btn);
        list_box.append(&head);
        let list = ui::list();
        list_box.append(&list);
        let empty = ui::text("Looking for networks…", ui::Text::Label, ui::Tone::Muted);
        empty.set_visible(false);
        list_box.append(&empty);
        let more = ui::button_with(ui::Face::Label("Show all"), ui::Kind::Flat, ui::Size::Small);
        more.set_halign(gtk4::Align::Center);
        more.set_visible(false);
        list_box.append(&more);
        body.append(&list_box);

        // ── VPN ─────────────────────────────────────────────────────────
        let vpn_box = ui::vbox(2);
        vpn_box.append(&ui::heading("VPN"));
        vpn_box.set_visible(false);
        body.append(&vpn_box);

        let inner = Rc::new_cyclic(|weak: &std::rc::Weak<Inner>| {
            let w = weak.clone();
            let vpns = vpn::VpnList::new(Rc::new(move |name, on| {
                if let Some(i) = w.upgrade() {
                    NetworkSection(i).toggle_vpn(name, on);
                }
            }));
            let w = weak.clone();
            let tailscale = Tailscale::new(Rc::new(move |ask| {
                if let Some(i) = w.upgrade() {
                    NetworkSection(i).tailscale(ask);
                }
            }));
            let w = weak.clone();
            let saved = Saved::new(Rc::new(move |ask| {
                if let Some(i) = w.upgrade() {
                    NetworkSection(i).saved(ask);
                }
            }));
            let w = weak.clone();
            let adapters = interfaces::Adapters::new(Rc::new(move |ask| {
                if let Some(i) = w.upgrade() {
                    NetworkSection(i).adapter(ask);
                }
            }));
            Inner {
                tile_status: RefCell::default(),
                helm_shown: Cell::new(false),
                page_shown: Cell::new(false),
                section,
                fixture: fixture::requested(),
                snap: RefCell::default(),
                syncing: Cell::new(false),
                wifi_row: wifi.root.clone(),
                wifi_switch,
                airplane_row: air.root.clone(),
                airplane,
                off_note,
                off_title,
                off_sub,
                radios: radios.clone(),
                current: Current {
                    card,
                    row,
                    spinner,
                    disconnect,
                    portal,
                    lines,
                    metered_row: metered_r.root.clone(),
                    metered,
                    powersave_row: ps_r.root.clone(),
                    powersave,
                },
                list_box,
                list,
                rows: RefCell::default(),
                order: RefCell::default(),
                empty,
                more,
                show_all: Cell::new(false),
                scan_spinner,
                scan_btn,
                scanning: Cell::new(false),
                scan_from: Cell::new(-1),
                vpn_box,
                vpns,
                tailscale,
                ts_status: RefCell::default(),
                saved,
                adapters_box: ui::vbox(2),
                adapters,
                joining: RefCell::default(),
                failure: RefCell::default(),
                watch: RefCell::default(),
                reading: Cell::new(false),
                reread: Cell::new(false),
                settle: swaypplet_base_core::spawn::Timeout::new(),
            }
        });
        let this = NetworkSection(inner);
        let i = &this.0;
        i.vpn_box.append(&i.vpns.list);
        body.append(&i.tailscale.root);
        body.append(&i.saved.disclosure.root);

        // ── Advanced ────────────────────────────────────────────────────
        let adv = ui::disclosure("Adapters and advanced");
        i.adapters_box.append(&i.adapters.list);
        adv.body.append(&i.adapters_box);
        let editor = ui::button(
            "Connection editor (nm-connection-editor)",
            ui::Kind::Secondary,
        );
        editor.add_css_class("section-launch-btn");
        editor.connect_clicked(|_| {
            let _ = std::process::Command::new("nm-connection-editor").spawn();
        });
        adv.body.append(&editor);
        body.append(&adv.root);

        this.wire(portal_btn);
        {
            let s = this.clone();
            i.section.root.connect_map(move |_| s.on_screen(true));
            let s = this.clone();
            i.section.root.connect_unmap(move |_| s.on_screen(false));
        }
        // Drawn from what NetworkManager knows before the page is ever
        // opened, so the first frame of it is never empty.
        this.refresh();
        {
            let weak = Rc::downgrade(&this.0);
            swaypplet_devices::watch(&i.section.root, move |_| {
                if let Some(i) = weak.upgrade() {
                    NetworkSection(i).names_changed();
                }
            });
        }
        this
    }

    fn wire(&self, portal_btn: Button) {
        let i = &self.0;
        {
            let s = self.clone();
            i.wifi_switch.connect_state_set(move |_, on| {
                if !s.0.syncing.get() {
                    s.act(
                        move || swaypplet_devices::network::set_wifi_radio(on),
                        |_, _| {},
                    );
                }
                glib::Propagation::Proceed
            });
        }
        {
            let s = self.clone();
            i.airplane.connect_state_set(move |_, on| {
                if !s.0.syncing.get() {
                    s.act(move || snapshot::set_airplane(on), |_, _| {});
                }
                glib::Propagation::Proceed
            });
        }
        {
            let s = self.clone();
            i.current.disconnect.connect_clicked(move |_| {
                *s.0.joining.borrow_mut() = None;
                s.act(snapshot::disconnect_wifi, |_, _| {});
            });
        }
        {
            let s = self.clone();
            i.current.metered.connect_state_set(move |_, on| {
                if !s.0.syncing.get() {
                    let d = s.0.snap.borrow().details.clone();
                    if let Some(d) = d
                        && let Some(id) = d.connection_id
                    {
                        s.act(move || snapshot::set_metered(&id, &d.device, on), |_, _| {});
                    }
                }
                glib::Propagation::Proceed
            });
        }
        {
            let s = self.clone();
            i.current.powersave.connect_state_set(move |_, on| {
                if !s.0.syncing.get() {
                    let id =
                        s.0.snap
                            .borrow()
                            .details
                            .as_ref()
                            .and_then(|d| d.connection_id.clone());
                    if let Some(id) = id {
                        s.act(move || snapshot::set_power_saving(&id, on), |_, _| {});
                    }
                }
                glib::Propagation::Proceed
            });
        }
        {
            let s = self.clone();
            portal_btn.connect_clicked(move |_| {
                let uri =
                    s.0.snap
                        .borrow()
                        .portal_uri
                        .clone()
                        .unwrap_or_else(|| "http://nmcheck.gnome.org/".into());
                if s.0.fixture.is_none() {
                    let _ = std::process::Command::new("xdg-open").arg(uri).spawn();
                }
            });
        }
        {
            let s = self.clone();
            i.scan_btn.connect_clicked(move |_| s.trigger_scan());
        }
        {
            let s = self.clone();
            i.more.connect_clicked(move |_| {
                s.0.show_all.set(!s.0.show_all.get());
                s.draw_list();
            });
        }
    }

    // ── Reading ────────────────────────────────────────────────────────

    /// Follow NetworkManager while the page is on screen, and not at all
    /// while it is not.
    fn on_screen(&self, shown: bool) {
        let i = &self.0;
        i.page_shown.set(shown);
        if !shown {
            // The Helm still shown keeps the watch, for the tile.
            if !i.helm_shown.get() {
                i.watch.borrow_mut().take();
            }
            // A fresh open ranks by signal again (`model::settle`).
            i.order.borrow_mut().clear();
            return;
        }
        self.watch();
        self.refresh();
        self.read_tailscale();
    }

    /// The Helm opened or closed: the watch follows it, so the Wi-Fi tile
    /// says what is true while the card is up, and nothing runs at rest.
    pub fn set_helm_shown(&self, shown: bool) {
        let i = &self.0;
        i.helm_shown.set(shown);
        if shown {
            self.watch();
            self.refresh();
        } else if !i.page_shown.get() {
            i.watch.borrow_mut().take();
        }
    }

    /// Tell `f` the Wi-Fi tile's status line (spec §9.1) and whether the
    /// radio is on (`None` when there is no radio to switch), on every draw.
    pub fn connect_tile_status(&self, f: impl Fn(&str, Option<bool>) + 'static) {
        *self.0.tile_status.borrow_mut() = Some(Box::new(f));
        let snap = self.0.snap.borrow().clone();
        self.draw_summary(&snap);
    }

    fn watch(&self) {
        let i = &self.0;
        if i.fixture.is_none() && i.watch.borrow().is_none() {
            let (tx, rx) = async_channel::bounded::<()>(1);
            *i.watch.borrow_mut() = Some(watch::start(tx));
            let weak = Rc::downgrade(&self.0);
            glib::spawn_future_local(async move {
                while rx.recv().await.is_ok() {
                    let Some(i) = weak.upgrade() else { break };
                    NetworkSection(i).changed();
                }
            });
        }
    }

    /// For work in flight (a read, a scan's patience, an action): it may
    /// outlast the Helm by seconds, and a strong handle keeps the page.
    fn downgrade(&self) -> std::rc::Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    /// A change signal: reread once the burst is over.
    fn changed(&self) {
        let i = &self.0;
        if i.settle.is_armed() {
            return;
        }
        let weak = self.downgrade();
        i.settle
            .arm(std::time::Duration::from_millis(SETTLE_MS), move || {
                if let Some(s) = weak.upgrade() {
                    NetworkSection(s).refresh();
                }
            });
    }

    /// Read the whole state and draw it. One read at a time; a request
    /// during a read runs once after it.
    pub fn refresh(&self) {
        let i = &self.0;
        if let Some(name) = &i.fixture {
            let snap = fixture::snapshot(name);
            if let Some(p) = fixture::pending(name) {
                *i.joining.borrow_mut() = Some(p);
            }
            *i.ts_status.borrow_mut() = fixture::tailscale(name);
            self.apply(snap);
            return;
        }
        if i.reading.replace(true) {
            i.reread.set(true);
            return;
        }
        let weak = self.downgrade();
        spawn_work(snapshot::read, move |snap| {
            let Some(s) = weak.upgrade().map(NetworkSection) else {
                return;
            };
            s.0.reading.set(false);
            s.apply(snap);
            if s.0.reread.replace(false) {
                s.refresh();
            }
        });
    }

    fn read_tailscale(&self) {
        if self.0.fixture.is_some() {
            return;
        }
        let weak = self.downgrade();
        spawn_work(tailscale::status, move |status| {
            let Some(s) = weak.upgrade().map(NetworkSection) else {
                return;
            };
            *s.0.ts_status.borrow_mut() = status;
            s.0.tailscale.update(s.0.ts_status.borrow().as_ref());
        });
    }

    /// Ask for a scan. The results arrive as change signals; the spinner
    /// runs until `LastScan` moves or [`SCAN_PATIENCE_S`] pass.
    pub fn trigger_scan(&self) {
        let i = &self.0;
        if !i.snap.borrow().wifi_enabled || i.scanning.get() {
            return;
        }
        i.scanning.set(true);
        i.scan_from.set(i.snap.borrow().last_scan);
        i.scan_spinner.set_visible(true);
        i.scan_spinner.start();
        i.scan_btn.set_sensitive(false);
        if i.fixture.is_some() {
            // Nothing to wait for: the fixture's list is the result.
            self.scan_done();
            return;
        }
        spawn_work(snapshot::request_scan, |_| {});
        let weak = self.downgrade();
        glib::timeout_add_seconds_local_once(SCAN_PATIENCE_S, move || {
            if let Some(s) = weak.upgrade() {
                NetworkSection(s).scan_done();
            }
        });
    }

    fn scan_done(&self) {
        let i = &self.0;
        if !i.scanning.replace(false) {
            return;
        }
        i.scan_spinner.stop();
        i.scan_spinner.set_visible(false);
        i.scan_btn.set_sensitive(true);
        self.draw_list();
    }

    // ── Acting ─────────────────────────────────────────────────────────

    /// Run `work` on a worker, then `on_done`, then reread; neither once the
    /// section is gone. Under a fixture, nothing runs.
    fn act(
        &self,
        work: impl FnOnce() -> NmResult + Send + 'static,
        on_done: impl FnOnce(&Self, &NmResult) + 'static,
    ) {
        if let Some(name) = &self.0.fixture {
            log::info!("network: fixture {name}: an action was asked for and not run");
            return;
        }
        let weak = self.downgrade();
        spawn_work(work, move |result| {
            if let NmResult::Failure(msg) = &result {
                log::info!("network: {msg}");
            }
            let Some(s) = weak.upgrade().map(NetworkSection) else {
                return;
            };
            on_done(&s, &result);
            s.refresh();
        });
    }

    fn ask(&self, ask: Ask) {
        let i = &self.0;
        *i.failure.borrow_mut() = None;
        let ssid = match &ask {
            Ask::Saved(id) => i
                .snap
                .borrow()
                .saved
                .iter()
                .find(|s| s.id == *id)
                .map_or_else(|| id.clone(), |s| s.ssid.clone()),
            Ask::Join(ssid, ..) => ssid.clone(),
        };
        *i.joining.borrow_mut() = Some(ssid.clone());
        self.draw_list();
        let fail = move |s: &Self, r: &NmResult| {
            if let NmResult::Failure(msg) = r {
                let reason = s.0.snap.borrow().wifi_reason;
                let (text, needs) = if reason != 0 {
                    (model::failure_text(reason), model::wants_password(reason))
                } else {
                    let m = msg.to_lowercase();
                    (msg.clone(), m.contains("password") || m.contains("secret"))
                };
                *s.0.failure.borrow_mut() = Some(Failure {
                    ssid: ssid.clone(),
                    text,
                    needs_password: needs,
                });
                *s.0.joining.borrow_mut() = None;
            } else {
                *s.0.joining.borrow_mut() = None;
            }
        };
        match ask {
            Ask::Saved(id) => self.act(move || snapshot::connect_saved(&id), fail),
            Ask::Join(ssid, pw, sec) => {
                self.act(move || snapshot::join(&ssid, &pw, &sec, false), fail)
            }
        }
    }

    fn toggle_vpn(&self, name: String, on: bool) {
        let n = name.clone();
        self.act(
            move || snapshot::vpn(&name, on),
            move |s, r| {
                s.0.vpns.set_error(
                    &n,
                    match r {
                        NmResult::Failure(m) => Some(m.clone()),
                        NmResult::Success => None,
                    },
                );
            },
        );
    }

    fn adapter(&self, ask: interfaces::AdapterAsk) {
        use swaypplet_devices::network;
        match ask {
            interfaces::AdapterAsk::Toggle(dev, on) => self.act(
                move || {
                    if on {
                        network::device_connect(&dev)
                    } else {
                        network::device_disconnect(&dev)
                    }
                },
                |_, _| {},
            ),
            interfaces::AdapterAsk::Ban(dev, ban) => {
                self.act(move || network::set_banned(&dev, ban), |_, _| {})
            }
            // Settings, not NetworkManager: stored on this thread, and the
            // list redrawn from the snapshot it already has.
            // Settings, not NetworkManager: stored on this thread; the
            // names redraw through `devices::observe` (`names_changed`).
            interfaces::AdapterAsk::Rename(mac, name) => {
                swaypplet_devices::rename(&swaypplet_devices::DeviceKey::Net(mac), &name);
            }
        }
    }

    fn tailscale(&self, ask: TailscaleAsk) {
        if self.0.fixture.is_some() {
            return;
        }
        let weak = self.downgrade();
        spawn_work(
            move || match ask {
                TailscaleAsk::Up(up) => tailscale::set_up(up),
                TailscaleAsk::ExitNode(ip) => tailscale::set_exit_node(ip.as_deref()),
            },
            move |r| {
                if let Err(e) = r {
                    log::info!("network: tailscale: {e}");
                }
                if let Some(s) = weak.upgrade() {
                    NetworkSection(s).read_tailscale();
                }
            },
        );
    }

    fn saved(&self, ask: SavedAsk) {
        match ask {
            SavedAsk::Autoconnect(id, on) => {
                self.act(move || snapshot::set_autoconnect(&id, on), |_, _| {})
            }
            SavedAsk::Forget(id) => self.act(move || snapshot::forget(&id), |_, _| {}),
        }
    }

    // ── Drawing ────────────────────────────────────────────────────────

    /// A device name may have changed: redraw what shows adapter names
    /// from the snapshot already held.
    fn names_changed(&self) {
        let i = &self.0;
        let snap = i.snap.borrow().clone();
        i.syncing.set(true);
        self.draw_current(&snap);
        i.syncing.set(false);
        i.adapters.update(&snap.interfaces);
        self.draw_summary(&snap);
    }

    fn apply(&self, snap: Snapshot) {
        let i = &self.0;
        // A join that ended: up, or failed with a reason.
        let joining = i.joining.borrow().clone();
        if let Some(ssid) = joining {
            let up = matches!(&snap.active, ActiveConnection::Wifi { ssid: s, .. } if *s == ssid);
            let failed = snap.activating.is_none()
                && matches!(snap.wifi_state, 30 | 120)
                && snap.wifi_reason != 0;
            if up {
                *i.joining.borrow_mut() = None;
                *i.failure.borrow_mut() = None;
            } else if failed {
                *i.failure.borrow_mut() = Some(Failure {
                    ssid: ssid.clone(),
                    text: model::failure_text(snap.wifi_reason),
                    needs_password: model::wants_password(snap.wifi_reason),
                });
                *i.joining.borrow_mut() = None;
            }
        }
        if i.scanning.get() && snap.last_scan > i.scan_from.get() {
            *i.snap.borrow_mut() = snap;
            self.scan_done();
        } else {
            *i.snap.borrow_mut() = snap;
        }
        let snap = i.snap.borrow().clone();

        i.syncing.set(true);
        self.draw_radios(&snap);
        self.draw_current(&snap);
        i.syncing.set(false);
        self.draw_list();
        i.vpn_box.set_visible(!snap.vpns.is_empty());
        i.vpns.update(&snap.vpns);
        i.tailscale.update(i.ts_status.borrow().as_ref());
        i.saved.update(&snap.saved);
        i.adapters.update(&snap.interfaces);
        i.adapters_box.set_visible(!snap.interfaces.is_empty());
        self.draw_summary(&snap);
    }

    fn draw_radios(&self, s: &Snapshot) {
        let i = &self.0;
        i.wifi_row.set_visible(s.has_wifi);
        i.wifi_switch.set_active(s.wifi_enabled);
        // A hardware switch outranks this one.
        i.wifi_switch.set_sensitive(!s.wifi_blocked);
        i.wifi_switch.set_state(s.wifi_enabled);
        let airplane = model::airplane(s);
        i.airplane.set_active(airplane);
        i.airplane.set_state(airplane);
        i.airplane_row
            .set_visible(s.has_wifi || s.bluetooth_powered.is_some());
        i.radios
            .set_visible(s.has_wifi || s.bluetooth_powered.is_some());
        // Why there are no networks to show, in its own words: the
        // service down is not "Wi-Fi is off" (A6).
        let note = off_note(s);
        i.off_note.set_visible(note.is_some());
        if let Some((title, sub)) = note {
            i.off_title.set_label(title);
            i.off_sub.set_label(sub);
        }
        i.list_box
            .set_visible(s.available && s.has_wifi && s.wifi_enabled);
    }

    fn draw_current(&self, s: &Snapshot) {
        let c = &self.0.current;
        let joining = s.activating.as_ref().map(|a| a.ssid.clone());
        match (&s.active, &joining) {
            (ActiveConnection::Wifi { ssid, signal, .. }, _) => {
                set_signal_glyph(&c.row.icon, signal_icon(*signal), signal_tone(*signal));
                c.row.title.set_label(ssid);
                c.disconnect.set_label("Disconnect");
                c.disconnect.set_visible(true);
                c.spinner.set_visible(false);
            }
            (ActiveConnection::Ethernet { device }, _) => {
                set_signal_glyph(&c.row.icon, ICON_ETHERNET, ui::Tone::Fg);
                // The adapter's name, as the Advanced list shows it; the
                // chipset and kernel name go to the details' Device line.
                let name = s
                    .interfaces
                    .iter()
                    .find(|i| &i.device == device)
                    .map(|i| display_name(&i.label, i.mac.as_deref()))
                    .unwrap_or_else(|| format!("Wired · {device}"));
                c.row.title.set_label(&name);
                c.disconnect.set_visible(false);
                c.spinner.set_visible(false);
            }
            (ActiveConnection::Disconnected, Some(ssid)) => {
                set_signal_glyph(&c.row.icon, signal_icon(60), ui::Tone::Fg);
                c.row.title.set_label(ssid);
                c.disconnect.set_label("Cancel");
                c.disconnect.set_visible(true);
                c.spinner.set_visible(true);
                c.spinner.start();
            }
            (ActiveConnection::Disconnected, None) => {
                c.card.set_visible(false);
                return;
            }
        }
        c.card.set_visible(true);

        let (sub, tone) = match (&s.active, &s.activating) {
            (ActiveConnection::Disconnected, Some(a)) => (a.stage.to_string(), ui::Tone::Accent),
            _ => (
                model::active_subtitle(&s.connectivity, s.details.as_ref()),
                match s.connectivity {
                    ConnectivityState::Full | ConnectivityState::Unknown => ui::Tone::Muted,
                    _ => ui::Tone::Warning,
                },
            ),
        };
        c.row.subtitle.set_label(&sub);
        c.row.subtitle.set_visible(true);
        ui::set_tone(&c.row.subtitle, tone);
        c.portal
            .set_visible(matches!(s.connectivity, ConnectivityState::Portal));

        ui::clear_children(&c.lines);
        if let Some(d) = &s.details {
            let add = |k: &str, v: &str| {
                let l = ui::text(&format!("{k:<9} {v}"), ui::Text::Caption, ui::Tone::Muted);
                ui::set_mono(&l, true);
                l.set_xalign(0.0);
                l.set_selectable(true);
                c.lines.append(&l);
            };
            if let Some(v) = &d.ip4 {
                add("Address", v);
            }
            if let Some(v) = &d.ip6 {
                add("IPv6", v);
            }
            if let Some(v) = &d.gateway {
                add("Gateway", v);
            }
            if !d.dns.is_empty() {
                add("DNS", &d.dns.join(", "));
            }
            let mut link = Vec::new();
            if let Some(b) = d.bitrate_mbps.filter(|b| *b > 0) {
                link.push(format!("{b} Mb/s"));
            }
            if let Some(f) = d.freq_mhz {
                link.push(format!("{f} MHz"));
            }
            if !d.security.is_empty() {
                link.push(d.security.clone());
            }
            if !link.is_empty() {
                add("Link", &link.join(" · "));
            }
            if let ActiveConnection::Ethernet { device } = &s.active {
                let chipset = s
                    .interfaces
                    .iter()
                    .find(|i| &i.device == device)
                    .and_then(|i| i.chipset.clone());
                add(
                    "Device",
                    &match chipset {
                        Some(c) => format!("{c} · {device}"),
                        None => device.clone(),
                    },
                );
            }
            if let Some(v) = &d.hw_address {
                add("Hardware", v);
            }
            let wifi = matches!(s.active, ActiveConnection::Wifi { .. });
            c.metered_row.set_visible(d.connection_id.is_some());
            c.metered.set_active(d.metered.is_metered());
            c.metered.set_state(d.metered.is_metered());
            c.powersave_row
                .set_visible(wifi && d.connection_id.is_some());
            c.powersave.set_active(d.power_saving);
            c.powersave.set_state(d.power_saving);
        } else {
            c.metered_row.set_visible(false);
            c.powersave_row.set_visible(false);
        }
    }

    /// Add, update, remove and (rarely) reorder the rows.
    fn draw_list(&self) {
        let i = &self.0;
        let snap = i.snap.borrow().clone();
        // The network in use, or the one coming up, has the card above; it
        // is not a row too.
        let coming = snap.activating.as_ref().map(|a| a.ssid.as_str());
        let fresh: Vec<_> = snap
            .networks
            .iter()
            .filter(|n| !n.in_use && Some(n.ssid.as_str()) != coming)
            .cloned()
            .collect();
        let settled = model::settle(&i.order.borrow(), fresh);
        let order: Vec<String> = settled.iter().map(|n| n.ssid.clone()).collect();

        let ask: Rc<dyn Fn(Ask)> = {
            let weak = Rc::downgrade(&self.0);
            Rc::new(move |a| {
                if let Some(i) = weak.upgrade() {
                    NetworkSection(i).ask(a);
                }
            })
        };
        let joining = i.joining.borrow().clone();
        let failure = i.failure.borrow().clone();
        let mut rows = i.rows.borrow_mut();
        rows.retain(|ssid, row| {
            let keep = order.contains(ssid);
            if !keep {
                i.list.remove(&row.list_row);
            }
            keep
        });
        let reorder = *i.order.borrow() != order;
        for n in &settled {
            match rows.get(&n.ssid) {
                Some(r) => r.update(n, &snap, joining.as_deref(), failure.as_ref()),
                None => {
                    let r = WifiRow::new(n, &snap, ask.clone());
                    r.update(n, &snap, joining.as_deref(), failure.as_ref());
                    rows.insert(n.ssid.clone(), r);
                }
            }
        }
        if reorder {
            // Detach and re-append in order. Rows keep their widgets, so a
            // field being typed in keeps its text.
            for n in &settled {
                let r = &rows[&n.ssid];
                if r.list_row.parent().is_some() {
                    i.list.remove(&r.list_row);
                }
                i.list.append(&r.list_row);
            }
            *i.order.borrow_mut() = order.clone();
        }
        let all = i.show_all.get();
        for (k, n) in settled.iter().enumerate() {
            rows[&n.ssid]
                .list_row
                .set_visible(all || k < FIRST_ROWS || joining.as_deref() == Some(n.ssid.as_str()));
        }
        i.more.set_visible(settled.len() > FIRST_ROWS);
        i.more.set_label(
            if all {
                "Show fewer".to_string()
            } else {
                format!("Show all {}", settled.len())
            }
            .as_str(),
        );
        i.empty.set_visible(settled.is_empty());
        i.empty.set_label(if i.scanning.get() {
            "Looking for networks…"
        } else {
            "No other networks in range"
        });
    }

    fn draw_summary(&self, s: &Snapshot) {
        let i = &self.0;
        if let Some(f) = i.tile_status.borrow().as_ref() {
            let on = (s.available && s.has_wifi).then_some(s.wifi_enabled);
            f(&wifi_tile_status(s), on);
        }
        let (icon, text) = if !s.available {
            (ICON_DISCONNECTED, "Unavailable".to_string())
        } else if model::airplane(s) {
            ("󰀝", "Airplane mode".to_string())
        } else if let Some(a) = &s.activating {
            (signal_icon(60), format!("{}…", a.ssid))
        } else {
            match &s.active {
                ActiveConnection::Wifi { ssid, signal, .. } => {
                    let mut t = ssid.clone();
                    match s.connectivity {
                        ConnectivityState::Portal => t.push_str(" · Sign in"),
                        ConnectivityState::Limited | ConnectivityState::None => {
                            t.push_str(" · No internet")
                        }
                        _ => {}
                    }
                    (signal_icon(*signal), t)
                }
                // The adapter's name, as Wi-Fi shows the network's.
                ActiveConnection::Ethernet { device } => (
                    ICON_ETHERNET,
                    s.interfaces
                        .iter()
                        .find(|i| &i.device == device)
                        .map(|i| display_name(&i.label, i.mac.as_deref()))
                        .unwrap_or_else(|| "Wired".to_string()),
                ),
                ActiveConnection::Disconnected if !s.wifi_enabled => {
                    (ICON_DISCONNECTED, "Off".to_string())
                }
                ActiveConnection::Disconnected => (ICON_DISCONNECTED, "Not connected".to_string()),
            }
        };
        i.section.icon.set_label(icon);
        i.section.summary.set_label(&text);
    }

    /// The page's default (spec §4.2): the first network row shown, and
    /// what Enter does there, which is something only when its verb is Join.
    pub fn first_network(&self) -> Option<crate::PageDefault> {
        let i = &self.0;
        let order = i.order.borrow();
        let rows = i.rows.borrow();
        let ssid = order
            .iter()
            .find(|s| rows.get(*s).is_some_and(|r| r.list_row.is_visible()))?;
        let row = &rows[ssid];
        let act = row.joins().then(|| {
            let weak = Rc::downgrade(&self.0);
            let ssid = ssid.clone();
            Rc::new(move || {
                // Out of the borrow first: the join redraws the rows.
                let act = weak
                    .upgrade()
                    .and_then(|i| i.rows.borrow().get(&ssid).map(|r| r.activator()));
                if let Some(act) = act {
                    act();
                }
            }) as Rc<dyn Fn()>
        });
        Some((row.list_row.clone().upcast(), act))
    }

    pub fn expand_for_page(&self) {
        self.0.section.show_as_page();
        self.trigger_scan();
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.0.section.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tile_says_why_wifi_is_in_its_state() {
        let st =
            |name: &str| wifi_tile_status(&swaypplet_devices::network::fixture::snapshot(name));
        assert_eq!(st(""), "Björkhagen 5G");
        assert_eq!(st("connecting"), "Joining Björkhagen 5G…");
        assert_eq!(st("airplane"), "Airplane mode");
        assert_eq!(st("service-down"), "");
        let mut off = swaypplet_devices::network::fixture::snapshot("");
        off.wifi_enabled = false;
        off.active = ActiveConnection::Ethernet {
            device: "enp0s31f6".into(),
        };
        assert_eq!(wifi_tile_status(&off), "Off · on Ethernet");
        off.active = ActiveConnection::Disconnected;
        assert_eq!(wifi_tile_status(&off), "Off");
    }

    #[test]
    fn the_page_says_why_it_shows_no_networks() {
        let on = swaypplet_devices::network::fixture::snapshot("");
        assert_eq!(off_note(&on), None);
        let title = |name: &str| {
            off_note(&swaypplet_devices::network::fixture::snapshot(name)).map(|n| n.0)
        };
        assert_eq!(
            title("service-down"),
            Some("The network service isn't answering")
        );
        assert_eq!(title("no-wifi"), Some("No Wi-Fi hardware"));
        assert_eq!(title("blocked"), Some("Wi-Fi is off at a hardware switch"));
        assert_eq!(title("airplane"), Some("Wi-Fi is off"));
    }
}
