//! Messages cluster: Slack, Teams, Discord, Telegram and Messenger as small marks that
//! show while the client runs or has messages waiting, with the unread count
//! beside the icon. A click brings the client's window back, and a click on
//! the window that is in front puts it away in the scratchpad.
//!
//! Chat clients hide to the tray when their window closes, and a hidden
//! Slack was invisible here: the tray shows `NeedsAttention` items only and
//! Slack's item is `Active`. This cluster is the exception the vision doc
//! names (docs/BAR_VISION.md, "Messages"): it lists only the clients in
//! `swaypplet_base::clients::CLIENTS`, only while one runs or has something
//! waiting, and it draws no red, which stays "act now".
//!
//! Three event sources feed one model, with no polling: sway window events
//! (the clients' windows and titles), the tray (the clients' items and tool
//! tips), and the notification daemon (what arrived since the window was
//! last in front). What the model decides is `swaypplet_base::clients::merge`;
//! this file is the part with GTK in it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk4::{gdk, prelude::*};

use swaypplet_base::clients::{
    Chip, Client, Missed, Presence, Unread, badge_text, client_for_notification, merge,
};
use swaypplet_base::service::Observed;
use swaypplet_base::sway::ipc::SwayService;
use swaypplet_base::sway::tree::{hide_window, show_window};
use swaypplet_notifyd::store::StoreRef;
use swaypplet_system::tray::TrayService;
use swaypplet_ui::ui;

/// How long a click on a tray-only client waits for its window to appear
/// before it starts the client instead. Activate over the tray is a request
/// the tray service cannot see the outcome of.
const ACTIVATE_WAIT: Duration = Duration::from_secs(2);

/// What the cluster shows, shared by every output's bar.
pub struct Messages {
    sway: Rc<SwayService>,
    tray: Rc<TrayService>,
    missed: RefCell<Missed>,
    chips: Rc<Observed<Vec<Chip>>>,
}

impl Messages {
    /// `notifications` is `None` in the standalone bar, which has no
    /// notification daemon: the tray and the windows still count.
    pub fn start(
        sway: &Rc<SwayService>,
        tray: &Rc<TrayService>,
        notifications: Option<&StoreRef>,
    ) -> Rc<Self> {
        let this = Rc::new(Self {
            sway: sway.clone(),
            tray: tray.clone(),
            missed: RefCell::new(Missed::default()),
            chips: Rc::new(Observed::new(Vec::new())),
        });

        let refresh = |weak: std::rc::Weak<Self>| {
            move || {
                if let Some(this) = weak.upgrade() {
                    this.refresh();
                }
            }
        };
        // One per process, shared by every bar.
        sway.client_window_changes()
            .forever(refresh(Rc::downgrade(&this)));
        tray.presence_changes()
            .forever(refresh(Rc::downgrade(&this)));
        if let Some(store) = notifications {
            let weak = Rc::downgrade(&this);
            store
                .borrow()
                .connect_notify(move |n| {
                    if let Some(this) = weak.upgrade() {
                        this.notified(n.id, &n.app_name, n.desktop_entry.as_deref());
                    }
                })
                .forever();
        }
        this.refresh();
        this
    }

    /// A notification arrived. It counts when it is from a client and that
    /// client's window is not the one in front. Do Not Disturb and a
    /// screen-share hold only stop the card, and those are the messages a
    /// person most wants to know they missed, so nothing here asks.
    fn notified(&self, id: u32, app_name: &str, desktop_entry: Option<&str>) {
        let Some(client) = client_for_notification(app_name, desktop_entry) else {
            // Teams in Chrome arrives as a Chrome notification. Until the
            // matcher has seen a real one, say what the others looked like.
            if app_name.to_lowercase().contains("chrome")
                || desktop_entry.is_some_and(|e| e.contains("chrome"))
            {
                log::debug!(
                    "messages: unmatched notification app_name={app_name:?} desktop_entry={desktop_entry:?}"
                );
            }
            return;
        };
        let looking = self
            .sway
            .client_windows()
            .iter()
            .any(|w| w.client == client.id && w.focused);
        if !looking {
            self.missed.borrow_mut().record(client.id, id);
            self.refresh();
        }
    }

    fn refresh(&self) {
        let windows = self.sway.client_windows();
        {
            // Looking at a client clears what it had missed.
            let mut missed = self.missed.borrow_mut();
            for w in windows.iter().filter(|w| w.focused) {
                missed.clear(w.client);
            }
        }
        let chips = merge(&self.tray.presence(), &windows, &self.missed.borrow());
        self.chips.set_if_changed(chips);
    }

    fn chips(&self) -> Vec<Chip> {
        self.chips.with(Clone::clone)
    }

    fn chip(&self, client: &str) -> Option<Chip> {
        self.chips().into_iter().find(|c| c.client.id == client)
    }

    /// What a click on the client's mark does.
    fn activate(self: &Rc<Self>, client: &'static Client) {
        let Some(chip) = self.chip(client.id) else {
            return;
        };
        match chip.presence {
            // The window in front is the one the click is about, so a second
            // click puts it away: the mark toggles. A scratchpad view that is
            // up has left `__i3_scratch`, so it lands here as well.
            Presence::Open {
                con_id,
                focused: true,
                ..
            } => hide_window(con_id),
            Presence::Open {
                con_id,
                workspace,
                scratchpad,
                ..
            } => show_window(con_id, workspace.as_deref(), scratchpad),
            Presence::Background { address } => {
                self.tray.activate_default(&address);
                // The tray call has no answer to wait on, so the window
                // appearing is the answer. No window by then: start it.
                let this = self.clone();
                glib::timeout_add_local_once(ACTIVATE_WAIT, move || {
                    let open = this
                        .chip(client.id)
                        .is_some_and(|c| matches!(c.presence, Presence::Open { .. }));
                    if !open {
                        launch(client);
                    }
                });
            }
            Presence::Gone => launch(client),
        }
    }
}

/// Start the client from its desktop file, with the activation token the
/// display hands out so the new window may take focus.
fn launch(client: &Client) {
    let Some(info) = app_info(client) else {
        log::warn!("messages: no desktop file {}.desktop", client.desktop_id);
        return;
    };
    let context = gdk::Display::default().map(|d| d.app_launch_context());
    if let Err(e) = info.launch(&[], context.as_ref()) {
        log::warn!("messages: could not start {}: {e}", client.name);
    }
}

/// The client's desktop entry, if it is installed.
fn app_info(client: &Client) -> Option<gio::AppInfo> {
    let id = format!("{}.desktop", client.desktop_id);
    gio::AppInfo::all()
        .into_iter()
        .find(|app| app.id().is_some_and(|i| i.as_str() == id))
}

/// The words on a mark's tooltip.
fn tooltip(chip: &Chip) -> String {
    let place = match &chip.presence {
        Presence::Open { focused: true, .. } => "in front. Click to hide it".to_string(),
        Presence::Open {
            workspace: Some(ws),
            scratchpad: false,
            ..
        } => format!("workspace {ws}"),
        Presence::Open { .. } => "hidden. Click to show it".to_string(),
        Presence::Background { .. } => "in the tray, no window. Click to open it".to_string(),
        Presence::Gone => "not running. Click to start it".to_string(),
    };
    let unread = match chip.unread {
        Unread::None => String::new(),
        Unread::Dot => " · something unread".to_string(),
        Unread::Count(n) => format!(" · {n} unread"),
    };
    format!("{} · {place}{unread}", chip.client.name)
}

// ── Widget ──────────────────────────────────────────────────────────────

struct ChipUi {
    button: gtk4::Button,
    badge: gtk4::Label,
}

/// What a click on a client's mark does.
type Activate = Rc<dyn Fn(&'static Client)>;

/// The cluster for one bar window, following the shared model.
pub fn build(model: &Rc<Messages>, _tray: &Rc<TrayService>) -> gtk4::Box {
    // Weak: this ends up in an observer on the model itself.
    let activate: Activate = {
        let model = Rc::downgrade(model);
        Rc::new(move |client| {
            if let Some(model) = model.upgrade() {
                model.activate(client);
            }
        })
    };
    cluster(&model.chips, activate)
}

/// The cluster's widgets, following `chips`.
fn cluster(chips: &Rc<Observed<Vec<Chip>>>, activate: Activate) -> gtk4::Box {
    let container = ui::hbox(1);
    ui::segment::adopt(&container, false);
    container.add_css_class("bar-messages");
    // Hidden until a client runs, so the empty pill never renders. Like the
    // tray, the cluster owns its visibility: the Bar tab's switch is one
    // input and "a mark is there" the other.
    container.set_visible(false);

    let marks: Rc<RefCell<HashMap<&'static str, ChipUi>>> = Rc::new(RefCell::new(HashMap::new()));
    // The model and the settings store outlive this bar and cannot drop an
    // observer, so their observers hold the container and the marks weakly.
    // The container owns the marks instead, through a handler of its own.
    {
        let marks = marks.clone();
        container.connect_destroy(move |_| marks.borrow_mut().clear());
    }

    let sync = {
        let (container, marks, chips) = (
            container.downgrade(),
            Rc::downgrade(&marks),
            Rc::downgrade(chips),
        );
        move || {
            if let (Some(container), Some(marks), Some(chips)) =
                (container.upgrade(), marks.upgrade(), chips.upgrade())
            {
                sync_marks(&container, &marks, &chips, &activate);
            }
        }
    };
    sync();
    chips.watch(&container, move |_| sync());

    let marks_seen = Rc::downgrade(&marks);
    swaypplet_model::store::watch(&container, move |container| {
        if let Some(marks) = marks_seen.upgrade() {
            show_if_wanted(container, !marks.borrow().is_empty());
        }
    });

    container
}

fn show_if_wanted(container: &gtk4::Box, has_marks: bool) {
    let wanted = swaypplet_model::store::with(|s| s.bar().messages);
    container.set_visible(wanted && has_marks);
}

/// Reconcile marks against the model: a mark is kept per client, so a
/// pointer resting on one survives the others changing.
fn sync_marks(
    container: &gtk4::Box,
    marks: &Rc<RefCell<HashMap<&'static str, ChipUi>>>,
    chips: &Observed<Vec<Chip>>,
    activate: &Activate,
) {
    let chips = chips.with(Clone::clone);
    let mut map = marks.borrow_mut();

    map.retain(|id, ui| {
        let keep = chips.iter().any(|c| c.client.id == *id);
        if !keep {
            container.remove(&ui.button);
        }
        keep
    });

    let mut prev: Option<gtk4::Button> = None;
    for chip in &chips {
        let ui = map
            .entry(chip.client.id)
            .or_insert_with(|| new_mark(container, activate, chip.client));
        update_mark(ui, chip);
        container.reorder_child_after(&ui.button, prev.as_ref());
        prev = Some(ui.button.clone());
    }

    show_if_wanted(container, !chips.is_empty());
}

fn new_mark(container: &gtk4::Box, activate: &Activate, client: &'static Client) -> ChipUi {
    let image = gtk4::Image::new();
    set_icon(&image, client);
    let badge = ui::badge("", ui::BadgeTone::Neutral);
    badge.set_visible(false);
    let row = ui::hbox(1);
    row.append(&image);
    row.append(&badge);

    let button = ui::mark(&row, false);
    button.add_css_class("bar-messages-item");
    container.append(&button);
    button.connect_clicked({
        let activate = activate.clone();
        move |_| activate(client)
    });
    ChipUi { button, badge }
}

fn update_mark(ui: &ChipUi, chip: &Chip) {
    match chip.unread {
        Unread::None => ui.badge.set_visible(false),
        Unread::Dot => {
            ui.badge.set_label("•");
            ui.badge.set_visible(true);
        }
        Unread::Count(n) => {
            ui.badge.set_label(&badge_text(n));
            ui.badge.set_visible(true);
        }
    }
    // In the tray with no window reads as "there, but not up".
    ui::set_quiet(
        &ui.button,
        matches!(chip.presence, Presence::Background { .. }),
    );
    ui.button.set_tooltip_text(Some(&tooltip(chip)));
}

/// The client's own icon, from its desktop file; the theme's name for it
/// next; a generic mail glyph last.
fn set_icon(image: &gtk4::Image, client: &Client) {
    image.set_pixel_size(16);
    if let Some(info) = app_info(client)
        && let Some(icon) = info.icon()
    {
        image.set_from_gicon(&icon);
        return;
    }
    let themed = gdk::Display::default()
        .is_some_and(|d| gtk4::IconTheme::for_display(&d).has_icon(client.id));
    image.set_icon_name(Some(if themed {
        client.id
    } else {
        "mail-unread-symbolic"
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use swaypplet_base::clients::CLIENTS;

    fn chip(id: &str, presence: Presence, unread: Unread) -> Chip {
        Chip {
            client: CLIENTS.iter().find(|c| c.id == id).unwrap(),
            presence,
            unread,
        }
    }

    #[test]
    fn tooltips_say_where_the_client_is_and_how_much_waits() {
        let open = chip(
            "slack",
            Presence::Open {
                con_id: 1,
                workspace: Some("38".into()),
                focused: false,
                scratchpad: false,
            },
            Unread::Count(3),
        );
        assert_eq!(tooltip(&open), "Slack · workspace 38 · 3 unread");
        let front = chip(
            "slack",
            Presence::Open {
                con_id: 1,
                workspace: Some("38".into()),
                focused: true,
                scratchpad: false,
            },
            Unread::None,
        );
        assert_eq!(tooltip(&front), "Slack · in front. Click to hide it");
        let hidden = chip(
            "slack",
            Presence::Open {
                con_id: 1,
                workspace: None,
                focused: false,
                scratchpad: true,
            },
            Unread::None,
        );
        assert_eq!(tooltip(&hidden), "Slack · hidden. Click to show it");
        let tray = chip(
            "slack",
            Presence::Background {
                address: ":1.2".into(),
            },
            Unread::Count(1),
        );
        assert_eq!(
            tooltip(&tray),
            "Slack · in the tray, no window. Click to open it · 1 unread"
        );
        let gone = chip("teams", Presence::Gone, Unread::Dot);
        assert_eq!(
            tooltip(&gone),
            "Teams · not running. Click to start it · something unread"
        );
    }

    /// The model is the process's and outlives every bar: a bar dropped
    /// with its output must take its cluster and marks with it.
    #[test]
    fn a_dropped_cluster_is_freed() {
        swaypplet_ui::gtk_test::run("messages cluster freed", || {
            let chips = Rc::new(Observed::new(vec![
                chip("slack", Presence::Gone, Unread::Count(2)),
                chip("teams", Presence::Gone, Unread::None),
            ]));
            let settings = swaypplet_model::store::slot_count();
            let container = cluster(&chips, Rc::new(|_| {}));
            assert_eq!(container.observe_children().n_items(), 2);
            assert_eq!(chips.slot_count(), 1);
            swaypplet_ui::gtk_test::assert_freed("messages cluster", container);
            assert_eq!(chips.slot_count(), 0);
            assert_eq!(swaypplet_model::store::slot_count(), settings);
            // A model change after the bar went must not bring it back.
            chips.set(vec![chip("discord", Presence::Gone, Unread::None)]);
        });
    }

    /// A client that goes takes its mark with it.
    #[test]
    fn a_mark_whose_client_goes_is_freed() {
        swaypplet_ui::gtk_test::run("messages mark freed", || {
            let chips = Rc::new(Observed::new(vec![chip(
                "slack",
                Presence::Gone,
                Unread::None,
            )]));
            let container = cluster(&chips, Rc::new(|_| {}));
            let mark = swaypplet_ui::gtk_test::watch(&container.first_child().unwrap());
            chips.set(Vec::new());
            mark.assert_gone("slack's mark");
            drop(container);
        });
    }
}
