//! What the pages are made of, and the quick switches the search offers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use posture_notifyd::store::NotificationStore;
use posture_widgets::backup::BackupSection;
use posture_widgets::{
    audio::AudioSection, bluetooth::BluetoothSection, brightness::BrightnessSection,
    clipboard::ClipboardSection, display::DisplaySection, media::MediaSection,
    network::NetworkSection, notifications::NotificationsSection, power::PowerSection, tiles,
    users::UserSection,
};

use super::HelmServices;

/// Cached state of one quick-action switch (`Wi-Fi`, `Bluetooth`, `Night Light`,
/// `No Sleep`, `No Lock`) surfaced in the Search sheet without keeping hidden
/// FlightDeck widgets alive at rest.
pub(super) struct SwitchEntry {
    pub(super) spec: tiles::TileSpec,
    pub(super) active: Cell<bool>,
    pub(super) status: RefCell<String>,
}

impl SwitchEntry {
    pub(super) fn new(spec: tiles::TileSpec) -> Rc<Self> {
        Rc::new(Self {
            spec,
            active: Cell::new(false),
            status: RefCell::new(String::new()),
        })
    }

    /// Follow a section that knows the state itself: Wi-Fi and Bluetooth.
    fn follower(self: &Rc<Self>) -> impl Fn(&str, Option<bool>) + 'static {
        let weak = Rc::downgrade(self);
        move |text, on| {
            if let Some(entry) = weak.upgrade() {
                if let Some(on) = on {
                    entry.active.set(on);
                }
                *entry.status.borrow_mut() = text.to_string();
            }
        }
    }

    pub(super) fn refresh(self: &Rc<Self>) {
        if matches!(self.spec.label, "Wi-Fi" | "Bluetooth") {
            return;
        }
        let read = self.spec.read_state.clone();
        let on_state = self.spec.on_state.clone();
        let weak = Rc::downgrade(self);
        posture_base_core::spawn::spawn_work(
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
                posture_base_core::spawn::spawn_work(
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

    pub(super) fn toggle(self: &Rc<Self>) {
        let next = !self.active.get();
        self.active.set(next);
        let action = self.spec.action.clone();
        let on_state = self.spec.on_state.clone();
        let weak = Rc::downgrade(self);
        posture_base_core::spawn::spawn_work(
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

pub(super) struct Sections {
    pub(super) audio: AudioSection,
    pub(super) brightness: BrightnessSection,
    pub(super) network: NetworkSection,
    pub(super) bluetooth: Rc<BluetoothSection>,
    pub(super) display: DisplaySection,
    pub(super) media: MediaSection,
    pub(super) notifications: NotificationsSection,
    pub(super) clipboard: ClipboardSection,
    pub(super) power: PowerSection,
    pub(super) users: UserSection,
    pub(super) backup: BackupSection,
    pub(super) switches: Vec<Rc<SwitchEntry>>,
    pub(super) store: Rc<RefCell<NotificationStore>>,
    /// A typed log out, restart or shut down waiting for its second Enter,
    /// and until when (`ui::ARMED`).
    pub(super) armed: Cell<Option<(&'static str, std::time::Instant)>>,
}

impl Sections {
    pub(super) fn start(
        services: &HelmServices,
        store: &Rc<RefCell<NotificationStore>>,
    ) -> Rc<Self> {
        let sections = Self {
            audio: AudioSection::new(services.audio.clone()),
            brightness: BrightnessSection::new(),
            network: NetworkSection::new(),
            bluetooth: BluetoothSection::new(services.bluetooth.clone()),
            display: DisplaySection::new(),
            media: MediaSection::new(services.mpris.clone()),
            notifications: NotificationsSection::new(store.clone()),
            clipboard: ClipboardSection::new(),
            power: PowerSection::new(),
            users: UserSection::new(),
            backup: BackupSection::new(&services.backup),
            switches: [tiles::wifi_spec(), tiles::bluetooth_spec()]
                .into_iter()
                .chain(tiles::deck_specs())
                .map(SwitchEntry::new)
                .collect(),
            store: store.clone(),
            armed: Cell::new(None),
        };
        sections.audio.expand_for_page();
        sections.network.expand_for_page();
        sections.bluetooth.expand_for_page();
        sections.display.expand_for_page();
        sections.clipboard.expand_for_page();
        sections.power.expand_for_page();
        sections.notifications.expand_for_page();
        let [wifi, bluetooth, ..] = sections.switches.as_slice() else {
            unreachable!("two switches come first");
        };
        sections.network.connect_tile_status(wifi.follower());
        sections.bluetooth.connect_tile_status(bluetooth.follower());
        Rc::new(sections)
    }

    pub(super) fn refresh(&self) {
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

pub(super) fn state_line_str(on: bool, status: &str) -> String {
    let state = if on { "On" } else { "Off" };
    if status.is_empty() {
        state.to_string()
    } else if status.starts_with(state) {
        status.to_string()
    } else {
        format!("{state} · {status}")
    }
}
