//! The Helm's pages: their names and prefixes, where typed text goes, and the
//! pager that shows one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gtk4::prelude::*;

use posture_launcher::route::{self, Route};
use posture_settings::Open;
use posture_ui::anim;
use posture_ui::ui::{self, Kind, Text, Tone};
use posture_widgets::{PageDefault, power};

use crate::phase::{Phase, PhaseController};

use super::keys::{first_focusable, show_ring};
use super::sections::Sections;
use super::{FIELD_PLACEHOLDER, OnSettings};

/// A page of the Helm: its stack name, its title, and the omnibox prefixes that
/// open it as they are typed. The one registry of pages: the router, the
/// launcher's page rows, the prefix list, and the page headers all read it.
#[derive(Debug, Clone, Copy)]
pub(super) struct PageDef {
    pub(super) name: &'static str,
    pub(super) title: &'static str,
    pub(super) prefixes: &'static [&'static str],
}

pub(super) const PAGES: &[PageDef] = &[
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
pub(super) const ROUTED: usize = PAGES.len() - 1;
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
pub(super) fn resolve(text: &str) -> Route<'_> {
    route::resolve(text, &DECKS, posture_settings::pane_prefixes())
}

/// What settings opens for `route`, if it is one of settings' own.
pub(super) fn settings_open(route: Route<'_>) -> Option<Open> {
    match route {
        Route::Pane(pane) => Some(Open::Pane(pane)),
        Route::Settings => Some(Open::Last),
        _ => None,
    }
}

/// What settings opens for typed `text` (`:glass`, `:set`), if it is a
/// settings prefix: for `posture page`, which opens settings for one
/// without building the Helm.
pub fn settings_route(text: &str) -> Option<Open> {
    settings_open(resolve(text))
}

pub(super) fn open_setting(on_settings: &OnSettings, entry: &gtk4::SearchEntry, id: &str) {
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

pub(super) fn build_prefix_list() -> gtk4::Box {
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
        .chain(posture_settings::prefixes().map(|(prefixes, title)| (prefixes.join("  "), title)))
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

pub(super) fn build_page(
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

/// How far a page's content settles from on sub-sheet switches.
const PAGE_SETTLE: f64 = 8.0;

/// The pages and the glass slab that shows one of them.
pub(super) struct Deck {
    pub(super) pager: Rc<Pager>,
    pub(super) slab: gtk4::Box,
}

/// `opened` is when the Helm was last opened, if it was.
pub(super) fn build_deck(
    sections: &Rc<Sections>,
    entry: &gtk4::SearchEntry,
    phase_ctrl: &PhaseController,
    opened: &Rc<Cell<Option<Instant>>>,
) -> Deck {
    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::None);
    // The slab receives an explicit Pose from `SpatialStage`; keeping
    // the stack non-homogeneous avoids measuring all 9 page trees on
    // every layout pass.
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);
    stack.add_css_class("helm-deck-stack");
    // Empty while no page shows.
    stack.add_named(&ui::vbox(0), Some("launcher"));

    let prefix_list = build_prefix_list();
    let pager = Rc::new(Pager {
        stack: stack.clone(),
        entry: entry.clone(),
        phase_ctrl: phase_ctrl.clone(),
        door: Cell::new(Door::Typed),
        quiet: Cell::new(false),
        marked: RefCell::default(),
        defaults: RefCell::new(Some(default_controls(sections, &prefix_list))),
        backs: RefCell::default(),
    });
    PAGER.with(|p| *p.borrow_mut() = Rc::downgrade(&pager));

    for page in PAGES {
        let pager_w = Rc::downgrade(&pager);
        let content = page_content(page.name, sections, &prefix_list);
        let (sheet, back) = build_page(page.title, &content, move || {
            if let Some(pager) = pager_w.upgrade() {
                pager.back();
            }
        });
        pager.backs.borrow_mut().push((page.name, back));
        stack.add_named(&sheet, Some(page.name));
    }

    let slab = ui::vbox(0);
    ui::card::adopt(&slab, ui::Card::Floating);
    slab.add_css_class("helm-card");
    slab.set_overflow(gtk4::Overflow::Hidden);
    slab.append(&settle_between_pages(&stack, opened));
    slab.set_visible(false);
    Deck { pager, slab }
}

fn page_content(name: &str, sections: &Sections, prefix_list: &gtk4::Box) -> gtk4::Widget {
    match name {
        "wifi" => sections.network.widget().clone().upcast(),
        "bluetooth" => sections.bluetooth.widget().clone().upcast(),
        "displays" => sections.display.widget().clone().upcast(),
        "audio" => sections.audio.widget().clone().upcast(),
        "clipboard" => sections.clipboard.widget().clone().upcast(),
        "notifications" => sections.notifications.widget().clone().upcast(),
        "power" => {
            let page = ui::vbox(4);
            page.append(&power::build_session_enders());
            page.append(sections.power.widget());
            page.append(sections.users.widget());
            page.append(sections.backup.widget());
            page.upcast()
        }
        "media" => sections.media.widget().clone().upcast(),
        _ => prefix_list.clone().upcast(),
    }
}

/// The stack, in a bin that lets a page settle when it takes another's place.
fn settle_between_pages(stack: &gtk4::Stack, opened: &Rc<Cell<Option<Instant>>>) -> anim::SlideBin {
    let settle = anim::SlideBin::new();
    settle.set_child(stack);
    settle.set_overflow(gtk4::Overflow::Hidden);
    settle.set_vexpand(true);

    let settle_w = settle.downgrade();
    let opened = opened.clone();
    let was = RefCell::new(Some("launcher".to_string()));
    stack.connect_visible_child_name_notify(move |stack| {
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
        if entering || before.as_deref() == Some("launcher") || now.as_deref() == Some("launcher") {
            settle.jump_to(0.0);
            return;
        }
        settle.jump_to(PAGE_SETTLE);
        settle.slide_to_with(0.0, posture_tokens::motion::ENTER, anim::decelerate);
    });
    settle
}

/// What Enter and the first arrow land on, for each page.
fn default_controls(sections: &Rc<Sections>, prefix_list: &gtk4::Box) -> Defaults {
    let sections = Rc::downgrade(sections);
    let prefix_list = prefix_list.clone();
    let first = |w: &gtk4::Widget| first_focusable(w).map(|w| (w, None));
    Rc::new(move |page: &str| {
        let s = sections.upgrade()?;
        match page {
            "wifi" => s.network.first_network(),
            "bluetooth" => s.bluetooth.first_device(),
            "clipboard" => s.clipboard.first_entry(),
            "media" => s.media.play_pause(),
            "power" => s.power.mode_choice().map(|w| (w, None)),
            "prefixes" => first(prefix_list.upcast_ref()),
            "displays" => first(s.display.widget().upcast_ref()),
            "audio" => first(s.audio.widget().upcast_ref()),
            "notifications" => first(s.notifications.widget().upcast_ref()),
            _ => None,
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Door {
    Typed,
    Outside,
}

type Defaults = Rc<dyn Fn(&str) -> Option<PageDefault>>;

pub(super) struct Pager {
    pub(super) stack: gtk4::Stack,
    pub(super) entry: gtk4::SearchEntry,
    pub(super) phase_ctrl: PhaseController,
    pub(super) door: Cell<Door>,
    pub(super) quiet: Cell<bool>,
    pub(super) marked: RefCell<Option<gtk4::Widget>>,
    pub(super) defaults: RefCell<Option<Defaults>>,
    pub(super) backs: RefCell<Vec<(&'static str, gtk4::Button)>>,
}

thread_local! {
    pub(super) static PAGER: RefCell<std::rc::Weak<Pager>> = const { RefCell::new(std::rc::Weak::new()) };
}

impl Pager {
    pub(super) fn page(&self) -> Option<String> {
        self.stack
            .visible_child_name()
            .map(|n| n.to_string())
            .filter(|n| n != "launcher")
    }

    pub(super) fn page_prefix(&self) -> Option<&'static str> {
        let name = self.page()?;
        PAGES
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| p.prefixes.first().copied())
            .or((name == "prefixes").then_some(":"))
    }

    pub(super) fn default(&self) -> Option<PageDefault> {
        let page = self.page()?;
        let f = self.defaults.borrow().clone()?;
        f(&page)
    }

    fn unmark(&self) {
        if let Some(w) = self.marked.borrow_mut().take() {
            ui::set_pick(&w, false);
        }
    }

    pub(super) fn set_text(&self, text: &str) {
        self.quiet.set(true);
        self.entry.set_text(text);
        self.entry.set_position(-1);
        self.quiet.set(false);
    }

    pub(super) fn show_typed(&self, name: &str) {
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

    pub(super) fn show(&self, name: &str, door: Door) {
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
            Door::Outside => {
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

    pub(super) fn remark(&self) {
        if self.door.get() != Door::Typed || self.marked.borrow().is_some() {
            return;
        }
        if let Some((w, _)) = self.default() {
            ui::set_pick(&w, true);
            *self.marked.borrow_mut() = Some(w);
        }
    }

    pub(super) fn clear_page(&self) {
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
    pub(super) fn back(&self) {
        self.clear_page();
        self.set_text("");
        self.phase_ctrl.reset();
        self.entry.grab_focus();
    }

    pub(super) fn enter_page(&self, enter: bool) {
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
