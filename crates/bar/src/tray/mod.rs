//! System tray — SNI items as icon buttons with native GTK4 DBusMenu
//! popovers (replaces waybar's tray module).
//!
//! The service ships every item but a Passive one, as waybar and the
//! GNOME and KDE panels draw them, so nm-applet, blueman, Steam and the
//! like show here. A NeedsAttention item takes the danger fill. A chat
//! client the Messages cluster already draws is left out while that
//! cluster is on, so it never shows twice. No item, no pill.
//!
//! Left click activates the app (menu-only items open the menu instead),
//! right click opens the menu, middle click sends the secondary activate.

mod icon;
mod menu;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::Duration;

use gtk4::{gdk, prelude::*};
use system_tray::item::{Status, StatusNotifierItem};

use swaypplet_base_core::clients::client_for_sni;
use swaypplet_system::tray::{TrayItem, TrayService};

/// Layout pushes into an *open* popover are batched — chatty apps fire
/// menu updates in bursts and a rebuild per event flickers the popover.
const MENU_DEBOUNCE_MS: u64 = 50;

/// The tray pill for one bar window, following the shared service.
pub fn build(tray: &Rc<TrayService>) -> gtk4::Box {
    let container = swaypplet_ui::ui::hbox(1);
    swaypplet_ui::ui::segment::adopt(&container, false);
    container.add_css_class("bar-tray");
    // Hidden until an item registers, so the empty pill never renders.
    // The tray owns its visibility rather than going through the bar's
    // `follow_setting`: that would show the empty pill on every settings
    // change, so the Bar tab's switch is one input here and the item count
    // the other.
    container.set_visible(false);

    let items: Rc<RefCell<HashMap<String, ItemUi>>> = Rc::new(RefCell::new(HashMap::new()));
    // The tray service's and the settings store's slots are tied to the
    // container and hold the items weakly; the container owns the items,
    // through a handler of its own.
    {
        let items = items.clone();
        container.connect_destroy(move |_| items.borrow_mut().clear());
    }

    let sync = {
        let (container, items, tray) = (container.downgrade(), Rc::downgrade(&items), tray.clone());
        move || {
            if let (Some(container), Some(items)) = (container.upgrade(), items.upgrade()) {
                sync_items(&container, &items, &tray);
            }
        }
    };
    sync();
    tray.changes().watch(&container, {
        let sync = sync.clone();
        move |_| sync()
    });

    // The Bar tab's tray switch, and the Messages switch that decides
    // whether chat clients show here, both live in the settings store.
    swaypplet_model::store::watch(&container, move |_| sync());

    container
}

/// Show the pill when the Bar tab has the tray on and an item is there to
/// show; either one alone leaves it hidden.
fn show_if_wanted(container: &gtk4::Box, has_items: bool) {
    let wanted = swaypplet_model::store::with(|s| s.bar().tray);
    container.set_visible(wanted && has_items);
}

/// Reconcile item buttons against the snapshot: per-address widgets are
/// kept (so an open popover on one item survives updates to another),
/// vanished ones removed, and order fixed by cheap in-place reordering.
fn sync_items(
    container: &gtk4::Box,
    items: &Rc<RefCell<HashMap<String, ItemUi>>>,
    tray: &Rc<TrayService>,
) {
    let messages_on = swaypplet_model::store::with(|s| s.bar().messages);
    let snapshot: Vec<TrayItem> = tray
        .items()
        .into_iter()
        .filter(|i| !(messages_on && client_for_sni(&i.sni.id).is_some()))
        .collect();
    let mut map = items.borrow_mut();

    map.retain(|address, ui| {
        let keep = snapshot.iter().any(|i| &i.address == address);
        if !keep {
            if let Some(menu) = ui.menu.borrow_mut().take() {
                menu.unparent();
            }
            container.remove(&ui.button);
        }
        keep
    });

    let mut prev: Option<gtk4::Button> = None;
    for item in &snapshot {
        let ui = map
            .entry(item.address.clone())
            .or_insert_with(|| ItemUi::new(container, tray, item));
        ui.update(item, tray);
        container.reorder_child_after(&ui.button, prev.as_ref());
        prev = Some(ui.button.clone());
    }

    show_if_wanted(container, !snapshot.is_empty());
}

/// Icon inputs of the last render — icon resolution (texture upload) only
/// reruns when one of them changes, not on every tray event.
#[derive(PartialEq, Eq)]
struct IconKey {
    icon_name: Option<String>,
    attention_icon_name: Option<String>,
    status: Status,
    pixmap_hash: u64,
}

impl IconKey {
    fn of(sni: &StatusNotifierItem) -> Self {
        let mut hasher = std::hash::DefaultHasher::new();
        for set in [&sni.icon_pixmap, &sni.attention_icon_pixmap] {
            for px in set.iter().flatten() {
                (px.width, px.height).hash(&mut hasher);
                px.pixels.hash(&mut hasher);
            }
        }
        Self {
            icon_name: sni.icon_name.clone(),
            attention_icon_name: sni.attention_icon_name.clone(),
            status: sni.status,
            pixmap_hash: hasher.finish(),
        }
    }
}

struct ItemUi {
    button: gtk4::Button,
    image: gtk4::Image,
    icon_key: RefCell<Option<IconKey>>,
    menu: Rc<RefCell<Option<menu::MenuUi>>>,
    menu_push_pending: Rc<Cell<bool>>,
}

impl ItemUi {
    fn new(container: &gtk4::Box, tray: &Rc<TrayService>, item: &TrayItem) -> Self {
        let image = gtk4::Image::new();
        let button = swaypplet_ui::ui::mark(&image, false);
        button.add_css_class("bar-tray-item");
        container.append(&button);

        let menu: Rc<RefCell<Option<menu::MenuUi>>> = Rc::new(RefCell::new(None));

        button.connect_clicked({
            let (tray, menu, address) = (tray.clone(), menu.clone(), item.address.clone());
            move |btn| {
                let Some(item) = tray.item(&address) else {
                    return;
                };
                if item.sni.item_is_menu {
                    open_menu(&tray, &item, &menu, btn);
                } else {
                    tray.activate_default(&address);
                }
            }
        });

        // Button only reports primary clicks; right/middle need a gesture.
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(0);
        gesture.connect_pressed({
            let (tray, menu, address) = (tray.clone(), menu.clone(), item.address.clone());
            let weak = button.downgrade();
            move |g, _, _, _| match g.current_button() {
                gdk::BUTTON_SECONDARY => {
                    let (Some(btn), Some(item)) = (weak.upgrade(), tray.item(&address)) else {
                        return;
                    };
                    open_menu(&tray, &item, &menu, &btn);
                }
                gdk::BUTTON_MIDDLE => tray.activate_secondary(&address),
                _ => {}
            }
        });
        button.add_controller(gesture);

        Self {
            button,
            image,
            icon_key: RefCell::new(None),
            menu,
            menu_push_pending: Rc::new(Cell::new(false)),
        }
    }

    fn update(&self, item: &TrayItem, tray: &Rc<TrayService>) {
        swaypplet_ui::ui::set_danger(&self.button, item.sni.status == Status::NeedsAttention);
        let key = IconKey::of(&item.sni);
        if self.icon_key.borrow().as_ref() != Some(&key) {
            icon::apply(&self.image, &item.sni);
            self.icon_key.replace(Some(key));
        }

        let tooltip = item
            .sni
            .tool_tip
            .as_ref()
            .map(|t| t.title.clone())
            .filter(|t| !t.is_empty())
            .or_else(|| item.sni.title.clone());
        self.button.set_tooltip_text(tooltip.as_deref());

        // A closed popover re-syncs on open; only a visible one needs the
        // fresh layout pushed, and then debounced.
        let open = self
            .menu
            .borrow()
            .as_ref()
            .is_some_and(menu::MenuUi::is_open);
        if open && !self.menu_push_pending.get() {
            self.menu_push_pending.set(true);
            let (menu, pending) = (self.menu.clone(), self.menu_push_pending.clone());
            let (tray, address) = (tray.clone(), item.address.clone());
            glib::timeout_add_local_once(Duration::from_millis(MENU_DEBOUNCE_MS), move || {
                pending.set(false);
                let layout = tray.item(&address).and_then(|i| i.menu);
                if let (Some(ui), Some(layout)) = (&*menu.borrow(), layout)
                    && ui.is_open()
                {
                    ui.set_layout(&layout);
                }
            });
        }
    }
}

fn open_menu(
    tray: &Rc<TrayService>,
    item: &TrayItem,
    slot: &Rc<RefCell<Option<menu::MenuUi>>>,
    button: &gtk4::Button,
) {
    let Some(path) = item.sni.menu.clone() else {
        return;
    };
    tray.about_to_show(&item.address, &path);
    // No layout yet (client still fetching, or the app populates only on
    // AboutToShow): nothing to pop — the update lands as a tray event.
    let Some(layout) = &item.menu else {
        return;
    };
    let mut slot = slot.borrow_mut();
    let ui = slot
        .get_or_insert_with(|| menu::MenuUi::new(button, tray.clone(), item.address.clone(), path));
    ui.set_layout(layout);
    ui.popup();
}
