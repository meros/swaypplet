use std::cell::RefCell;
use std::rc::Rc;
use std::time::SystemTime;

use gtk4::prelude::*;

use swaypplet_notifications::activate;
use swaypplet_notifyd::{CloseReason, group};
use swaypplet_notifyd::{store, store::NotificationStore};
use swaypplet_ui::ui;
use swaypplet_ui::ui::icons;

/// What the surface around the list does once a notification has been
/// clicked through to its sender: the panel gets out of the way.
type OnActivate = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

pub struct NotificationsSection {
    section: Rc<ui::Section>,
    list_box: gtk4::Box,
    empty_label: gtk4::Label,
    /// The body's own "Notifications" heading, which a page's title says
    /// already.
    title: gtk4::Label,
    store: Rc<RefCell<NotificationStore>>,
    on_activate: OnActivate,
    /// Clear all: insensitive while there is nothing to clear.
    clear_btn: gtk4::Button,
}

impl NotificationsSection {
    pub fn new(store: Rc<RefCell<NotificationStore>>) -> Self {
        let section = Rc::new(ui::section(icons::NOTIFICATION, "Notifications", "None"));
        ui::glyph::adopt(&section.icon, ui::Text::Title, ui::Tone::Fg);

        // Header row: title + clear all button
        let header = ui::hbox(3);

        let title = ui::heading("Notifications");
        title.set_hexpand(true);

        let clear_btn = ui::button_with(
            ui::Face::Glyph {
                glyph: icons::NOTIFICATION_CLEAR,
                tooltip: "Clear all",
            },
            ui::Kind::Flat,
            ui::Size::Normal,
        );

        let store_clear = store.clone();
        clear_btn.connect_clicked(move |_| {
            store::store_clear_all(&store_clear);
        });

        clear_btn.set_hexpand(true);
        clear_btn.set_halign(gtk4::Align::End);
        header.append(&title);
        header.append(&clear_btn);
        section.body.append(&header);

        // Scrollable list area
        let scroll = gtk4::ScrolledWindow::builder()
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(300)
            .build();

        let list_box = ui::vbox(2);

        let empty_label = ui::text("No notifications", ui::Text::Body, ui::Tone::Muted);
        empty_label.set_halign(gtk4::Align::Center);
        empty_label.add_css_class("section-empty");
        list_box.append(&empty_label);

        scroll.set_child(Some(&list_box));
        section.body.append(&ui::scroll_fade(&scroll));

        let notifications = Self {
            clear_btn: clear_btn.clone(),
            section,
            list_box,
            empty_label,
            title,
            store: store.clone(),
            on_activate: Rc::new(RefCell::new(None)),
        };

        // Live updates, for as long as the section lives. Everything held
        // weakly: the store outlives the section, and the click-through
        // callback holds the Helm's surface, so a strong capture kept the
        // whole Helm alive after it was dropped. The slot leaves with the
        // root.
        let list_box_c = notifications.list_box.downgrade();
        let empty_label_c = notifications.empty_label.downgrade();
        let section_c = Rc::downgrade(&notifications.section);
        let store_change = Rc::downgrade(&store);
        let on_activate_c = Rc::downgrade(&notifications.on_activate);
        let clear_c = clear_btn.downgrade();
        let owner = notifications.section.root.clone();
        store
            .borrow()
            .connect_change(move || {
                let (
                    Some(list_box),
                    Some(empty_label),
                    Some(section),
                    Some(store),
                    Some(on_activate),
                    Some(clear),
                ) = (
                    list_box_c.upgrade(),
                    empty_label_c.upgrade(),
                    section_c.upgrade(),
                    store_change.upgrade(),
                    on_activate_c.upgrade(),
                    clear_c.upgrade(),
                )
                else {
                    return;
                };
                let has_notifications = rebuild_list(
                    &list_box,
                    &empty_label,
                    &section.summary,
                    &store,
                    &on_activate,
                );
                // Nothing to clear: Clear all says so (R2-19).
                clear.set_sensitive(has_notifications);
                // Auto-expand when new notifications arrive
                if has_notifications && !section.revealer.reveals_child() {
                    section.set_open(true);
                }
            })
            .bind(&owner);

        notifications.rebuild();
        notifications
    }

    pub fn refresh(&self) {
        self.rebuild();
    }

    /// Run `f` after a notification in the list is clicked through to where
    /// it came from (the panel hides itself).
    pub fn set_on_activate(&self, f: Rc<dyn Fn()>) {
        *self.on_activate.borrow_mut() = Some(f);
    }

    /// Switch into page mode: reveal detail immediately, hide the summary
    /// toggle row.
    pub fn expand_for_page(&self) {
        self.section.show_as_page();
        // The sheet's title already says Notifications; Clear all stays,
        // at the end of its line.
        self.title.set_visible(false);
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.section.root
    }

    fn rebuild(&self) {
        let any = rebuild_list(
            &self.list_box,
            &self.empty_label,
            &self.section.summary,
            &self.store,
            &self.on_activate,
        );
        self.clear_btn.set_sensitive(any);
    }
}

/// Rebuilds the notification list and updates the summary text.
/// Returns `true` if there are notifications (used to auto-expand).
fn rebuild_list(
    list_box: &gtk4::Box,
    empty_label: &gtk4::Label,
    summary_text: &gtk4::Label,
    store: &Rc<RefCell<NotificationStore>>,
    on_activate: &OnActivate,
) -> bool {
    // Remove all children except the empty label
    while let Some(child) = list_box.last_child() {
        if child == *empty_label {
            break;
        }
        list_box.remove(&child);
    }

    // Clone notification data out of the borrow to avoid holding RefCell
    // across widget creation (which could trigger re-entrant GTK callbacks).
    let notifications: Vec<swaypplet_notifyd::Notification> = {
        let store_ref = store.borrow();
        store_ref.all().to_vec()
    };

    let count = notifications.len();

    // Update summary text
    match count {
        0 => summary_text.set_label("None"),
        n => summary_text.set_label(&format!("{n}")),
    }

    if notifications.is_empty() {
        empty_label.set_visible(true);
        return false;
    }
    empty_label.set_visible(false);

    // One entry per sender, the sender with the newest notification first
    // (`group`): the newest in full, the rest under a disclosure, and a
    // button that closes the lot. Critical ones stand alone, as on the popups.
    for g in group::groups(&notifications) {
        let newest = g.newest();
        let count = g.items.len();
        let head = ui::hbox(2);
        let name = if newest.app_name.is_empty() {
            "Other".to_string()
        } else {
            newest.app_name.clone()
        };
        let title = ui::heading(&name);
        title.set_hexpand(true);
        title.set_xalign(0.0);
        head.append(&title);
        if let Some(words) = group::describe(count, &newest.app_name) {
            let badge = ui::badge(&count.to_string(), ui::BadgeTone::Neutral);
            badge.set_valign(gtk4::Align::Center);
            badge.set_tooltip_text(Some(&words));
            head.append(&badge);
            head.update_property(&[gtk4::accessible::Property::Label(&words)]);
            let close = ui::button_with(
                ui::Face::Glyph {
                    glyph: icons::NOTIFICATION_CLEAR,
                    tooltip: "Dismiss all from this sender",
                },
                ui::Kind::Flat,
                ui::Size::Small,
            );
            let ids = g.ids();
            let store_c = store.clone();
            close.connect_clicked(move |_| {
                store::store_close_all_of(&store_c, &ids, CloseReason::Dismissed);
            });
            head.append(&close);
        }
        list_box.append(&head);
        list_box.append(&build_entry(newest, store, on_activate));
        if count > 1 {
            let more = ui::disclosure(&format!("{} earlier", count - 1));
            for notif in &g.items[1..] {
                more.body.append(&build_entry(notif, store, on_activate));
            }
            list_box.append(&more.root);
        }
    }

    true
}

fn build_entry(
    notif: &swaypplet_notifyd::Notification,
    store: &Rc<RefCell<NotificationStore>>,
    on_activate: &OnActivate,
) -> gtk4::Box {
    let r = ui::row("", &notif.summary, "");

    // A click on the entry goes where the notification came from, as a
    // click on its popup does. Its buttons claim their own clicks, so this
    // sees only the ones that land on the entry itself.
    {
        let click = gtk4::GestureClick::new();
        click.set_button(gtk4::gdk::BUTTON_PRIMARY);
        let notif = notif.clone();
        let store = store.clone();
        let on_activate = on_activate.clone();
        click.connect_released(move |_, _, _, _| {
            go_to_source(&notif, &store, &on_activate);
        });
        r.root.add_controller(click);
    }

    // The time sits after the summary, in the row's metadata tone.
    let time_label = ui::text(
        &swaypplet_base_core::fmt::ago(
            SystemTime::now()
                .duration_since(notif.timestamp)
                .unwrap_or_default()
                .as_secs(),
            swaypplet_base_core::fmt::Ago::Short,
        ),
        ui::Text::Caption,
        ui::Tone::Faint,
    );
    let texts = r
        .title
        .parent()
        .and_downcast::<gtk4::Box>()
        .expect("a row's title sits in its text column");
    let header_row = ui::hbox(3);
    texts.remove(&r.title);
    r.title.set_hexpand(true);
    header_row.append(&r.title);
    header_row.append(&time_label);
    texts.prepend(&header_row);

    if !notif.body.is_empty() {
        let markup = swaypplet_notifications::markup::sanitize(&notif.body);
        let body = &r.subtitle;
        body.set_label(&markup);
        body.set_use_markup(true);
        body.set_wrap(true);
        body.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        body.set_max_width_chars(50);
        body.set_lines(3);
        body.set_visible(true);
    }

    if let Some(progress) = notif.progress {
        let bar = ui::progress(progress as f64 / 100.0);
        bar.set_hexpand(true);
        ui::set_breathing(&bar, true);
        texts.append(&bar);
    }

    // The notification's own actions, which used to exist only on the popup
    // and only under a pointer. The panel opens from a keybinding and GTK
    // gives its buttons ordinary focus traversal, so putting them here is
    // what makes an action reachable without a pointer at all (P8) — and it
    // does that without an input grab on an overlay-layer surface. Each goes
    // to the sender with an activation token, so it may raise its window.
    if !notif.actions.is_empty() {
        let actions_box = ui::hbox(2);

        // "default" is what clicking the entry means; it keeps a button as
        // well, because a click is out of reach of the keyboard.
        for action in activate::visible_actions(notif, activate::Place::Panel) {
            let btn = ui::button_with(
                ui::Face::Label(action.label),
                ui::Kind::Secondary,
                ui::Size::Small,
            );

            let id = notif.id;
            let key = action.key.to_string();
            let store_c = store.clone();
            let resident = notif.resident;
            let notif_c = notif.clone();
            let on_activate_c = on_activate.clone();
            btn.connect_clicked(move |_| {
                if key == "default" {
                    go_to_source(&notif_c, &store_c, &on_activate_c);
                    return;
                }
                activate::run_action(&store_c, id, &key, resident);
            });
            actions_box.append(&btn);
        }
        texts.append(&actions_box);
    }

    // Dismiss button
    let dismiss_btn = ui::button_with(
        ui::Face::Glyph {
            glyph: icons::CLOSE,
            tooltip: "Dismiss",
        },
        ui::Kind::Flat,
        ui::Size::Normal,
    );

    let id = notif.id;
    let store_c = store.clone();
    dismiss_btn.connect_clicked(move |_| {
        store::store_close(&store_c, id, CloseReason::Dismissed);
    });
    r.end.append(&dismiss_btn);

    r.root
}

/// Take the user to where `notif` came from, and get the panel out of the
/// way. The panel hides at once rather than once the jump is done: the
/// activation token has been taken by then, and the panel holds the
/// keyboard exclusively until it is gone.
fn go_to_source(
    notif: &swaypplet_notifyd::Notification,
    store: &Rc<RefCell<NotificationStore>>,
    on_activate: &OnActivate,
) {
    activate::activate(notif, store, || {});
    let hide = on_activate.borrow().clone();
    if let Some(hide) = hide {
        hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list rebuilds every entry on every change to the store: an entry
    /// and a group's disclosure must be freed with their last handle.
    #[test]
    fn a_dropped_entry_is_freed() {
        swaypplet_ui::gtk_test::run("notification entry freed", || {
            let store = Rc::new(RefCell::new(NotificationStore::new()));
            let on_activate: OnActivate = Rc::new(RefCell::new(None));
            let notif = swaypplet_notifyd::Notification {
                id: 3,
                app_name: "Chat".into(),
                summary: "Ada".into(),
                body: "Are the slides up?".into(),
                actions: vec![("later".into(), "Later".into())],
                progress: Some(50),
                timestamp: SystemTime::now(),
                ..Default::default()
            };
            swaypplet_ui::gtk_test::assert_freed(
                "entry",
                build_entry(&notif, &store, &on_activate),
            );
            let list = ui::vbox(2);
            let empty = gtk4::Label::new(None);
            list.append(&empty);
            let summary = gtk4::Label::new(None);
            store.borrow_mut().add(notif.clone());
            store.borrow_mut().add(swaypplet_notifyd::Notification {
                id: 4,
                ..notif.clone()
            });
            rebuild_list(&list, &empty, &summary, &store, &on_activate);
            drop((empty, summary));
            swaypplet_ui::gtk_test::assert_freed("rebuilt list", list);
        });
    }
}
