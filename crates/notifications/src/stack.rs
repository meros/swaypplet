//! The popup notification stack at the top-right.
//!
//! Each card is its own [`CardSurface`], which is what makes the rest of
//! this file short. The compositor's frost and its alpha are per surface, so
//! a card that owns one fades as a material: the blur collapses with the
//! tint instead of hanging on as a frosted rectangle holding no colour. It
//! also unmaps when it goes, so it cannot leave anything of itself behind,
//! and it takes only the clicks that land on it.
//!
//! What is left here is the choreography: which card sits where, which one
//! gives way when the stack is full, and when each one expires.
//!
//! One card per sender (`swaypplet_notifyd::group`). A notification
//! from a sender that already has a card joins it: the card shows the newest,
//! counts the rest, and moves to the newest slot, all on the surface it
//! already has, so a burst is one card updating in place rather than a
//! column of copies. Dismissing or expiring the card closes the whole group;
//! a sender withdrawing one member only takes it off the count. Critical
//! notifications never join a group. The
//! transitions themselves belong to `anim::Reveal`, and the surface to
//! `card_surface::CardSurface`.
//!
//! One column per output, not one column. A card is pinned to the focused
//! output when it is created (`swaypplet_base_core::sway::ipc::focused_output_from`: the panel's
//! `SwayService` when it runs one, else a round trip), and both the
//! layout and the depth cap are per pinned output. They used to be global
//! while the surfaces were placed by the compositor: a notification arriving
//! on the screen you were using pushed the OTHER screen's cards down a slot,
//! and could evict one of them, on a display it was not even on. A card that
//! cannot be pinned (no sway, or an output GDK does not have) keeps the old
//! behaviour, sharing one column with every other unpinned card.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4_layer_shell::Edge;

use super::card::{age_label, populate_card, set_critical_class};
use super::card_surface::CardSurface;
use super::timers::{Timer, cancel_timer, make_timer, pause_timers, resume_timers};
use swaypplet_base_core::naming::display::is_virtual;
use swaypplet_base_core::sway::ipc::SwayService;
use swaypplet_model::store::{Alerts, Corner};
use swaypplet_notifyd::group;
use swaypplet_notifyd::{CloseReason, Notification};
use swaypplet_notifyd::{store, store::NotificationStore};
use swaypplet_ui::anim;

// ── Stack geometry ──
pub(super) const CARD_WIDTH: i32 = 360;
// Offset of the card column from the screen's top/right corner
const EDGE_MARGIN: i32 = swaypplet_tokens::space(4);
// Every card spans the whole column and is placed inside it, so the surface
// never has to move: layer-shell margins are protocol state and animating a
// slot by moving the surface would be a configure round trip per frame.
const WINDOW_WIDTH: i32 = CARD_WIDTH + 2 * EDGE_MARGIN;
const WINDOW_HEIGHT: i32 = 720;
// Cards shown at full size before older ones collapse behind the stack is
// the Alerts tab's `stack`; behind them this many more peek out before the
// oldest is evicted.
const COLLAPSED_TAIL: usize = 2;
// Vertical gap between fully visible cards — matches EDGE_MARGIN for a crisp grid
const GAP: f64 = swaypplet_tokens::space(4) as f64;
// Collapsed cards peek out below the last full card by this much per level
const PEEK: f64 = 10.0;
const PEEK_SCALE_STEP: f64 = 0.06;

/// The Alerts tab. A card keeps the corner it was born with, so a corner
/// change lands on the next card rather than moving the ones on screen.
/// The stack depth is read again on every reflow and eviction, so a new
/// depth applies to the cards on screen at the next arrival or departure.
pub(super) fn alerts() -> Alerts {
    swaypplet_model::store::with(|s| s.alerts())
}

/// One column per corner. Anchors are protocol state on the surface, so a
/// corner is a set of edges rather than a number.
fn anchors_for(corner: Corner) -> &'static [Edge] {
    match corner {
        Corner::TopRight => &[Edge::Top, Edge::Right],
        Corner::TopLeft => &[Edge::Top, Edge::Left],
        Corner::BottomRight => &[Edge::Bottom, Edge::Right],
        Corner::BottomLeft => &[Edge::Bottom, Edge::Left],
    }
}

pub(super) struct Card {
    /// The notification the card shows: its group's newest.
    pub(super) id: u32,
    pub(super) surface: CardSurface,
    pub(super) timer: Timer,
    /// The sender it groups under, or `None` for a card that stands alone
    /// (`group::key`).
    pub(super) group: Option<String>,
    /// Every notification the card stands for, oldest first; `id` is last.
    pub(super) members: Vec<u32>,
    /// When the notification arrived, for the age in the header.
    pub(super) stamp: std::time::SystemTime,
    /// The header's age label, so the minute tick can rewrite it without
    /// rebuilding the card under the pointer.
    pub(super) age: Option<gtk4::Label>,
    /// On its way out: still on screen, but no longer part of the stack.
    pub(super) exiting: bool,
    /// Which column the surface was anchored to, for the reflow.
    pub(super) corner: Corner,
    /// The output the surface is pinned to, by connector name, or `None`
    /// when sway could not say and the compositor placed it. Cards sharing a
    /// value share a column: a card stacks under the cards on ITS screen and
    /// is never moved by one that arrived on the other screen.
    pub(super) output: Option<String>,
}

pub(super) struct State {
    pub(super) app: gtk4::Application,
    // Oldest → newest.
    pub(super) cards: Vec<Card>,
    pub(super) store: Rc<RefCell<NotificationStore>>,
    pub(super) hovered: bool,
    /// The once-a-minute age refresh. Boundary-aimed and alive only while
    /// cards are on screen (P7): a timer that outlives its reason is a
    /// wakeup for nothing.
    pub(super) age_timer: Option<glib::SourceId>,
    /// The process's sway model, when it runs one (the panel hosting the
    /// bar): where the focused output is read from, instead of a blocking
    /// round trip per notification.
    pub(super) sway: Option<Rc<SwayService>>,
    /// The screen (not an extra screen) the last popup went on: where a
    /// popup goes while the focus is on an extra screen (`shell::extra::place`).
    pub(super) last_screen: Option<String>,
}

impl State {
    pub(super) fn active(&self) -> impl Iterator<Item = &Card> {
        self.cards.iter().filter(|c| !c.exiting)
    }
}

/// Manages the popup notification stack at the top-right: newest on top,
/// up to the Alerts tab's `stack` cards fully expanded, older ones collapsed behind
/// the last full card with peeking edges.
pub struct PopupManager {
    state: Rc<RefCell<State>>,
}

impl PopupManager {
    /// Wire the stack to the store's callbacks. Nothing is on screen, and no
    /// surface exists, until a notification arrives.
    pub fn register(app: &gtk4::Application, store: Rc<RefCell<NotificationStore>>) -> Self {
        let state = Rc::new(RefCell::new(State {
            app: app.clone(),
            cards: Vec::new(),
            store: store.clone(),
            hovered: false,
            age_timer: None,
            sway: None,
            last_screen: None,
        }));

        // For good: the popup stack is one per process.
        {
            let st = state.clone();
            store
                .borrow()
                .connect_notify(move |notif| show(&st, notif))
                .forever();
        }
        {
            let st = state.clone();
            store
                .borrow()
                .connect_close(move |id, reason| dismiss(&st, id, reason))
                .forever();
        }
        Self { state }
    }

    /// Read the focused output from `sway` rather than asking sway per card.
    pub fn set_sway(&self, sway: Rc<SwayService>) {
        self.state.borrow_mut().sway = Some(sway);
    }
}

fn show(st: &Rc<RefCell<State>>, notif: &Notification) {
    let store = st.borrow().store.clone();
    if !store.borrow().should_popup(notif) {
        return;
    }

    let id = notif.id;
    let key = group::key(notif);

    // A card already on screen takes this notification in place, keeping its
    // surface so it does not blink out and back: either the notification it
    // shows was replaced (`replaces_id`), or its sender sent another one.
    // A replaced member that the card does not show changes nothing visible.
    let target = {
        let s = st.borrow();
        s.active()
            .find(|c| c.members.contains(&id) || (key.is_some() && c.group == key))
            .map(|c| (c.id, c.members.contains(&id) && c.id != id))
    };
    match target {
        Some((_, true)) => return,
        Some((shown, false)) => {
            let joined = {
                let mut s = st.borrow_mut();
                let hovered = s.hovered;
                let Some(i) = s.cards.iter().position(|c| c.id == shown && !c.exiting) else {
                    return;
                };
                let mut card = s.cards.remove(i);
                let joined = group::join(&mut card.members, id);
                card.id = id;
                cancel_timer(&mut card.timer);
                card.timer = make_timer(&store, notif, hovered);
                if joined {
                    // The group's newest just arrived, so the card takes the
                    // newest slot; reflow moves it there over `move`.
                    s.cards.push(card);
                } else {
                    // An update to what the card shows (a progress tick)
                    // keeps its place, or the stack would reshuffle per tick.
                    s.cards.insert(i, card);
                }
                joined
            };
            refill(st, id, notif);
            if joined {
                log::debug!("notifications: {id} joined its sender's card");
            }
            return;
        }
        None => {}
    }

    // Which screen this card belongs to, decided before anything counts the
    // stack: the depth cap below is per column, and a column is one output.
    //
    // Left unpinned the compositor still puts the surface on the focused
    // output — but nothing then knows WHICH output that was, so the stack
    // laid every card out in one column regardless of screen and a
    // notification arriving on one display pushed the other display's cards
    // down. Ask sway, pin the surface, and keep the name for `reflow`.
    let sway = st.borrow().sway.clone();
    let focused = swaypplet_base_core::sway::ipc::focused_output_from(sway.as_deref());
    // Not on an extra screen unless switched on (`shell::extra`).
    let output = swaypplet_ui::shell::extra::place(
        focused.as_deref(),
        &swaypplet_ui::shell::layer::connectors(),
        swaypplet_ui::shell::extra::Kind::Notifications.allowed(),
        st.borrow().last_screen.as_deref(),
    );
    if let Some(o) = output.as_deref().filter(|o| !is_virtual(o)) {
        st.borrow_mut().last_screen = Some(o.to_string());
    }
    let monitor = output
        .as_deref()
        .and_then(swaypplet_ui::shell::layer::monitor_by_connector);
    if output.is_some() && monitor.is_none() {
        // Sway named an output GDK does not have. Letting the compositor
        // place the surface is still correct, so this is a note rather than
        // a failure.
        log::warn!(
            "notifications: no monitor for output {output:?}; leaving the card to the compositor"
        );
    }
    // The name is kept only when the surface really was pinned to it, so the
    // grouping below can never disagree with where a card is.
    let output = monitor.as_ref().and(output);

    // Evict the oldest popup when this screen's column is full (popup only —
    // the notification stays open in the store/history). Per column, for the
    // same reason the layout is: a busy second screen must not cost the
    // screen you are looking at the card you were reading.
    let evict = {
        let s = st.borrow();
        let column: Vec<u32> = s
            .active()
            .filter(|c| c.output.as_deref() == output.as_deref())
            .map(|c| c.id)
            .collect();
        (column.len() >= usize::from(alerts().stack) + COLLAPSED_TAIL).then(|| column[0])
    };
    if let Some(old_id) = evict {
        start_exit(st, old_id);
    }

    let (app, hovered) = {
        let s = st.borrow();
        (s.app.clone(), s.hovered)
    };
    let corner = alerts().corner;
    let surface = CardSurface::new(
        &app,
        anchors_for(corner),
        WINDOW_WIDTH,
        WINDOW_HEIGHT,
        monitor.as_ref(),
    );
    // The surface's pane is already the design system's card: one key, one
    // radius, one hairline, and the tints `set_critical_class` and `reflow`
    // lay over the key.
    surface.pane().add_css_class("notification-popup-content");
    surface.pane().set_size_request(CARD_WIDTH, -1);
    // The surface spans the whole column so the card can be placed inside it
    // without the surface moving, which means the card itself must hug its
    // content. A pane left to fill would put the card over the entire
    // column, and the compositor would frost every bit of it.
    surface.pane().set_valign(gtk4::Align::Start);
    if corner.is_left() {
        surface.pane().set_halign(gtk4::Align::Start);
        surface.pane().set_margin_start(EDGE_MARGIN);
    } else {
        surface.pane().set_halign(gtk4::Align::End);
        surface.pane().set_margin_end(EDGE_MARGIN);
    }
    set_critical_class(surface.pane(), notif);

    let age = populate_card(surface.pane(), notif, &store, st, &[]);
    if let Some(content) = surface.pane().first_child() {
        surface.set_content(&content);
    }

    // Hovering any card pauses every auto-dismiss timer, so reading one card
    // does not cost you the ones under it.
    let motion = gtk4::EventControllerMotion::new();
    {
        let st = st.clone();
        motion.connect_enter(move |_, _, _| pause_timers(&st));
    }
    {
        let st = st.clone();
        motion.connect_leave(move |_| resume_timers(&st));
    }
    surface.pane().add_controller(motion);

    {
        let mut s = st.borrow_mut();
        let timer = make_timer(&store, notif, hovered);
        s.cards.push(Card {
            id,
            surface,
            timer,
            group: key,
            members: vec![id],
            stamp: notif.timestamp,
            age,
            exiting: false,
            corner,
            output,
        });
    }

    ensure_age_timer(st);
    sync_keyboard_mode(st);
    // Place before showing, so the card fades in where it belongs rather
    // than sliding into its slot from wherever the last one left off.
    reflow(st);
    // The surface is cloned out of the borrow before it is shown: showing it
    // can move keyboard focus into a reply field, whose focus handler pauses
    // the timers and so borrows the state mutably.
    let newest = st.borrow().cards.last().map(|c| c.surface.clone());
    if let Some(surface) = newest {
        surface.show();
    }
}

/// Rebuild the card showing `id` with `notif`, in place, with its group's
/// earlier members listed under it.
///
/// populate_card unparents the old children, which can synthesize pointer
/// crossing events whose handlers borrow the state, so it runs unborrowed.
fn refill(st: &Rc<RefCell<State>>, id: u32, notif: &Notification) {
    let (surface, members, store) = {
        let s = st.borrow();
        let Some(card) = s.active().find(|c| c.id == id) else {
            return;
        };
        (card.surface.clone(), card.members.clone(), s.store.clone())
    };
    let earlier = earlier_members(&store, &members, id);
    let age = populate_card(surface.pane(), notif, &store, st, &earlier);
    set_critical_class(surface.pane(), notif);
    if let Some(content) = surface.pane().first_child() {
        surface.set_content(&content);
    }
    {
        let mut s = st.borrow_mut();
        if let Some(card) = s.cards.iter_mut().find(|c| c.id == id && !c.exiting) {
            card.stamp = notif.timestamp;
            card.age = age;
        }
    }
    sync_keyboard_mode(st);
    reflow(st);
}

/// The group's other members still in the store, newest first.
fn earlier_members(
    store: &Rc<RefCell<NotificationStore>>,
    members: &[u32],
    shown: u32,
) -> Vec<Notification> {
    let store = store.borrow();
    members
        .iter()
        .rev()
        .filter(|m| **m != shown)
        .filter_map(|m| store.all().iter().find(|n| n.id == *m).cloned())
        .collect()
}

/// Keep the header ages honest while cards are on screen.
///
/// One timer for the whole stack rather than one per card, aimed at the
/// minute so every card turns over together, and dropped as soon as the
/// stack empties.
fn ensure_age_timer(st: &Rc<RefCell<State>>) {
    if st.borrow().age_timer.is_some() {
        return;
    }
    let st_c = st.clone();
    let delay = swaypplet_base_core::time::until_next_minute(swaypplet_base_core::time::now());
    let source = glib::timeout_add_local_once(delay, move || {
        {
            let mut s = st_c.borrow_mut();
            s.age_timer = None;
            if s.cards.is_empty() {
                return;
            }
            let now = std::time::SystemTime::now();
            for card in &s.cards {
                if let Some(label) = &card.age {
                    label.set_label(&age_label(card.stamp, now).unwrap_or_default());
                }
            }
        }
        ensure_age_timer(&st_c);
    });
    st.borrow_mut().age_timer = Some(source);
}

/// A notification closed. What that means for its card depends on who
/// closed it and whether the card shows it:
///
/// - The shown one, dismissed or expired: the card goes, and the rest of its
///   group is closed with the same reason, because the card stood for all of
///   them.
/// - The shown one, withdrawn by its sender: the card falls back to the
///   group's next newest, or goes if that was the last.
/// - A member the card does not show: it comes off the count.
fn dismiss(st: &Rc<RefCell<State>>, id: u32, reason: CloseReason) {
    let found = {
        let s = st.borrow();
        s.active()
            .find(|c| c.members.contains(&id))
            .map(|c| (c.id, c.members.clone()))
    };
    let Some((shown, members)) = found else {
        return;
    };
    let rest: Vec<u32> = members.iter().copied().filter(|m| *m != id).collect();
    {
        let mut s = st.borrow_mut();
        if let Some(card) = s.cards.iter_mut().find(|c| c.id == shown && !c.exiting) {
            card.members.retain(|m| *m != id);
        }
    }
    let whole = matches!(reason, CloseReason::Dismissed | CloseReason::Expired);
    if id == shown && (whole || rest.is_empty()) {
        if start_exit(st, id) {
            reflow(st);
        }
        if whole && !rest.is_empty() {
            // The card is already exiting, so these closes find no card.
            let store = st.borrow().store.clone();
            store::store_close_all_of(&store, &rest, reason);
        }
        return;
    }
    let store = st.borrow().store.clone();
    let next = if id == shown {
        rest.last().copied()
    } else {
        Some(shown)
    };
    let notif = next.and_then(|n| store.borrow().all().iter().find(|x| x.id == n).cloned());
    match notif {
        Some(notif) => {
            {
                let mut s = st.borrow_mut();
                if let Some(card) = s.cards.iter_mut().find(|c| c.id == shown && !c.exiting) {
                    card.id = notif.id;
                }
            }
            refill(st, notif.id, &notif);
        }
        // The member to fall back to is not in history (a transient one):
        // nothing is left to show.
        None => {
            if start_exit(st, shown) {
                reflow(st);
            }
        }
    }
}

/// Begin the exit for a card. Returns false if no such card.
///
/// The card stays in the list, marked `exiting`, until its surface says it is
/// actually gone: it is still on screen until then, and dropping it early
/// would take the surface out mid-fade.
fn start_exit(st: &Rc<RefCell<State>>, id: u32) -> bool {
    let surface = {
        let mut s = st.borrow_mut();
        match s.cards.iter_mut().find(|c| c.id == id && !c.exiting) {
            Some(card) => {
                cancel_timer(&mut card.timer);
                card.exiting = true;
                Some(card.surface.clone())
            }
            None => None,
        }
    };
    let Some(surface) = surface else {
        return false;
    };
    let st_c = st.clone();
    surface.connect_hidden(move || retire(&st_c, id));
    surface.hide();
    true
}

/// Drop a card whose surface has finished leaving.
fn retire(st: &Rc<RefCell<State>>, id: u32) {
    {
        let mut s = st.borrow_mut();
        let Some(i) = s.cards.iter().position(|c| c.id == id && c.exiting) else {
            return;
        };
        s.cards.remove(i);
    }
    sync_keyboard_mode(st);
    reflow(st);
}

/// Each card's rank in its OWN output's column, given the cards in the order
/// `reflow` walks them (newest first, the exiting ones already dropped).
///
/// One column per screen is the whole point: a card is stacked under the
/// cards on its own output, and a card that arrives on another screen must
/// not move it. Cards with no output share the one column the compositor
/// placed them in, which is what the stack did for every card before it knew
/// about outputs.
fn ranks_per_output(outputs: &[Option<&str>]) -> Vec<usize> {
    let mut counts: std::collections::HashMap<Option<&str>, usize> =
        std::collections::HashMap::new();
    outputs
        .iter()
        .map(|output| {
            let rank = counts.entry(*output).or_insert(0);
            let this = *rank;
            *rank += 1;
            this
        })
        .collect()
}

/// One showing card, as the layout reads it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placing<'a> {
    pub output: Option<&'a str>,
    pub height: f64,
    /// Its column hangs from the bottom edge.
    pub bottom: bool,
}

/// Where a card goes: its top in its window, its scale, and whether it is
/// collapsed behind the stack.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Slot {
    pub y: f64,
    pub scale: f64,
    pub collapsed: bool,
}

/// The slots of `cards`, newest first, with `full` cards at full size per
/// column; the arithmetic [`reflow`] runs.
pub(super) fn slots(cards: &[Placing], full: usize) -> Vec<Slot> {
    let outputs: Vec<Option<&str>> = cards.iter().map(|c| c.output).collect();
    let ranks = ranks_per_output(&outputs);
    // The running geometry is per column, so a card on one screen never
    // reads a `y` another screen's card left behind.
    let mut columns: std::collections::HashMap<Option<&str>, (f64, f64, f64)> =
        std::collections::HashMap::new();
    let margin = f64::from(EDGE_MARGIN);
    let mut out = Vec::with_capacity(cards.len());
    for (card, rank) in cards.iter().zip(ranks) {
        let column = columns
            .entry(card.output)
            .or_insert((margin, margin, margin));
        let (y, full_top, full_bottom) = column;
        let height = card.height;
        let (slot, scale) = if rank < full {
            let slot = *y;
            *full_top = *y;
            *full_bottom = *y + height;
            *y += height + GAP;
            (slot, 1.0)
        } else {
            let k = (rank - full + 1) as f64;
            let scale = 1.0 - PEEK_SCALE_STEP * k;
            // Far edge peeks PEEK px per level beyond the last full card;
            // clamp so a tall collapsed card can't poke out past the
            // anchored edge.
            let slot = (*full_bottom + PEEK * k - height * scale).max(*full_top + 2.0 * k);
            (slot, scale)
        };
        let y = if card.bottom {
            f64::from(WINDOW_HEIGHT) - slot - height
        } else {
            slot
        };
        out.push(Slot {
            y,
            scale,
            collapsed: rank >= full,
        });
    }
    out
}

/// Give every card its slot: newest nearest the anchored edge, cards past
/// the stack depth collapsed behind the last full one with their far edges
/// peeking out. One column per output ([`ranks_per_output`]).
///
/// Computed with the anchored edge at y = 0 and mirrored for a card whose
/// column hangs from the bottom, so the two layouts are one piece of
/// arithmetic rather than two.
pub(super) fn reflow(st: &Rc<RefCell<State>>) {
    let full = usize::from(alerts().stack);
    let plan: Vec<(CardSurface, Slot)> = {
        let s = st.borrow();
        let showing: Vec<&Card> = s.cards.iter().rev().filter(|c| !c.exiting).collect();
        let outputs: Vec<Option<&str>> = showing.iter().map(|c| c.output.as_deref()).collect();
        let ranks = ranks_per_output(&outputs);
        // Apply recessed state and collapse inner content BEFORE measuring
        // heights: a tall collapsed card shrinks to a uniform glass lip so it
        // never protrudes past the second lip, and a card returning to full
        // visibility restores its real content height before slotting.
        for (card, &rank) in showing.iter().zip(&ranks) {
            let collapsed = rank >= full;
            let pane = card.surface.pane();
            swaypplet_ui::ui::set_card_tint(pane, swaypplet_ui::ui::CardTint::Recessed, collapsed);
            if let Some(content) = pane.first_child() {
                content.set_visible(!collapsed);
            }
        }
        let placing: Vec<Placing> = showing
            .iter()
            .map(|c| Placing {
                output: c.output.as_deref(),
                height: c.surface.height(),
                bottom: c.corner.is_bottom(),
            })
            .collect();
        showing
            .iter()
            .map(|c| c.surface.clone())
            .zip(slots(&placing, full))
            .collect()
    };

    for (
        surface,
        Slot {
            y: slot,
            scale,
            collapsed: _,
        },
    ) in plan
    {
        // A card that has not been shown yet is placed outright: it should
        // fade in where it belongs, not travel there.
        let ms = if surface.is_shown() {
            anim::ms(swaypplet_tokens::motion::MOVE)
        } else {
            0.0
        };
        surface.place_at(slot, ms);
        surface.set_scale(scale);
        surface.clip_input_to_card();
    }
}

/// Every card on screen takes the keyboard when it is clicked, and never
/// otherwise (`OnDemand`). A card with a reply field needs it to be typed
/// into; every card needs it to be clicked through to its sender, because
/// the activation token handed to the sender names the surface that has the
/// keyboard, and a token naming none only marks the window urgent
/// (`activate`). A card on its way out gives it up.
fn sync_keyboard_mode(st: &Rc<RefCell<State>>) {
    let s = st.borrow();
    for card in &s.cards {
        card.surface.set_wants_keyboard(!card.exiting);
    }
}

/// Close every card currently on screen.
pub(super) fn dismiss_all(st: &Rc<RefCell<State>>) {
    let (ids, store) = {
        let s = st.borrow();
        (
            s.cards
                .iter()
                .filter(|c| !c.exiting)
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            s.store.clone(),
        )
    };
    for id in ids {
        store::store_close(&store, id, CloseReason::Dismissed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bug this replaced: one rank counter for every card meant a card
    /// arriving on the second screen took rank 0 and pushed the first
    /// screen's cards down a slot, on a display the new card was not even on.
    #[test]
    fn each_output_ranks_its_own_column() {
        let a = Some("DP-1");
        let b = Some("eDP-1");
        // Newest first, as reflow walks them: a, b, a, a, b.
        assert_eq!(ranks_per_output(&[a, b, a, a, b]), vec![0, 0, 1, 2, 1]);
        // One screen alone is unchanged: 0, 1, 2 …
        assert_eq!(ranks_per_output(&[a, a, a]), vec![0, 1, 2]);
        // A card that could not be pinned falls back to one shared column,
        // which is what every card did before outputs were known.
        assert_eq!(ranks_per_output(&[None, a, None]), vec![0, 0, 1]);
        assert_eq!(ranks_per_output(&[]), Vec::<usize>::new());
    }

    fn card(output: Option<&str>, height: f64, bottom: bool) -> Placing<'_> {
        Placing {
            output,
            height,
            bottom,
        }
    }

    #[test]
    fn full_cards_stack_from_the_edge_and_the_rest_peek_out_behind() {
        let m = f64::from(EDGE_MARGIN);
        let a = Some("DP-1");
        let got = slots(
            &[
                card(a, 100.0, false),
                card(a, 80.0, false),
                card(a, 60.0, false),
                card(a, 60.0, false),
            ],
            2,
        );
        assert_eq!(
            got[0],
            Slot {
                y: m,
                scale: 1.0,
                collapsed: false
            }
        );
        assert_eq!(
            got[1],
            Slot {
                y: m + 100.0 + GAP,
                scale: 1.0,
                collapsed: false
            }
        );
        // The last full card ends at m + 180 + GAP; the first collapsed one
        // shows PEEK px of its far edge past it, the next twice that.
        let bottom = m + 180.0 + GAP;
        let s1 = 1.0 - PEEK_SCALE_STEP;
        assert_eq!(
            got[2],
            Slot {
                y: bottom + PEEK - 60.0 * s1,
                scale: s1,
                collapsed: true
            }
        );
        let s2 = 1.0 - 2.0 * PEEK_SCALE_STEP;
        assert_eq!(got[3].scale, s2);
        assert!((got[3].y - (bottom + 2.0 * PEEK - 60.0 * s2)).abs() < 1e-9);
    }

    #[test]
    fn a_tall_collapsed_card_stays_behind_the_last_full_one() {
        let m = f64::from(EDGE_MARGIN);
        let got = slots(&[card(None, 40.0, false), card(None, 400.0, false)], 1);
        // Clamped to two px per level below the last full card's top.
        assert_eq!(got[1].y, m + 2.0);
    }

    #[test]
    fn a_bottom_column_is_the_top_one_mirrored_and_columns_do_not_mix() {
        let m = f64::from(EDGE_MARGIN);
        let h = f64::from(WINDOW_HEIGHT);
        let got = slots(
            &[
                card(Some("DP-1"), 100.0, true),
                card(Some("eDP-1"), 50.0, false),
                card(Some("DP-1"), 60.0, true),
            ],
            3,
        );
        assert_eq!(got[0].y, h - m - 100.0);
        // The other screen's column starts at its own edge.
        assert_eq!(got[1].y, m);
        assert_eq!(got[2].y, h - (m + 100.0 + GAP) - 60.0);
        assert!(slots(&[], 3).is_empty());
    }
}
