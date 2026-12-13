//! A card centred on the output it opened on, a quarter of the way down:
//! the launcher's and the panel's placement, fitted to that output rather
//! than to whichever screen GDK happened to list first.
//!
//! [`install_monitor_fit`] wires a card and the spacer above it to the
//! window's output; [`CardSize`] is what the card asks for with room to
//! spare.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

/// Breathing room kept between the card and the screen edges when the card's
/// preferred size does not fit the output it opened on.
const CARD_SIDE_MARGIN: i32 = 16;
const CARD_BOTTOM_MARGIN: i32 = 24;

/// Marks a card that had to give up vertical density to fit its output.
/// crates/ui/data/css/09-helm.css answers it by dropping the fixed minimum heights that would
/// otherwise hold the card taller than the screen it is on.
const COMPACT_CLASS: &str = "card-compact";

/// Offset used until the compositor tells us which output the surface landed
/// on. A quarter of 1080p, so the card is roughly in place on the first frame
/// of a display we have not measured yet.
const FALLBACK_TOP_OFFSET: i32 = 270;

/// The size a card asks for when the screen has room, and the sizes it is
/// willing to shrink to when the screen has not.
///
/// `height` is `None` for a card that sizes itself to its content, which is
/// then never given a height request at all. The panel is that case: its
/// sections decide how tall it is.
///
/// A `height` is the tallest the card stands. With a list to scroll
/// ([`install_monitor_fit`]'s `list`) the card follows its content up to it
/// and the list scrolls past it; without one the card is always that tall.
pub struct CardSize {
    pub width: i32,
    pub height: Height,
}

/// How tall a card stands.
#[derive(Clone, Copy, Debug)]
pub enum Height {
    /// Its content decides.
    Content,
    /// At most this tall: with a list ([`Part::List`]) the card follows its
    /// rows up to it; without one it is always this tall.
    Max(i32),
    /// One height per output for a card with a stage ([`Part::Stage`]): the
    /// chrome around the stage is measured, and the stage gets what the rule
    /// gives it (the Helm, docs/helm/spec.md §2.2).
    Stage(StageRule),
}

/// The fixed stage's rule (spec §2.2): `list` is the stage's room past its
/// own minimum, `cap` is `list_full` on an output at least `short_below`
/// tall and `list_short` below it, and a list under `compact_under` with
/// full pads asks the card for compact pads and settles at `list_min` or
/// more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageRule {
    pub list_full: i32,
    pub list_short: i32,
    pub short_below: i32,
    pub list_min: i32,
    pub compact_under: i32,
}

/// The part of a card the fit sizes.
pub enum Part<'a> {
    /// Nothing but the card.
    None,
    /// A list the card grows by, to its [`Height::Max`].
    List(&'a gtk4::ScrolledWindow),
    /// The stage a [`Height::Stage`] card fixes the height of.
    Stage(&'a gtk4::Widget),
}

/// What a card is asked to be on the output it opened on: compact pads on a
/// short one, narrow lines under [`NARROW_UNDER`] wide. Widget properties,
/// not CSS classes: a class reaches `measure` a frame late.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageFit {
    pub compact: bool,
    pub narrow: bool,
}

/// Under this card width, lines that share a row take two (spec §2.4).
pub const NARROW_UNDER: i32 = 720;

/// Where a stage card lands: its pads, its list, its height, its top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StagePlace {
    pub compact: bool,
    pub list: i32,
    pub card: i32,
    pub top: i32,
}

/// The fixed stage (spec §2.2) for a surface `usable` px tall. `chrome`
/// measures the card around the stage with full pads (`false`) or compact
/// ones (`true`); it is called with `false` first, and with `true` only
/// when the card has to go compact, so the last call leaves the pads the
/// answer names.
pub fn stage_fit(usable: i32, rule: &StageRule, mut chrome: impl FnMut(bool) -> i32) -> StagePlace {
    let avail = usable - CARD_BOTTOM_MARGIN;
    let cap = if usable >= rule.short_below {
        rule.list_full
    } else {
        rule.list_short
    };
    let full = chrome(false);
    let list = cap.min(avail - CARD_SIDE_MARGIN - full);
    let (compact, around, list) = if list < rule.compact_under {
        let c = chrome(true);
        let list = (avail - CARD_SIDE_MARGIN - c).clamp(rule.list_min, cap.max(rule.list_min));
        (true, c, list)
    } else {
        (false, full, list)
    };
    let card = around + list;
    let lowered = (0.4 * f64::from(usable - card)).floor() as i32;
    let top = (usable / 4)
        .min(lowered)
        .max(CARD_SIDE_MARGIN)
        .min((avail - card).max(0));
    StagePlace {
        compact,
        list,
        card,
        top,
    }
}

/// Everything the fit needs about one card: its preferred size, and how to
/// ask it to give up vertical density when the output is too short for it.
///
/// The density hook is a callback rather than a CSS class because the fit
/// measures the card immediately after asking it to thin out, and GTK
/// validates style lazily. A class added here does not reach `measure` until
/// a later frame, so the fit would go on placing a card of the height it used
/// to have. Widget properties change the measurement on the spot, so the
/// caller sets those and the fit stays the only thing that reads geometry.
struct Fit {
    size: CardSize,
    on_compact: Option<Rc<dyn Fn(StageFit)>>,
    /// The list that scrolls once a card with a `height` has grown to it.
    list: Option<gtk4::ScrolledWindow>,
    /// The stage a [`Height::Stage`] card fixes.
    stage: Option<gtk4::Widget>,
    /// The output size the card was last fitted to.
    ///
    /// Deciding whether the card has to thin out means asking it for full
    /// density and measuring, which queues a resize, which brings us straight
    /// back here through the `layout` hook. GDK cuts that off with "layout
    /// continuously requested, giving up after 4 tries" and the panel never
    /// appears. Repeating the fit for an output whose size has not changed
    /// cannot reach a different answer, so it is skipped.
    fitted_to: std::cell::Cell<Option<(i32, i32)>>,
}

impl Fit {
    fn set_compact(&self, fit: StageFit) {
        if let Some(on_compact) = &self.on_compact {
            on_compact(fit);
        }
    }
}

/// Fit `card` to the monitor the window is actually on: clamp its size
/// request to what the output can show, then size `top_spacer` so the card
/// sits at the optical foveal sweet spot, a quarter of the way down.
///
/// Every part of this fixes the same class of bug, a fixed number that
/// silently assumes one screen's geometry. The offset came from
/// `monitors().item(0)`, whatever GDK happened to enumerate first, so a
/// 2560x1440 primary handed a 360 px spacer to a card opening on a 1440x900
/// secondary and pushed its lower half past the bottom edge. The sizes came
/// from literals in the builders and from CSS minimums taller than the screen
/// the card had to fit, with no way for anyone to scroll or drag the card
/// back into view.
///
/// Everything is recomputed on map, whenever the surface enters another
/// output, whenever the compositor sends a new size, and whenever the
/// output's geometry changes.
///
/// The card is not re-fitted while it stays mapped and its content grows.
/// Doing that would mean queueing a resize from inside layout, and both cards
/// settle their content before they are shown, so map time is late enough.
///
/// A card given a `list` is the exception that needs no re-fit: the fit only
/// caps how tall the list may grow, so the card's height follows its rows
/// from one query to the next without the fit running again, and its top
/// edge stays where the fit put it.
pub fn install_monitor_fit(
    window: &gtk4::Window,
    top_spacer: &gtk4::Box,
    card: &impl IsA<gtk4::Widget>,
    size: CardSize,
    on_compact: Option<Rc<dyn Fn(StageFit)>>,
    part: Part,
) {
    let card = card.as_ref().clone();
    let (list, stage) = match part {
        Part::None => (None, None),
        Part::List(l) => (Some(l.clone()), None),
        Part::Stage(s) => (None, Some(s.clone())),
    };
    let fit = Rc::new(Fit {
        size,
        on_compact,
        list,
        stage,
        fitted_to: std::cell::Cell::new(None),
    });

    // The preferred size and offset stand in until an output is known, so the
    // card looks exactly as designed on a screen big enough to hold it and
    // never flashes at some placeholder size on the way there.
    card.set_width_request(fit.size.width);
    if let Height::Stage(_) = fit.size.height {
        // The card stands as tall as its chrome and its stage; it never
        // stretches past them.
        card.set_valign(gtk4::Align::Start);
    }
    if let Height::Max(height) = fit.size.height {
        match &fit.list {
            // The card hugs its content from the top down; the list's natural
            // height is what it grows by, up to the cap set in `fit_card`.
            Some(list) => {
                card.set_valign(gtk4::Align::Start);
                list.set_vexpand(false);
                list.set_min_content_height(0);
                list.set_propagate_natural_height(true);
                list.set_max_content_height(height);
            }
            None => card.set_height_request(height),
        }
    }
    top_spacer.set_height_request(FALLBACK_TOP_OFFSET);

    // The geometry watch has to move with the surface: a mode change on an
    // output we already left must not resize this card.
    let tracked: Rc<RefCell<Option<(gtk4::gdk::Monitor, glib::SignalHandlerId)>>> =
        Rc::new(RefCell::new(None));

    // Wayland delivers wl_surface.enter after the surface is mapped, so the
    // map pass usually has no output to measure yet and the enter below is
    // what places the card. Both paths are wired because a remap onto the
    // same output emits no enter.
    window.connect_map({
        let top_spacer = top_spacer.clone();
        let card = card.clone();
        let fit = fit.clone();
        let tracked = tracked.clone();
        move |window| refresh_monitor_fit(window, &top_spacer, &card, &fit, &tracked)
    });

    // The watch goes with the surface: a window built again on every open
    // (the Helm) would otherwise leave one handler on the monitor per build.
    window.connect_unrealize({
        let tracked = tracked.clone();
        move |_| {
            if let Some((monitor, handler)) = tracked.borrow_mut().take() {
                monitor.disconnect(handler);
            }
        }
    });

    window.connect_realize({
        let top_spacer = top_spacer.clone();
        let card = card.clone();
        let fit = fit.clone();
        let tracked = tracked.clone();
        move |window| {
            let Some(surface) = window.surface() else {
                return;
            };
            surface.connect_enter_monitor({
                // Weak: the surface is not the window's to drop.
                let window = window.downgrade();
                let top_spacer = top_spacer.downgrade();
                let card = card.downgrade();
                let fit = Rc::downgrade(&fit);
                let tracked = tracked.clone();
                move |_, _| {
                    if let (Some(window), Some(top_spacer), Some(card), Some(fit)) = (
                        window.upgrade(),
                        top_spacer.upgrade(),
                        card.upgrade(),
                        fit.upgrade(),
                    ) {
                        refresh_monitor_fit(&window, &top_spacer, &card, &fit, &tracked);
                    }
                }
            });

            // The compositor's configure is the only place the surface's real
            // height comes from, and it arrives after both the map and the
            // enter that precede it. Without this the fit runs against a
            // height that is either uninitialised or left over from the
            // output the surface just left. `Fit::fitted_to` is what keeps
            // this from becoming a resize loop.
            surface.connect_layout({
                // Weak: the surface is not the window's to drop.
                let window = window.downgrade();
                let top_spacer = top_spacer.downgrade();
                let card = card.downgrade();
                let fit = Rc::downgrade(&fit);
                let tracked = tracked.clone();
                move |_, _, _| {
                    if let (Some(window), Some(top_spacer), Some(card), Some(fit)) = (
                        window.upgrade(),
                        top_spacer.upgrade(),
                        card.upgrade(),
                        fit.upgrade(),
                    ) {
                        refresh_monitor_fit(&window, &top_spacer, &card, &fit, &tracked);
                    }
                }
            });
        }
    });
}

/// Resolve the current output, re-hang the geometry watch if it changed, then
/// re-fit. Does nothing while the surface has no output yet, leaving whatever
/// size and offset were set last.
fn refresh_monitor_fit(
    window: &gtk4::Window,
    top_spacer: &gtk4::Box,
    card: &gtk4::Widget,
    fit: &Rc<Fit>,
    tracked: &Rc<RefCell<Option<(gtk4::gdk::Monitor, glib::SignalHandlerId)>>>,
) {
    let Some(monitor) = surface_monitor(window) else {
        return;
    };

    let unchanged = tracked
        .borrow()
        .as_ref()
        .is_some_and(|(watched, _)| watched == &monitor);
    if !unchanged {
        if let Some((previous, handler)) = tracked.borrow_mut().take() {
            previous.disconnect(handler);
        }
        // Weak on the widgets and the fit, because the monitor outlives the
        // window: a strong capture kept a closed launcher alive for the
        // session, and the fit's own callback holds the Helm's field and
        // stage, which kept a dropped Helm.
        let handler = monitor.connect_geometry_notify({
            let window = window.downgrade();
            let top_spacer = top_spacer.downgrade();
            let card = card.downgrade();
            let fit = Rc::downgrade(fit);
            let tracked = Rc::downgrade(tracked);
            move |_| {
                if let (Some(window), Some(top_spacer), Some(card), Some(fit), Some(tracked)) = (
                    window.upgrade(),
                    top_spacer.upgrade(),
                    card.upgrade(),
                    fit.upgrade(),
                    tracked.upgrade(),
                ) {
                    refresh_monitor_fit(&window, &top_spacer, &card, &fit, &tracked);
                }
            }
        });
        *tracked.borrow_mut() = Some((monitor.clone(), handler));
    }

    fit_card(window, &monitor, top_spacer, card, fit);
}

/// The height the card actually has to play with.
///
/// The monitor is the wrong number on an output carrying a bar. The panel's
/// layer surface is anchored to all four edges, so the compositor hands it
/// the output minus the bar's exclusive zone, measured here at 61 logical px,
/// and a card fitted to the full monitor puts its bottom row behind the bar.
///
/// Only the surface knows the real figure, and it knows it late: before its
/// first configure it reports a height of 1, and just after it moves output
/// it still reports the size the previous output gave it.
///
/// So it is believed only when it is at least half the output, which no bar
/// eats into, and capped at the output, which no configure can exceed. A
/// height of 1 taken at face value would fit the card to nothing and squeeze
/// its rows below their minimum for a frame, which GTK complains about by the
/// screenful. Whatever this returns early is corrected by the `layout` hook
/// in [`install_monitor_fit`] as soon as the real size arrives.
fn usable_height(window: &gtk4::Window, monitor: &gtk4::gdk::Monitor) -> i32 {
    believed_height(
        window.surface().map(|surface| surface.height()),
        monitor.geometry().height(),
    )
}

/// [`usable_height`]'s rule: the surface's `reported` height when it is at
/// least half the `screen`, capped at the screen; else the screen.
fn believed_height(reported: Option<i32>, screen: i32) -> i32 {
    reported
        .filter(|height| height * 2 >= screen)
        .map_or(screen, |height| height.min(screen))
}

/// The output this window is displayed on.
///
/// `monitor_at_surface` answers from the output the compositor sent
/// wl_surface.enter for, which is also the right answer when a layer surface
/// was pinned to an output explicitly. It is `None` until that enter arrives.
fn surface_monitor(window: &gtk4::Window) -> Option<gtk4::gdk::Monitor> {
    let surface = window.surface()?;
    gtk4::gdk::Display::default()?.monitor_at_surface(&surface)
}

/// Clamp the card's size request to the output, thin it out if it still does
/// not fit, then place it.
///
/// The order matters. Width is settled first because the card's minimum
/// height is a function of its width: rows wrap and grow taller as the card
/// narrows, and an offset computed against the wide measurement would put the
/// card back off the bottom of the screen.
fn fit_card(
    window: &gtk4::Window,
    monitor: &gtk4::gdk::Monitor,
    top_spacer: &gtk4::Box,
    card: &gtk4::Widget,
    fit: &Fit,
) {
    // Monitor geometry is in logical pixels, the same space size requests and
    // the spacer's height are in, so a scaled output needs no conversion.
    let screen_width = monitor.geometry().width();
    let screen_height = usable_height(window, monitor);

    if fit.fitted_to.get() == Some((screen_width, screen_height)) {
        return;
    }
    fit.fitted_to.set(Some((screen_width, screen_height)));

    // The clamp lowers the request, which is a floor, so it cannot pull a
    // card below the minimum width its own content demands: GTK allocates the
    // larger of the two. Rows that wrap are what let the content minimum fall
    // far enough for this to bite.
    let usable_width = (screen_width - 2 * CARD_SIDE_MARGIN).max(0);
    card.set_width_request(fit.size.width.min(usable_width));

    // Ask the card what it will really be given rather than assuming it got
    // the request: for a card whose content is wider than the clamp, the two
    // differ, and measuring a height for a width the card has already refused
    // is both an over-estimate and a GTK warning.
    let (width, _, _, _) = card.measure(gtk4::Orientation::Horizontal, -1);

    if let (Height::Stage(rule), Some(stage)) = (fit.size.height, &fit.stage) {
        let narrow = width < NARROW_UNDER;
        // The stage at its own minimum, so the card's minimum is its chrome
        // plus that: what the stage needs to stand at all (a page header,
        // the field) counts as chrome, and the rule's list is the room past
        // it.
        stage.set_size_request(-1, -1);
        let place = stage_fit(screen_height, &rule, |compact| {
            fit.set_compact(StageFit { compact, narrow });
            card.measure(gtk4::Orientation::Vertical, width).0
        });
        let stage_min = stage.measure(gtk4::Orientation::Vertical, -1).0;
        stage.set_size_request(-1, stage_min + place.list);
        if place.compact {
            card.add_css_class(COMPACT_CLASS);
        } else {
            card.remove_css_class(COMPACT_CLASS);
        }
        log::debug!(
            "fit: stage on {screen_width}x{screen_height}: list {} card {} top {}{}",
            place.list,
            place.card,
            place.top,
            if place.compact { " compact" } else { "" }
        );
        top_spacer.set_height_request(place.top);
        return;
    }

    let room = (screen_height - CARD_BOTTOM_MARGIN).max(0);
    // A fixed-height card flush against the top is the tallest it can ever be
    // here, so that is the ceiling. The offset below then decides where in
    // the remaining room it actually sits.
    let ceiling = match fit.size.height {
        Height::Max(height) => Some(height.min(room)),
        _ => None,
    };
    match (ceiling, &fit.list) {
        (Some(ceiling), Some(list)) => cap_list(card, list, width, ceiling),
        (Some(ceiling), None) => card.set_height_request(ceiling),
        (None, _) => {}
    }

    // A short output needs the card thinned before it is placed, because the
    // lists inside it hold a floor tall enough on its own to outgrow the whole
    // screen, and no offset can rescue a card that does not fit at any offset.
    //
    // Full density is asked for first every time, so a card that visits a
    // small output once does not stay thin for the rest of the session.
    let narrow = width < NARROW_UNDER;
    fit.set_compact(StageFit {
        compact: false,
        narrow,
    });
    card.remove_css_class(COMPACT_CLASS);
    let mut card_min = card.measure(gtk4::Orientation::Vertical, width).0;
    if card_min > room {
        fit.set_compact(StageFit {
            compact: true,
            narrow,
        });
        // The class only carries padding and margin trims, which the callback
        // above cannot express. It lands a frame late, and that is harmless
        // here: everything it changes makes the card shorter, so measuring
        // without it errs towards leaving the card more room than it needs.
        card.add_css_class(COMPACT_CLASS);
        card_min = card.measure(gtk4::Orientation::Vertical, width).0;
    }

    // A card taller than three quarters of the screen has to start above the
    // sweet spot, or its bottom rows, the launcher's last results among them,
    // sit off-screen where nothing can reach them.
    //
    // A card that grows with its list is placed for the tallest it can grow
    // to, not for what it holds now, so its top edge (the launcher's search
    // field) stays put while the rows below come and go.
    let grows_to = ceiling.filter(|_| fit.list.is_some());
    top_spacer.set_height_request(top_offset(screen_height, room, card_min, grows_to));
}

/// How far down the card starts: a quarter of the screen, the sweet spot,
/// unless the card would then run past `room`. A card that grows with its
/// list to `grows_to` is placed for that height rather than for `card_min`.
fn top_offset(screen_height: i32, room: i32, card_min: i32, grows_to: Option<i32>) -> i32 {
    let tallest = grows_to.map_or(card_min, |ceiling| card_min.max(ceiling));
    let limit = (room - tallest).max(0);
    (screen_height / 4).min(limit)
}

/// Cap `list` so the card around it grows to `ceiling` and no further.
///
/// What the card spends around the list (its padding, the search field) is
/// measured rather than assumed: the list is capped at nothing, and the card
/// and the list measured, and the difference to `ceiling` is what the rows
/// may have. The list's own height at that cap is taken back out, because it
/// is not nothing: a scrolled window stands at least as tall as its
/// scrollbar's minimum length, which the rows fill once there are any.
fn cap_list(card: &gtk4::Widget, list: &gtk4::ScrolledWindow, width: i32, ceiling: i32) {
    list.set_max_content_height(0);
    let card_height = card.measure(gtk4::Orientation::Vertical, width).1;
    let list_height = list.measure(gtk4::Orientation::Vertical, -1).1;
    let around = card_height - list_height;
    list.set_max_content_height((ceiling - around).max(0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_surface_is_believed_only_once_it_is_most_of_the_screen() {
        // Before its first configure a surface reports 1 px: not believed.
        assert_eq!(believed_height(Some(1), 1080), 1080);
        assert_eq!(believed_height(None, 1080), 1080);
        // The output minus a bar's exclusive zone is.
        assert_eq!(believed_height(Some(1019), 1080), 1019);
        assert_eq!(believed_height(Some(540), 1080), 540);
        assert_eq!(believed_height(Some(539), 1080), 1080);
        // The size the previous, larger output gave it is capped.
        assert_eq!(believed_height(Some(1440), 1080), 1080);
    }

    /// The Helm's rule (spec §2.2) and its measured chrome: 328 with full
    /// pads, 280 compact, 352 on a narrow card.
    const HELM: StageRule = StageRule {
        list_full: 280,
        list_short: 232,
        short_below: 950,
        list_min: 80,
        compact_under: 120,
    };

    fn place(usable: i32, full: i32) -> StagePlace {
        stage_fit(usable, &HELM, |compact| if compact { 280 } else { full })
    }

    /// Spec §2.4, with the bar's 61 px exclusive zone taken off each output.
    #[test]
    fn one_card_height_per_output() {
        let p = |compact, list, card, top| StagePlace {
            compact,
            list,
            card,
            top,
        };
        // 2560 x 1440
        assert_eq!(place(1379, 328), p(false, 280, 608, 308));
        // 1920 x 1080
        assert_eq!(place(1019, 328), p(false, 280, 608, 164));
        // 2880 x 1800 at scale 2
        assert_eq!(place(839, 328), p(false, 232, 560, 111));
        // a 600 x 900 window: narrow, its actions on two lines
        assert_eq!(place(839, 352), p(false, 232, 584, 102));
        // 1200 x 480: full pads leave 51, so compact
        assert_eq!(place(419, 328), p(true, 99, 379, 16));
        // the shortest output the Helm must work on (450)
        assert_eq!(place(389, 328), p(true, 80, 360, 5));
    }

    #[test]
    fn compact_is_measured_only_when_needed() {
        let mut asked = Vec::new();
        stage_fit(1019, &HELM, |c| {
            asked.push(c);
            328
        });
        assert_eq!(asked, [false]);
        asked.clear();
        stage_fit(419, &HELM, |c| {
            asked.push(c);
            if c { 280 } else { 328 }
        });
        // The last call leaves the pads the answer names.
        assert_eq!(asked, [false, true]);
    }

    #[test]
    fn the_card_starts_a_quarter_down_unless_it_would_run_off() {
        assert_eq!(top_offset(1080, 1000, 400, None), 270);
        // Taller than three quarters: it starts higher, flush at worst.
        assert_eq!(top_offset(1080, 1000, 900, None), 100);
        assert_eq!(top_offset(1080, 1000, 1200, None), 0);
        // A card that grows is placed for the height it grows to.
        assert_eq!(top_offset(1080, 1000, 400, Some(850)), 150);
        assert_eq!(top_offset(1080, 1000, 400, Some(300)), 270);
    }
}
