//! Bluetooth section: power, connected devices, your devices, and nearby
//! ones while the section is on screen.
//!
//! State comes from [`swaypplet_devices::bluetooth`], which follows BlueZ's
//! signals, so a device that connects by itself appears here without a
//! refresh, and what a device is doing (connecting, pairing, a code to
//! confirm, why it failed) is part of that state rather than of the row's
//! widgets. Rows are kept per device and updated in place; a group is
//! rebuilt only when who is in it changes, so a button never loses focus
//! to an unrelated battery reading.
//!
//! Scanning follows the section's visibility: it starts when the section is
//! mapped (its sheet on screen) and stops when it is unmapped. No timer.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_devices::bluetooth::blocking::Device;
use swaypplet_devices::bluetooth::{BluetoothService, BtState, Command, Op};
use swaypplet_ui::ui;
use swaypplet_ui::ui::icons;

/// The glyph for a device, from BlueZ's `Icon` hint.
pub fn device_icon(hint: Option<&str>) -> &'static str {
    match hint.unwrap_or_default() {
        h if h.contains("headset") => icons::HEADSET,
        h if h.contains("headphone") || h.starts_with("audio") => icons::HEADPHONES,
        h if h.contains("keyboard") => icons::KEYBOARD,
        h if h.contains("mouse") || h.contains("tablet") => icons::MOUSE,
        h if h.contains("phone") => icons::PHONE,
        h if h.contains("watch") => icons::WATCH,
        h if h.contains("gaming") || h.contains("joystick") => icons::GAMEPAD,
        h if h.contains("computer") => icons::COMPUTER,
        h if h.contains("video") || h.contains("display") => icons::TV,
        _ => icons::BLUETOOTH,
    }
}

/// Which list a device belongs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Connected,
    Mine,
    Nearby,
}

/// Where each device goes, in order. Nearby shows only named devices seen
/// by a scan (or with something under way), strongest first: an address
/// alone is not something a person can pick.
pub fn grouped(state: &BtState) -> Vec<(Group, &Device)> {
    let mut out: Vec<(Group, &Device)> = Vec::new();
    for d in &state.snapshot.devices {
        let group = if d.connected {
            Group::Connected
        } else if d.paired {
            Group::Mine
        } else if d.named && (d.rssi.is_some() || state.ops.contains_key(&d.mac)) {
            Group::Nearby
        } else {
            continue;
        };
        out.push((group, d));
    }
    let order = |g: &Group| match g {
        Group::Connected => 0,
        Group::Mine => 1,
        Group::Nearby => 2,
    };
    out.sort_by(|(ga, a), (gb, b)| {
        order(ga).cmp(&order(gb)).then_with(|| match ga {
            Group::Nearby => b.rssi.cmp(&a.rssi),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        })
    });
    out
}

/// The line under a device's name, and its tone.
pub fn subtitle(d: &Device, group: Group, op: Option<&Op>) -> (String, ui::Tone) {
    match op {
        Some(Op::Connecting) => ("Connecting…".into(), ui::Tone::Muted),
        Some(Op::Disconnecting) => ("Disconnecting…".into(), ui::Tone::Muted),
        Some(Op::Pairing) => ("Pairing…".into(), ui::Tone::Muted),
        Some(Op::Forgetting) => ("Forgetting…".into(), ui::Tone::Muted),
        Some(Op::Confirm(code)) => (format!("Does {} show {code}?", d.name), ui::Tone::Fg),
        Some(Op::Show(code)) => (format!("Type {code} on it, then Enter"), ui::Tone::Fg),
        Some(Op::Failed(why)) => (why.clone(), ui::Tone::Danger),
        None => match (group, d.battery) {
            (Group::Connected, Some(p)) => {
                (format!("{} {p} %", icons::battery(p)), ui::Tone::Muted)
            }
            (Group::Connected, None) => ("Connected".into(), ui::Tone::Muted),
            (Group::Mine, _) => ("Not connected".into(), ui::Tone::Faint),
            (Group::Nearby, _) => ("Not paired".into(), ui::Tone::Faint),
        },
    }
}

/// What the second button on a row does.
#[derive(Clone)]
enum Secondary {
    Hidden,
    Send(&'static str, Command),
}

struct DeviceRow {
    /// The row and, under it, its fold.
    root: gtk4::Box,
    row: ui::Row,
    primary: gtk4::Button,
    secondary: gtk4::Button,
    /// The row's ⌄: folds out Rename and Forget under the row, so a row
    /// shows one or two actions instead of four (R1-20).
    more: gtk4::Button,
    rename_item: gtk4::Button,
    forget_item: gtk4::Button,
    action: Rc<RefCell<Option<Command>>>,
    second: Rc<RefCell<Secondary>>,
}

impl DeviceRow {
    fn new(service: &Rc<BluetoothService>, d: &Device) -> Self {
        let row = ui::row(device_icon(d.icon_hint.as_deref()), &d.name, "");
        let primary = ui::button_with(
            ui::Face::Label("Connect"),
            ui::Kind::Secondary,
            ui::Size::Small,
        );
        let secondary = ui::button_with(ui::Face::Label("Forget"), ui::Kind::Flat, ui::Size::Small);
        // Rename writes BlueZ's alias, which every Bluetooth UI on the
        // machine (and the audio page's name for it) then shows.
        let rename = {
            let (service, mac, title) = (service.clone(), d.mac.clone(), row.title.downgrade());
            crate::rename::button(
                &row.title,
                move || {
                    title
                        .upgrade()
                        .map(|t| t.label().to_string())
                        .unwrap_or_default()
                },
                "The device's own name",
                move |alias| {
                    service.send(Command::Rename {
                        mac: mac.clone(),
                        alias,
                    })
                },
            )
        };
        // The rename button only carries the inline editor; the menu's
        // Rename… presses it.
        rename.set_visible(false);
        row.end.append(&rename);
        row.end.append(&primary);
        row.end.append(&secondary);
        let action: Rc<RefCell<Option<Command>>> = Rc::default();
        let second = Rc::new(RefCell::new(Secondary::Hidden));

        // The fold: Rename and Forget under the row, inline on the page's
        // glass (the `⋯` popover was a separate surface).
        let fold_line = ui::hbox(2);
        fold_line.add_css_class("deck-fold");
        let rename_item =
            ui::button_with(ui::Face::Label("Rename"), ui::Kind::Flat, ui::Size::Small);
        // Forget asks on its own face (`ui::arm`, 3 s).
        let forget_item = ui::button_with(
            ui::Face::Label("Forget"),
            ui::Kind::Destructive,
            ui::Size::Small,
        );
        fold_line.append(&rename_item);
        fold_line.append(&forget_item);
        let fold = ui::revealer(
            gtk4::RevealerTransitionType::SlideDown,
            swaypplet_tokens::motion::EXPAND,
        );
        fold.set_child(Some(&fold_line));
        let more = ui::button_with(
            ui::Face::Icon {
                child: gtk4::Image::from_icon_name("pan-down-symbolic").upcast_ref(),
                tooltip: "Rename or forget",
            },
            ui::Kind::Flat,
            ui::Size::Small,
        );
        // Weak throughout: `set_open` lives in handlers on `more` and inside
        // `fold`, so strong handles here made the row hold itself, and every
        // row the list rebuilt stayed alive for the life of the process.
        let set_open = {
            let (fold, more) = (fold.downgrade(), more.downgrade());
            Rc::new(move |open: bool| {
                if let Some(fold) = fold.upgrade() {
                    fold.set_reveal_child(open);
                }
                if let Some(more) = more.upgrade() {
                    if open {
                        more.add_css_class("open");
                    } else {
                        more.remove_css_class("open");
                    }
                }
            })
        };
        {
            let (set_open, fold) = (set_open.clone(), fold.downgrade());
            more.connect_clicked(move |_| {
                if let Some(fold) = fold.upgrade() {
                    set_open(!fold.reveals_child());
                }
            });
        }
        {
            let (set_open, rename) = (set_open.clone(), rename.downgrade());
            rename_item.connect_clicked(move |_| {
                set_open(false);
                if let Some(rename) = rename.upgrade() {
                    rename.emit_clicked();
                }
            });
        }
        {
            let (set_open, service, mac) = (set_open.clone(), service.clone(), d.mac.clone());
            ui::arm(
                &forget_item,
                "Forget? It needs pairing again · Press again",
                move |_| {
                    set_open(false);
                    service.send(Command::Forget(mac.clone()));
                },
            );
        }
        // Esc in the fold folds it and puts focus back on its ⌄ (the Esc
        // ladder's second step); an armed Forget takes Esc first.
        {
            let keys = gtk4::EventControllerKey::new();
            let (set_open, more) = (set_open.clone(), more.downgrade());
            keys.connect_key_pressed(move |_, key, _, _| {
                if key != gtk4::gdk::Key::Escape {
                    return glib::Propagation::Proceed;
                }
                set_open(false);
                if let Some(more) = more.upgrade() {
                    more.grab_focus();
                }
                glib::Propagation::Stop
            });
            fold_line.add_controller(keys);
        }
        row.end.append(&more);
        let root = ui::vbox(0);
        root.append(&row.root);
        root.append(&fold);
        {
            let (service, action) = (service.clone(), action.clone());
            primary.connect_clicked(move |_| {
                if let Some(c) = action.borrow().clone() {
                    service.send(c);
                }
            });
        }
        {
            let (service, second) = (service.clone(), second.clone());
            secondary.connect_clicked(move |_| {
                let what = second.borrow().clone();
                match what {
                    Secondary::Hidden => {}
                    Secondary::Send(_, c) => service.send(c),
                }
            });
        }
        DeviceRow {
            root,
            row,
            primary,
            secondary,
            more,
            rename_item,
            forget_item,
            action,
            second,
        }
    }

    fn update(&self, d: &Device, group: Group, op: Option<&Op>) {
        self.row.title.set_label(&d.name);
        // The address stays findable behind an alias.
        self.row.title.set_tooltip_text(Some(&d.mac));
        // A nearby device is a passing object; a paired one keeps its alias.
        let (can_rename, can_forget) = (d.paired, group != Group::Nearby);
        self.rename_item.set_visible(can_rename);
        // A device you do not own has nothing to forget.
        self.forget_item.set_visible(can_forget);
        self.row.icon.set_label(device_icon(d.icon_hint.as_deref()));
        ui::set_selected(&self.row.root, group == Group::Connected);
        ui::set_busy(&self.row.root, op.is_some_and(Op::busy));
        let (text, tone) = subtitle(d, group, op);
        self.row.subtitle.set_label(&text);
        ui::set_text_style(&self.row.subtitle, ui::Text::Caption, tone);
        self.row.subtitle.set_visible(!text.is_empty());
        // A reason or a code is read whole; a status fits one line.
        let whole = matches!(op, Some(Op::Failed(_) | Op::Confirm(_) | Op::Show(_)));
        self.row.subtitle.set_wrap(whole);
        self.row.subtitle.set_ellipsize(if whole {
            gtk4::pango::EllipsizeMode::None
        } else {
            gtk4::pango::EllipsizeMode::End
        });

        let mac = d.mac.clone();
        let (primary, second) = {
            match op {
                Some(Op::Confirm(_)) => (
                    Some((
                        "Pair",
                        Command::Answer {
                            mac: mac.clone(),
                            accept: true,
                        },
                        ui::Kind::Primary,
                    )),
                    Secondary::Send("Cancel", Command::Answer { mac, accept: false }),
                ),
                Some(Op::Failed(_)) => {
                    let retry = match group {
                        Group::Connected => Command::Disconnect(mac.clone()),
                        Group::Mine => Command::Connect(mac.clone()),
                        Group::Nearby => Command::Pair(mac.clone()),
                    };
                    (
                        Some(("Try again", retry, ui::Kind::Secondary)),
                        Secondary::Send("Dismiss", Command::Dismiss(mac)),
                    )
                }
                Some(_) => (None, Secondary::Hidden),
                None => {
                    let (label, command) = match group {
                        Group::Connected => ("Disconnect", Command::Disconnect(mac)),
                        Group::Mine => ("Connect", Command::Connect(mac)),
                        Group::Nearby => ("Pair", Command::Pair(mac)),
                    };
                    // Forget lives in the row's menu.
                    (
                        Some((label, command, ui::Kind::Secondary)),
                        Secondary::Hidden,
                    )
                }
            }
        };

        match primary {
            Some((label, command, kind)) => {
                self.primary.set_visible(true);
                self.primary.set_label(label);
                ui::set_button_kind(&self.primary, kind);
                *self.action.borrow_mut() = Some(command);
            }
            None => {
                self.primary.set_visible(false);
                *self.action.borrow_mut() = None;
            }
        }
        let label = match &second {
            Secondary::Hidden => None,
            Secondary::Send(label, _) => Some(*label),
        };
        self.secondary.set_visible(label.is_some());
        // The menu steps aside while the row asks a question of its own.
        let quiet = matches!(op, Some(Op::Confirm(_) | Op::Failed(_)));
        // Not `is_visible()`: that asks the closed popover too.
        self.more.set_visible(!quiet && (can_rename || can_forget));
        if let Some(label) = label {
            self.secondary.set_label(label);
        }
        *self.second.borrow_mut() = second;
    }
}

struct Widgets {
    section: ui::Section,
    power: gtk4::Switch,
    /// The power switch's row: gone while there is nothing to switch.
    power_row: gtk4::Box,
    off_note: gtk4::Label,
    /// No adapter, or no Bluetooth service: said in place of everything.
    unavailable: gtk4::Box,
    /// A search that found no one new, with a way to look again.
    nothing: gtk4::Box,
    /// When this look for new devices began: on show, and on Look again.
    look_from: Cell<Option<std::time::Instant>>,
    /// The one wake-up that says "nothing found" once a look has run long
    /// enough; it lives only while the page is on screen.
    look_timer: RefCell<Option<glib::SourceId>>,
    lists: Vec<(Group, gtk4::Box, gtk4::Label)>,
    rows: RefCell<HashMap<String, DeviceRow>>,
    /// Who is in each group, in order, as last drawn.
    members: RefCell<HashMap<Group, Vec<String>>>,
    /// Set while this code moves the switch, so it is not read as a click.
    updating: Cell<bool>,
}

/// How long a look for new devices runs before it says it found nothing.
/// Its one wake-up (`BluetoothSection::look`) lives only while the page is
/// on screen.
const LOOK_FOR: std::time::Duration = std::time::Duration::from_secs(12);

pub struct BluetoothSection {
    widgets: Rc<Widgets>,
    service: Rc<BluetoothService>,
    /// The Helm's Bluetooth tile's status line, told on every draw.
    tile_status: crate::TileStatus,
}

impl BluetoothSection {
    pub fn new(service: Rc<BluetoothService>) -> Rc<Self> {
        let section = ui::section(icons::BLUETOOTH, "Bluetooth", "");
        ui::glyph::adopt(&section.icon, ui::Text::Title, ui::Tone::Fg);

        let (power_row, power) = ui::switch_row("Bluetooth", "");
        section.body.append(&power_row.root);
        let off_note = ui::text(
            "Turn Bluetooth on to use your devices and find new ones.",
            ui::Text::Caption,
            ui::Tone::Faint,
        );
        off_note.set_wrap(true);
        off_note.set_xalign(0.0);
        section.body.append(&off_note);

        let unavailable = ui::vbox(1);
        let un_title = ui::text("Bluetooth is unavailable", ui::Text::Body, ui::Tone::Fg);
        ui::set_weight(&un_title, ui::Weight::Strong);
        un_title.set_xalign(0.0);
        let un_why = ui::text(
            "There is no adapter, or the Bluetooth service isn't running.",
            ui::Text::Label,
            ui::Tone::Muted,
        );
        un_why.set_wrap(true);
        un_why.set_xalign(0.0);
        unavailable.append(&un_title);
        unavailable.append(&un_why);
        unavailable.set_visible(false);
        section.body.append(&unavailable);

        let mut lists = Vec::new();
        for (group, title) in [
            (Group::Connected, "Connected"),
            (Group::Mine, "My devices"),
            (Group::Nearby, "Nearby"),
        ] {
            let head = ui::overline(title, ui::Tone::Muted);
            head.set_xalign(0.0);
            let list = ui::vbox(1);
            section.body.append(&head);
            section.body.append(&list);
            lists.push((group, list, head));
        }

        // Nobody new turned up: say what to do, and offer to look again.
        let nothing = ui::hbox(3);
        let nothing_text = ui::text(
            "Nothing new nearby. Put the device in pairing mode, then look again.",
            ui::Text::Label,
            ui::Tone::Muted,
        );
        nothing_text.set_wrap(true);
        nothing_text.set_xalign(0.0);
        nothing_text.set_hexpand(true);
        let look_again = ui::button_with(
            ui::Face::Label("Look again"),
            ui::Kind::Secondary,
            ui::Size::Small,
        );
        look_again.set_valign(gtk4::Align::Center);
        nothing.append(&nothing_text);
        nothing.append(&look_again);
        nothing.set_visible(false);
        section.body.append(&nothing);

        // A full manager when one is installed, for what the panel does not
        // do (renaming, device classes). Hidden when there is none.
        let manager = ui::button("Bluetooth manager…", ui::Kind::Secondary);
        manager.set_halign(gtk4::Align::Start);
        manager.set_visible(glib::find_program_in_path("blueman-manager").is_some());
        manager.connect_clicked(|_| {
            let _ = std::process::Command::new("blueman-manager").spawn();
        });
        section.body.append(&manager);

        let widgets = Rc::new(Widgets {
            section,
            power,
            power_row: power_row.root.clone(),
            off_note,
            unavailable,
            nothing,
            look_from: Cell::new(None),
            look_timer: RefCell::default(),
            lists,
            rows: RefCell::default(),
            members: RefCell::default(),
            updating: Cell::new(false),
        });

        {
            let (w, service) = (widgets.clone(), service.clone());
            widgets.power.connect_active_notify(move |s| {
                if !w.updating.get() {
                    service.send(Command::Power(s.is_active()));
                }
            });
        }
        let this = Rc::new(BluetoothSection {
            widgets,
            service,
            tile_status: RefCell::default(),
        });
        // Scan while on screen, and only then.
        {
            let weak = Rc::downgrade(&this);
            this.widgets.section.root.connect_map(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.look();
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            this.widgets.section.root.connect_unmap(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.service.send(Command::Discover(false));
                    if let Some(t) = this.widgets.look_timer.borrow_mut().take() {
                        t.remove();
                    }
                    this.widgets.look_from.set(None);
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            look_again.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.service.send(Command::Discover(false));
                    this.look();
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            this.service
                .changes()
                .watch(&this.widgets.section.root, move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.draw();
                    }
                });
        }
        this.draw();
        this
    }

    /// Start a look for new devices, and wake once it has run long
    /// enough to say it found nothing.
    fn look(self: &Rc<Self>) {
        self.service.send(Command::Discover(true));
        self.widgets.look_from.set(Some(std::time::Instant::now()));
        if let Some(t) = self.widgets.look_timer.borrow_mut().take() {
            t.remove();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(LOOK_FOR, move || {
            if let Some(this) = weak.upgrade() {
                this.widgets.look_timer.borrow_mut().take();
                this.draw();
            }
        });
        *self.widgets.look_timer.borrow_mut() = Some(timer);
        self.draw();
    }

    fn draw(&self) {
        let state = self.service.state();
        let w = &self.widgets;
        let snap = &state.snapshot;

        w.updating.set(true);
        w.power.set_active(snap.powered);
        w.power.set_sensitive(snap.available);
        w.updating.set(false);

        // Unavailable: no switch to offer, and the reason in its place.
        w.power_row.set_visible(snap.available);
        w.unavailable.set_visible(!snap.available);
        let on = snap.available && snap.powered;
        w.off_note.set_visible(snap.available && !snap.powered);
        let groups = if on { grouped(&state) } else { Vec::new() };

        let connected: Vec<&Device> = groups
            .iter()
            .filter(|(g, _)| *g == Group::Connected)
            .map(|(_, d)| *d)
            .collect();
        let (icon, summary) = if !snap.available {
            (icons::BLUETOOTH_OFF, "Unavailable".to_string())
        } else if !snap.powered {
            (icons::BLUETOOTH_OFF, "Off".to_string())
        } else {
            match connected.as_slice() {
                [] => (icons::BLUETOOTH, "On".to_string()),
                [d] => (
                    icons::BLUETOOTH_CONNECTED,
                    match d.battery {
                        Some(p) => format!("{} · {p} %", d.name),
                        None => d.name.clone(),
                    },
                ),
                many => (
                    icons::BLUETOOTH_CONNECTED,
                    format!("{} devices", many.len()),
                ),
            }
        };
        w.section.icon.set_label(icon);
        w.section.summary.set_label(&summary);
        if let Some(f) = self.tile_status.borrow().as_ref() {
            let names: Vec<&str> = connected.iter().map(|d| d.name.as_str()).collect();
            f(
                &bt_tile_status(snap.available, snap.powered, &names),
                snap.available.then_some(snap.powered),
            );
        }

        // The rows only while they can be seen. A scan (a phone companion's
        // BLE agent starts one every couple of minutes) changes the nearby
        // list every few seconds, and rebuilding rows nobody sees costs
        // allocations all day. The map hook's `look` draws them on arrival.
        if !w.section.root.is_mapped() {
            return;
        }

        // A look that has run its time with nobody new is a look that
        // found nothing.
        let looked_long = w.look_from.get().is_some_and(|t| t.elapsed() >= LOOK_FOR);
        for (group, list, head) in &w.lists {
            let members: Vec<&Device> = groups
                .iter()
                .filter(|(g, _)| g == group)
                .map(|(_, d)| *d)
                .collect();
            let macs: Vec<String> = members.iter().map(|d| d.mac.clone()).collect();
            let searching = *group == Group::Nearby && on && snap.discovering && !looked_long;
            head.set_visible(!macs.is_empty() || searching);
            if *group == Group::Nearby {
                // An overline is upper case (`ui::overline`); a relabel
                // has to say so itself.
                head.set_label(
                    &if searching {
                        "Nearby · searching…"
                    } else {
                        "Nearby"
                    }
                    .to_uppercase(),
                );
            }

            let changed = w.members.borrow().get(group) != Some(&macs);
            let mut rows = w.rows.borrow_mut();
            if changed {
                ui::clear_children(&list);
                for d in &members {
                    // A row that moved from another group starts fresh.
                    rows.remove(&d.mac);
                }
            }
            for d in &members {
                let row = rows
                    .entry(d.mac.clone())
                    .or_insert_with(|| DeviceRow::new(&self.service, d));
                if changed {
                    list.append(&row.root);
                }
                row.update(d, *group, state.ops.get(&d.mac));
            }
            w.members.borrow_mut().insert(*group, macs);
        }
        let nearby = groups.iter().any(|(g, _)| *g == Group::Nearby);
        w.nothing.set_visible(
            on && !nearby && (looked_long || !snap.discovering && w.look_from.get().is_some()),
        );
        let listed: HashSet<&String> = groups.iter().map(|(_, d)| &d.mac).collect();
        w.rows.borrow_mut().retain(|mac, _| listed.contains(mac));
    }

    /// Tell `f` the Bluetooth tile's status line (spec §9.1) on every draw:
    /// the service pushes, so it is always live.
    /// `f` also hears whether the adapter is powered (`None` without one).
    pub fn connect_tile_status(&self, f: impl Fn(&str, Option<bool>) + 'static) {
        *self.tile_status.borrow_mut() = Some(Box::new(f));
        self.draw();
    }

    /// Kept for the panel's open hook; the state is already current.
    pub fn refresh(&self) {
        self.draw();
    }

    /// The page's default (spec §4.2): the first device row's verb, which
    /// Enter presses only when it is Connect: Disconnect never acts on Enter.
    pub fn first_device(&self) -> Option<crate::PageDefault> {
        let w = &self.widgets;
        let members = w.members.borrow();
        let rows = w.rows.borrow();
        for (group, _, _) in &w.lists {
            let Some(mac) = members.get(group).and_then(|m| m.first()) else {
                continue;
            };
            let row = rows.get(mac)?;
            let primary = row.primary.clone();
            let connect = primary.is_visible() && primary.label().as_deref() == Some("Connect");
            let act = connect.then(|| {
                let p = primary.clone();
                Rc::new(move || p.emit_clicked()) as Rc<dyn Fn()>
            });
            let at: gtk4::Widget = if primary.is_visible() {
                primary.upcast()
            } else {
                row.row.root.clone().upcast()
            };
            return Some((at, act));
        }
        None
    }

    pub fn expand_for_page(&self) {
        self.widgets.section.show_as_page();
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.widgets.section.root
    }
}

/// The Bluetooth tile's status line (spec §9.1): the device connected, how
/// many, "On" with none, "Off"; empty when unavailable (the tile says why).
pub fn bt_tile_status(available: bool, powered: bool, connected: &[&str]) -> String {
    match (available, powered, connected) {
        (false, ..) => String::new(),
        (true, false, _) => "Off".to_string(),
        (true, true, []) => "On".to_string(),
        (true, true, [one]) => (*one).to_string(),
        (true, true, many) => format!("{} devices", many.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tile_says_what_is_connected() {
        assert_eq!(bt_tile_status(true, true, &["WH-1000XM6"]), "WH-1000XM6");
        assert_eq!(bt_tile_status(true, true, &["A", "B"]), "2 devices");
        assert_eq!(bt_tile_status(true, true, &[]), "On");
        assert_eq!(bt_tile_status(true, false, &[]), "Off");
        assert_eq!(bt_tile_status(false, false, &[]), "");
    }
    use swaypplet_devices::bluetooth::blocking::Snapshot;

    fn dev(mac: &str, name: &str, connected: bool, paired: bool, rssi: Option<i16>) -> Device {
        Device {
            path: format!("/org/bluez/hci0/dev_{}", mac.replace(':', "_")),
            mac: mac.into(),
            name: name.into(),
            icon_hint: None,
            connected,
            paired,
            trusted: paired,
            battery: None,
            rssi,
            named: true,
        }
    }

    /// The list rebuilds every row of a group whose members or order
    /// changed, which during a scan is every few seconds: a row it lets go
    /// of must be freed. Its fold and Rename once held themselves through
    /// their own handlers, and the panel grew by hundreds of MB an hour.
    #[test]
    fn a_dropped_device_row_is_freed() {
        swaypplet_ui::gtk_test::run("device row freed", || {
            let service = BluetoothService::fixture(BtState::default());
            let row = DeviceRow::new(
                &service,
                &dev("00:00:00:00:00:02", "Headphones", false, true, None),
            );
            let watched: Vec<(&str, gtk4::glib::WeakRef<gtk4::Widget>)> = vec![
                (
                    "root",
                    row.root.clone().upcast::<gtk4::Widget>().downgrade(),
                ),
                (
                    "title",
                    row.row.title.clone().upcast::<gtk4::Widget>().downgrade(),
                ),
                (
                    "more",
                    row.more.clone().upcast::<gtk4::Widget>().downgrade(),
                ),
                (
                    "rename item",
                    row.rename_item.clone().upcast::<gtk4::Widget>().downgrade(),
                ),
                (
                    "forget item",
                    row.forget_item.clone().upcast::<gtk4::Widget>().downgrade(),
                ),
                (
                    "primary",
                    row.primary.clone().upcast::<gtk4::Widget>().downgrade(),
                ),
            ];
            drop(row);
            for (what, weak) in watched {
                assert!(
                    weak.upgrade().is_none(),
                    "the row's {what} outlived the row"
                );
            }
        });
    }

    /// A scan changes the list every few seconds whether or not the page is
    /// open; rows are built only once the section is on screen.
    #[test]
    fn an_unseen_section_builds_its_rows_only_once_shown() {
        swaypplet_ui::gtk_test::run("rows wait for the map", || {
            let state = BtState {
                snapshot: Snapshot {
                    available: true,
                    powered: true,
                    discovering: false,
                    devices: vec![
                        dev("00:00:00:00:00:01", "Keyboard", true, true, None),
                        dev("00:00:00:00:00:02", "Phone", false, false, Some(-40)),
                    ],
                    adapter: None,
                },
                ops: Default::default(),
            };
            let section = BluetoothSection::new(BluetoothService::fixture(state));
            assert!(
                section.widgets.rows.borrow().is_empty(),
                "rows built while unmapped"
            );
            assert_eq!(
                section.widgets.section.summary.label(),
                "Keyboard",
                "the summary still follows"
            );
            let window = gtk4::Window::new();
            window.set_child(Some(section.widget()));
            window.present();
            let ctx = glib::MainContext::default();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !section.widget().is_mapped() && std::time::Instant::now() < until {
                ctx.iteration(true);
            }
            assert!(section.widget().is_mapped(), "the window never mapped");
            assert_eq!(section.widgets.rows.borrow().len(), 2, "rows drawn on map");
            window.destroy();
        });
    }

    #[test]
    fn devices_fall_into_connected_mine_and_nearby() {
        let mut anonymous = dev(
            "00:00:00:00:00:06",
            "00:00:00:00:00:06",
            false,
            false,
            Some(-30),
        );
        anonymous.named = false;
        let state = BtState {
            snapshot: Snapshot {
                available: true,
                powered: true,
                devices: vec![
                    dev("00:00:00:00:00:01", "Keyboard", true, true, None),
                    dev("00:00:00:00:00:02", "Headphones", false, true, None),
                    // Unpaired and not seen by this scan: not listed.
                    dev("00:00:00:00:00:03", "Stale", false, false, None),
                    dev("00:00:00:00:00:04", "Far", false, false, Some(-90)),
                    dev("00:00:00:00:00:05", "Near", false, false, Some(-40)),
                    anonymous,
                ],
                ..Default::default()
            },
            ops: Default::default(),
        };
        let names: Vec<(Group, &str)> = grouped(&state)
            .into_iter()
            .map(|(g, d)| (g, d.name.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![
                (Group::Connected, "Keyboard"),
                (Group::Mine, "Headphones"),
                (Group::Nearby, "Near"),
                (Group::Nearby, "Far"),
            ]
        );
    }

    #[test]
    fn a_row_says_what_its_device_is_doing() {
        let mut d = dev("00:00:00:00:00:01", "Buds", true, true, None);
        d.battery = Some(72);
        assert!(subtitle(&d, Group::Connected, None).0.ends_with("72 %"));
        let (text, tone) = subtitle(&d, Group::Mine, Some(&Op::Failed("Not responding.".into())));
        assert_eq!((text.as_str(), tone), ("Not responding.", ui::Tone::Danger));
        assert_eq!(
            subtitle(&d, Group::Nearby, Some(&Op::Confirm("123 456".into()))).0,
            "Does Buds show 123 456?"
        );
    }

    #[test]
    fn device_hints_pick_their_glyph() {
        assert_eq!(device_icon(Some("audio-headset")), icons::HEADSET);
        assert_eq!(device_icon(Some("audio-headphones")), icons::HEADPHONES);
        assert_eq!(device_icon(Some("input-keyboard")), icons::KEYBOARD);
        assert_eq!(device_icon(None), icons::BLUETOOTH);
    }
}
