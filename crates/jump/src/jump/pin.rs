//! Pins: a workspace kept in sight, live, in a corner of the screen.
//!
//! `swaypplet pin` pins the workspace you are on, or unpins it; `p` in the
//! Super+Tab card does the same for the one selected. Then you go elsewhere,
//! and the pin keeps showing it: a build scrolling, a Claude session
//! thinking, a video.
//!
//! A pin is a workspace view (`view.rs`, the same card the bar's peek shows)
//! on its own small layer surface, at the view's frame cap. A pin hides while its workspace is on a screen, since
//! then the real thing is in sight, and its capture stops with it.
//!
//! That rule made pinning silent: you pin the workspace you are on, which is
//! exactly when its pin hides. So every change says so. Pinning and
//! unpinning show the OSD card on every screen, a new pin shows itself in
//! its corner for a moment before it steps aside, it slides in and out
//! instead of popping, and the bar and the Super+Tab card mark every pinned
//! workspace ([`is_pinned`]). On the pin itself, pointing shows what a click
//! does and a × to unpin; right or middle click also unpins.
//!
//! A pin follows focus: it stands on the screen you are working on, and moves
//! when you move. A layer surface belongs to one output, so moving is
//! rebuilding the surface there.
//!
//! A pin can be moved, too (the move button on its footer, or Move in the
//! bar's popover): a sheet on every screen shows where it will stand, and a
//! click there fixes it (`spot.rs`). A fixed pin stays on that screen, at
//! that place, whatever has the focus, and the others stack without it.
//! "Follow focus" lets it go back to following. A fixed pin whose screen is
//! unplugged follows focus until the screen comes back.
//!
//! Which corner, how big, and how many frames a second is the Pins &
//! previews setting, on the settings' Bar tab. It applies live, down the
//! same rebuild ([`Pins::follow_setting`]).
//!
//! The bar is where pins live when they are not floating (`swaypplet_bar::pins`): a
//! mark while any exist, a popover with every pin live, and a tuck that takes
//! the floating cards away without unpinning anything.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use gtk4_layer_shell::{Edge, LayerShell as _};

use super::live;
use super::scene::{self, Scene};
use super::spot::{self, Spot};
use super::view::{self, PIN_GLYPH, UNPIN_GLYPH, View};
use swaypplet_base_core::service::Changes;
use swaypplet_base_core::sway::ipc::SwayService;
use swaypplet_model::{store, store::Corner};
use swaypplet_ui::shell::{Namespace, Surface, layer};

/// From the screen's side, left or right.
const MARGIN_SIDE: i32 = swaypplet_tokens::space(5);
/// From the bottom edge, clear of the bar, which is there.
const MARGIN_BOTTOM: i32 = 2 * swaypplet_tokens::space(7);
/// From the top edge. Nothing of the shell's is up there, so the same gap as
/// from the side.
const MARGIN_TOP: i32 = MARGIN_SIDE;
/// The pin's move button: arrows four ways.
const MOVE_GLYPH: &str = "\u{f01be}";
/// Between stacked pins.
const GAP: i32 = swaypplet_tokens::space(4);
/// How long a new pin shows itself before its workspace's own screen hides
/// it: long enough to see where it lives.
const INTRODUCE: Duration = Duration::from_millis(1600);
/// How long a workspace the switcher committed to counts as on screen
/// before sway confirms it. The switch lands in tens of milliseconds; the
/// limit is for a switch that never comes (something else moved you first,
/// and the switcher put the row away instead).
const ARRIVAL: Duration = Duration::from_millis(1000);
/// A pin slides in from, and out to, the screen's edge by this much.
const SLIDE_PX: f64 = 48.0;

/// A pin's full height on screen, for a picture box `h` tall: the picture,
/// the footer, the padding, and the gap to the next.
fn pin_step(h: i32) -> i32 {
    h + 32 + 16 + GAP
}

/// Where the pins stand in their corner (the Pins & previews setting).
struct Placement {
    /// The edge they stack away from, oldest nearest, and its margin.
    stack: Edge,
    margin: i32,
    /// The side they stand against, and slide in from.
    side: Edge,
    /// The slide, signed the way `anim::SlideBin` takes it: positive is
    /// toward the right edge.
    slide: f64,
    /// The surface's own margin from `side`. The card keeps [`MARGIN_SIDE`]
    /// inside it besides (see `build_window`).
    side_margin: i32,
    /// Measured from the screen's edges, over the bar's reserved strip: a
    /// fixed pin stands where its sheet showed it, and the sheet covers the
    /// whole screen.
    over_bar: bool,
}

/// Where a pin stands: fixed at its spot, or in the setting's corner.
fn placement_for(corner: Corner, fixed: Option<&Spot>) -> Placement {
    match fixed {
        None => placement(corner),
        Some(spot) => Placement {
            margin: spot.y,
            side_margin: (spot.x - MARGIN_SIDE).max(0),
            over_bar: true,
            ..placement(spot.corner)
        },
    }
}

fn placement(corner: Corner) -> Placement {
    let (stack, margin) = if corner.is_bottom() {
        (Edge::Bottom, MARGIN_BOTTOM)
    } else {
        (Edge::Top, MARGIN_TOP)
    };
    let (side, slide) = if corner.is_left() {
        (Edge::Left, -SLIDE_PX)
    } else {
        (Edge::Right, SLIDE_PX)
    };
    Placement {
        stack,
        margin,
        side,
        slide,
        side_margin: 0,
        over_bar: false,
    }
}

// ── Who is pinned, for the bar and the Super+Tab card ───────────────────

thread_local! {
    static PINNED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static TUCKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LISTENERS: Changes = Changes::new();
    /// The one set of pins, for the bar to act on.
    static HANDLE: RefCell<Option<Pins>> = const { RefCell::new(None) };
}

/// Every pinned workspace, oldest first.
pub fn pinned() -> Vec<String> {
    PINNED.with(|p| p.borrow().clone())
}

/// Whether the floating pins are tucked into the bar.
pub fn tucked() -> bool {
    TUCKED.with(std::cell::Cell::get)
}

/// The process's pins, once the app has made them.
pub fn handle() -> Option<Pins> {
    HANDLE.with(|h| h.borrow().clone())
}

fn notify() {
    LISTENERS.with(Changes::fire);
}

/// Whether `workspace` is pinned right now.
pub fn is_pinned(workspace: &str) -> bool {
    PINNED.with(|p| p.borrow().iter().any(|w| w == workspace))
}

/// Call `f` with `owner` whenever a workspace is pinned or unpinned, while
/// `owner` lives.
pub fn watch<O: glib::prelude::IsA<glib::Object>>(owner: &O, f: impl Fn(&O) + 'static) {
    LISTENERS.with(|l| l.watch(owner, f));
}

/// [`watch`] for the rest of the process.
pub fn observe_forever(f: impl Fn() + 'static) {
    LISTENERS.with(|l| l.forever(f));
}

/// Observers of the pins registered now.
pub fn slot_count() -> usize {
    LISTENERS.with(Changes::len)
}

fn publish(names: Vec<String>) {
    let changed = PINNED.with(|p| {
        let mut p = p.borrow_mut();
        let changed = *p != names;
        *p = names;
        changed
    });
    if changed {
        notify();
    }
}

/// Go to `workspace`: what a click on its picture does, pinned or peeked.
pub fn go(workspace: &str) {
    swaypplet_base_core::sway::ipc::run_command(&format!(
        "workspace \"{}\"",
        workspace.replace('\\', "\\\\").replace('"', "\\\"")
    ));
}

// ── The pins ────────────────────────────────────────────────────────────

/// What a region pin follows: one window, and the piece of it.
#[derive(Clone)]
struct RegionPin {
    id: String,
    con_id: i64,
    crop: live::Crop,
}

struct Pin {
    /// Who the pin is: the workspace's name, or `window:<identifier>` for a
    /// region pin.
    key: String,
    /// The workspace it shows, or the one its window is on; while that is on
    /// a screen, the pin hides.
    workspace: String,
    /// The footer's label.
    label: String,
    /// `Some` for a piece of one window rather than a whole workspace.
    region: Option<RegionPin>,
    surface: Surface,
    /// The picture and its footer; it rebuilds itself when the workspace
    /// changes shape.
    view: View,
    /// Until then the pin shows even though its workspace is on a screen.
    introduce_until: Option<Instant>,
    /// The output its surface is on.
    output: Option<String>,
    /// Where it was put by hand, if it was: then it stays there rather than
    /// following focus (`spot.rs`).
    fixed: Option<Spot>,
}

impl Drop for Pin {
    fn drop(&mut self) {
        // The capture before the surface it draws into.
        self.view.stop();
    }
}

type Notice = Box<dyn Fn(&str, &str)>;

#[derive(Default)]
struct Inner {
    app: Option<gtk4::Application>,
    sway: Option<Rc<SwayService>>,
    notice: Option<Notice>,
    pins: Vec<Pin>,
    tucked: bool,
    /// Held out of sight while the Super+Tab switcher is up. Not the same
    /// as tucked: nothing changes in the bar, and they come back on their
    /// own when it closes.
    held: bool,
    /// The last tree read asked for, and the newest one applied. Reads run
    /// on threads of their own and can land out of order; an older one
    /// landing last put back the windows of a moment before, and a window
    /// opened in between stayed out of the pin until sway next said
    /// something.
    reads: Reads,
    /// The workspace the switcher has just committed to, counted as on
    /// screen until sway says it is or [`ARRIVAL`] runs out. See
    /// [`Pins::expect_arrival`].
    arriving: Option<(String, Instant)>,
    /// The Pins & previews setting the surfaces were built for. See
    /// [`Pins::follow_setting`].
    setting: store::Pins,
    /// Whether pins may stand on an extra screen (`shell::extra`), as the
    /// surfaces were last placed for.
    on_extra: bool,
    /// The screen (not an extra screen) a pin last went on: where pins go
    /// while the focus is on an extra screen.
    last_screen: Option<String>,
}

#[derive(Clone, Default)]
pub struct Pins {
    inner: Rc<RefCell<Inner>>,
}

impl Pins {
    pub fn new(app: &gtk4::Application) -> Pins {
        let pins = Pins::default();
        {
            let mut inner = pins.inner.borrow_mut();
            inner.app = Some(app.clone());
            inner.setting = store::with(|s| s.pins());
        }
        {
            let pins = pins.clone();
            store::observe_forever(move || pins.follow_setting());
        }
        HANDLE.with(|h| h.replace(Some(pins.clone())));
        pins
    }

    /// Follow the Pins & previews setting, live. A new size or corner
    /// rebuilds every pin's surface where it stands, down the path
    /// [`Self::follow`] takes to move one to another screen; a new frame
    /// rate lets go of every capture, and the refresh after starts each
    /// shown pin again at the new rate. Hidden pins capture nothing, so
    /// they pick the rate up when they next show.
    fn follow_setting(&self) {
        let now = store::with(|s| s.pins());
        let was = std::mem::replace(&mut self.inner.borrow_mut().setting, now);
        let extra = swaypplet_ui::shell::extra::Kind::Pins.allowed();
        let extra_was = std::mem::replace(&mut self.inner.borrow_mut().on_extra, extra);
        if was == now {
            // The extra-screen switch moves pins off a TV, or lets them
            // follow the focus onto it.
            if extra_was != extra {
                self.refresh();
            }
            return;
        }
        if was.size != now.size || was.corner != now.corner {
            let n = self.inner.borrow().pins.len();
            for i in 0..n {
                let output = self.inner.borrow().pins[i].output.clone();
                self.rebuild(i, output);
            }
            self.stack();
        } else {
            for pin in &mut self.inner.borrow_mut().pins {
                pin.view.stop();
            }
        }
        self.refresh();
    }

    /// Take the floating pins away, or bring them back. Nothing is unpinned:
    /// the bar keeps showing every pin while they are tucked.
    pub fn set_tucked(&self, tucked: bool) {
        self.inner.borrow_mut().tucked = tucked;
        TUCKED.with(|t| t.set(tucked));
        notify();
        self.refresh();
    }

    /// Hide every pin while the Super+Tab switcher is up, and bring them
    /// back after. The switcher's workspaces and its ring are under the
    /// pins' layer, and a pin over them hides part of what you choose from.
    pub fn set_held(&self, held: bool) {
        if self.inner.borrow().held == held {
            return;
        }
        self.inner.borrow_mut().held = held;
        self.refresh();
    }

    /// The switcher committed to `workspace`: its pin stays hidden through
    /// the switch.
    ///
    /// The switcher lets go of the pins as it closes, and the switch it
    /// commits reaches sway a moment later. In between, a pin of the
    /// workspace being switched to saw it off screen, slid in, and slid out
    /// again once the switch landed: a sub-second flash of exactly the pin
    /// the switch makes pointless. Call this before [`Self::set_held`]
    /// `(false)`.
    pub fn expect_arrival(&self, workspace: &str) {
        self.inner.borrow_mut().arriving = Some((workspace.to_string(), Instant::now() + ARRIVAL));
        // Look again once the wait is over, in case no sway event comes.
        let this = self.clone();
        glib::timeout_add_local_once(ARRIVAL + Duration::from_millis(20), move || {
            this.refresh();
        });
    }

    /// Go to a pinned workspace.
    pub fn go(&self, workspace: &str) {
        go(workspace);
    }

    /// Follow sway: rebuild a pin whose workspace changed shape, and hide
    /// the ones whose workspace is on a screen.
    ///
    /// On every window change too, and not only the ones the bar's model
    /// sees: that model leaves out where windows are and which they are, so
    /// a window opened or closed beside another of the same process, moved
    /// within a workspace, resized, or mapped again under a new identifier
    /// changed nothing in it, and the pin kept capturing the windows it had.
    pub fn set_sway(&self, sway: Rc<SwayService>) {
        let this = self.clone();
        sway.window_changes().forever(move || this.refresh());
        self.inner.borrow_mut().sway = Some(sway);
        self.refresh();
    }

    /// How a pin or an unpin is announced: an icon and a line, which the app
    /// shows on the OSD card.
    pub fn set_notice(&self, notice: impl Fn(&str, &str) + 'static) {
        self.inner.borrow_mut().notice = Some(Box::new(notice));
    }

    /// Pin the focused workspace, or unpin it when it already is.
    pub fn toggle_focused(&self) {
        let this = self.clone();
        swaypplet_base_core::spawn::spawn_work(
            || {
                let mut conn = swaypplet_base_core::sway::ipc::connect().ok()?;
                let ws = conn
                    .get_workspaces()
                    .ok()?
                    .into_iter()
                    .find(|w| w.focused)?;
                Some((ws.name, ws.output))
            },
            move |found| {
                let Some((name, output)) = found else { return };
                let output = this.placed(Some(output));
                this.toggle_on(name, output);
            },
        );
    }

    /// Pin `workspace` on the focused output, or unpin it. Returns whether
    /// it is pinned afterwards.
    pub fn toggle(&self, workspace: String) -> bool {
        let sway = self.inner.borrow().sway.clone();
        let output = self.placed(swaypplet_base_core::sway::ipc::focused_output_from(
            sway.as_deref(),
        ));
        self.toggle_on(workspace, output)
    }

    /// Where a pin for the focused output `focused` goes: there, unless it
    /// is an extra screen pins may not stand on (`shell::extra::place`).
    fn placed(&self, focused: Option<String>) -> Option<String> {
        let output = swaypplet_ui::shell::extra::place(
            focused.as_deref(),
            &layer::connectors(),
            swaypplet_ui::shell::extra::Kind::Pins.allowed(),
            self.inner.borrow().last_screen.as_deref(),
        );
        if let Some(o) = output
            .as_deref()
            .filter(|o| !swaypplet_base_core::naming::display::is_virtual(o))
        {
            self.inner.borrow_mut().last_screen = Some(o.to_string());
        }
        output
    }

    fn toggle_on(&self, workspace: String, output: Option<String>) -> bool {
        if self.is_pinned(&workspace) {
            self.unpin(&workspace);
            false
        } else {
            self.pin_on(workspace, output);
            true
        }
    }

    fn is_pinned(&self, workspace: &str) -> bool {
        self.inner.borrow().pins.iter().any(|p| p.key == workspace)
    }

    fn announce(&self, icon: &str, verb: &str, label: &str) {
        if let Some(notice) = &self.inner.borrow().notice {
            notice(icon, &format!("{verb} {label}"));
        }
    }

    fn publish(&self) {
        publish(
            self.inner
                .borrow()
                .pins
                .iter()
                .filter(|p| p.region.is_none())
                .map(|p| p.workspace.clone())
                .collect(),
        );
    }

    fn pin_on(&self, workspace: String, output: Option<String>) {
        let Some(app) = self.inner.borrow().app.clone() else {
            return;
        };
        let monitor = output.as_deref().and_then(layer::monitor_by_connector);
        let label = swaypplet_base_core::sway::workspace::label_for_name(&workspace);
        let at = placement(self.inner.borrow().setting.corner);
        let parts = build_window(&app, monitor.as_ref(), &label, &at);

        self.wire(&parts, &workspace);

        self.inner.borrow_mut().pins.push(Pin {
            key: workspace.clone(),
            workspace: workspace.clone(),
            label: label.clone(),
            region: None,
            surface: parts.surface,
            view: parts.view,
            introduce_until: Some(Instant::now() + INTRODUCE),
            output: output.clone(),
            fixed: None,
        });
        // A new pin is meant to be seen, and only the new one: see introduce.
        self.introduce();
        self.announce(PIN_GLYPH, "PINNED", &label);
    }

    /// Pin a piece of one window, on `output`.
    pub fn pin_region(&self, region: scene::Region, output: Option<String>) {
        let Some(id) = region.window.id.clone() else {
            return;
        };
        let output = self.placed(output);
        let key = format!("window:{id}");
        if self.is_pinned(&key) {
            self.unpin(&key);
        }
        let Some(app) = self.inner.borrow().app.clone() else {
            return;
        };
        let monitor = output.as_deref().and_then(layer::monitor_by_connector);
        let label = region_label(&region.window.app, &region.workspace);
        let at = placement(self.inner.borrow().setting.corner);
        let parts = build_window(&app, monitor.as_ref(), &label, &at);
        self.wire(&parts, &key);
        self.inner.borrow_mut().pins.push(Pin {
            key,
            workspace: region.workspace.clone(),
            label: label.clone(),
            region: Some(RegionPin {
                id,
                con_id: region.window.con_id,
                crop: region.frac,
            }),
            surface: parts.surface,
            view: parts.view,
            introduce_until: Some(Instant::now() + INTRODUCE),
            output,
            fixed: None,
        });
        self.introduce();
        self.announce(PIN_GLYPH, "PINNED", &label);
    }

    /// After a pin is added: restack, publish, draw, and look again once the
    /// introduction is over.
    ///
    /// The tucked pins stay tucked. Pinning used to untuck them all, and
    /// pinning the workspace you are on then left exactly the wrong thing on
    /// screen: the new pin hides once its introduction ends, because its
    /// workspace is the one in front of you, while the others, brought back,
    /// stay. You pinned b and were left looking at a pin of something else.
    /// The new pin shows through its introduction whether the rest are
    /// tucked or not (see `refresh`).
    fn introduce(&self) {
        self.stack();
        self.publish();
        self.refresh();
        // The introduction ends by itself: look again once it has.
        let this = self.clone();
        glib::timeout_add_local_once(INTRODUCE + Duration::from_millis(50), move || {
            this.refresh();
        });
    }

    /// Unpin by key: a workspace's name, or a region pin's `window:<id>`.
    pub fn unpin(&self, key: &str) {
        let pin = {
            let mut inner = self.inner.borrow_mut();
            let Some(i) = inner.pins.iter().position(|p| p.key == key) else {
                return;
            };
            inner.pins.remove(i)
        };
        self.stack();
        self.publish();
        self.announce(UNPIN_GLYPH, "UNPINNED", &pin.label);
        // Slide out, then go. The pin lives in the hook until the exit is
        // over; a pin already hidden goes at once.
        if pin.surface.is_shown() {
            let surface = pin.surface.clone();
            let slot = RefCell::new(Some(pin));
            surface.connect_hidden(move || drop(slot.borrow_mut().take()));
            surface.hide();
        }
    }

    /// Go to what a pin shows: its workspace, or the window a region pin
    /// follows (focusing it switches to its workspace).
    fn go_pin(&self, key: &str) {
        let target = self
            .inner
            .borrow()
            .pins
            .iter()
            .find(|p| p.key == key)
            .map(|p| (p.workspace.clone(), p.region.as_ref().map(|r| r.con_id)));
        match target {
            Some((_, Some(con_id))) => {
                swaypplet_base_core::sway::ipc::run_command(&format!("[con_id={con_id}] focus"));
            }
            Some((workspace, None)) => self.go(&workspace),
            None => {}
        }
    }

    /// A click on the picture goes there; right or middle click, or the ×,
    /// unpins.
    fn wire(&self, parts: &Parts, workspace: &str) {
        let shift = parts
            .view
            .action(MOVE_GLYPH, "Move this pin to a place of its own");
        let close = parts.view.action("\u{00d7}", "Unpin");
        let workspace = workspace.to_string();
        let click = gtk4::GestureClick::new();
        click.set_button(0);
        {
            let this = self.clone();
            let workspace = workspace.clone();
            click.connect_released(move |g, _, _, _| match g.current_button() {
                gdk::BUTTON_PRIMARY => this.go_pin(&workspace),
                gdk::BUTTON_SECONDARY | gdk::BUTTON_MIDDLE => this.unpin(&workspace),
                _ => {}
            });
        }
        parts.view.picture().add_controller(click);
        {
            let this = self.clone();
            let workspace = workspace.clone();
            shift.connect_clicked(move |_| this.move_pin(&workspace));
        }
        {
            let this = self.clone();
            let workspace = workspace.clone();
            close.connect_clicked(move |_| this.unpin(&workspace));
        }
    }

    /// Whether the pin `key` was put somewhere by hand.
    pub fn is_fixed(&self, key: &str) -> bool {
        self.inner
            .borrow()
            .pins
            .iter()
            .any(|p| p.key == key && p.fixed.is_some())
    }

    /// Open the sheet that moves pin `key` (`spot.rs`), and fix it where
    /// the click lands, or let it follow focus again.
    pub fn move_pin(&self, key: &str) {
        let (app, label, size, fixed) = {
            let inner = self.inner.borrow();
            let Some(app) = inner.app.clone() else { return };
            let Some(pin) = inner.pins.iter().find(|p| p.key == key) else {
                return;
            };
            (
                app,
                pin.label.clone(),
                card_size(pin, inner.setting.size.picture()),
                pin.fixed.is_some(),
            )
        };
        let this = self.clone();
        let key = key.to_string();
        spot::choose(&app, &label, size, fixed, move |choice| match choice {
            spot::Choice::Here(spot) => this.set_fixed(&key, Some(spot)),
            spot::Choice::Follow => this.set_fixed(&key, None),
            spot::Choice::Cancel => {}
        });
    }

    /// Let pin `key` follow focus again.
    pub fn follow_focus(&self, key: &str) {
        self.set_fixed(key, None);
    }

    /// Fix pin `key` at `spot`, or with `None` let it follow focus; rebuild
    /// its surface where that puts it.
    fn set_fixed(&self, key: &str, spot: Option<Spot>) {
        let Some(i) = self.inner.borrow().pins.iter().position(|p| p.key == key) else {
            return;
        };
        let output = match &spot {
            Some(spot) => Some(spot.output.clone()),
            None => {
                let sway = self.inner.borrow().sway.clone();
                self.placed(swaypplet_base_core::sway::ipc::focused_output_from(
                    sway.as_deref(),
                ))
            }
        };
        self.inner.borrow_mut().pins[i].fixed = spot;
        self.rebuild(i, output);
        self.stack();
        notify();
        self.refresh();
    }

    /// Move every pin to `output`, the one with focus: rebuild its surface
    /// there, and let the next update draw its picture on it.
    fn follow(&self, output: Option<&str>) {
        let output = self.placed(output.map(str::to_string));
        let Some(output) = output.as_deref() else {
            return;
        };
        let connected = layer::connectors();
        let moving: Vec<(usize, String)> = self
            .inner
            .borrow()
            .pins
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let target = home(p.fixed.as_ref(), &connected).unwrap_or(output);
                (p.output.as_deref() != Some(target)).then(|| (i, target.to_string()))
            })
            .collect();
        if moving.is_empty() {
            return;
        }
        for (i, target) in moving {
            self.rebuild(i, Some(target));
        }
        self.stack();
    }

    /// Build pin `i` a new surface on `output`, in the corner and at the
    /// size the setting says, and let the next update draw its picture on
    /// it. How a pin moves to another screen, and how it takes a new size
    /// or corner where it is. The caller restacks.
    fn rebuild(&self, i: usize, output: Option<String>) {
        let Some(app) = self.inner.borrow().app.clone() else {
            return;
        };
        let (key, label, at) = {
            let inner = self.inner.borrow();
            (
                inner.pins[i].key.clone(),
                inner.pins[i].label.clone(),
                placement_for(inner.setting.corner, inner.pins[i].fixed.as_ref()),
            )
        };
        let monitor = output.as_deref().and_then(layer::monitor_by_connector);
        let parts = build_window(&app, monitor.as_ref(), &label, &at);
        self.wire(&parts, &key);
        let mut inner = self.inner.borrow_mut();
        let pin = &mut inner.pins[i];
        // The old surface goes as the new one comes, its capture first.
        pin.view.stop();
        pin.surface = parts.surface;
        pin.view = parts.view;
        pin.output = output;
    }

    /// Stack the pins away from their corner, oldest nearest it. A fixed
    /// pin keeps its own place and takes no room in the stack.
    fn stack(&self) {
        let inner = self.inner.borrow();
        let at = placement(inner.setting.corner);
        let step = pin_step(inner.setting.size.picture().1);
        let mut n = 0;
        for pin in &inner.pins {
            if let Some(spot) = &pin.fixed {
                let own = placement_for(inner.setting.corner, Some(spot));
                pin.surface.window().set_margin(own.stack, own.margin);
                continue;
            }
            pin.surface
                .window()
                .set_margin(at.stack, at.margin + n * step);
            n += 1;
        }
    }

    /// Read the tree once, and bring every pin up to date with it.
    fn refresh(&self) {
        if self.inner.borrow().pins.is_empty() {
            return;
        }
        let (on_screen, focused_output): (Vec<String>, Option<String>) =
            match &self.inner.borrow().sway {
                Some(sway) => {
                    let snap = sway.snapshot();
                    (
                        snap.workspaces
                            .iter()
                            .filter(|w| w.visible)
                            .map(|w| w.name.clone())
                            .collect(),
                        snap.workspaces
                            .iter()
                            .find(|w| w.focused)
                            .map(|w| w.output.clone()),
                    )
                }
                None => (Vec::new(), None),
            };
        let on_screen = with_arrival(
            on_screen,
            &mut self.inner.borrow_mut().arriving,
            Instant::now(),
        );
        self.follow(focused_output.as_deref());
        let wanted: Vec<(String, Option<String>)> = self
            .inner
            .borrow()
            .pins
            .iter()
            .map(|p| (p.key.clone(), p.region.as_ref().map(|r| r.id.clone())))
            .collect();
        let this = self.clone();
        let read = self.inner.borrow_mut().reads.ask();
        swaypplet_base_core::spawn::spawn_work(
            move || {
                let tree = swaypplet_base_core::sway::ipc::connect()
                    .ok()?
                    .get_tree()
                    .ok()?;
                Some(
                    wanted
                        .into_iter()
                        .map(|(key, window)| {
                            let found = match window {
                                None => scene::scene(&tree, &key).map(Found::Workspace),
                                Some(id) => scene::find_window(&tree, &id)
                                    .map(|(w, ws)| Found::Window(w, ws)),
                            };
                            (key, found)
                        })
                        .collect::<Vec<_>>(),
                )
            },
            move |found| {
                let Some(found) = found else { return };
                let mut inner = this.inner.borrow_mut();
                if !inner.reads.land(read) {
                    return;
                }
                let tucked = inner.tucked;
                let held = inner.held;
                // A workspace or a window that is gone takes its pin with it.
                let before = inner.pins.len();
                inner
                    .pins
                    .retain(|p| found.iter().any(|(k, f)| *k == p.key && f.is_some()));
                let gone = inner.pins.len() != before;
                let now = Instant::now();
                for pin in &mut inner.pins {
                    let Some(f) = found
                        .iter()
                        .find(|(k, _)| *k == pin.key)
                        .and_then(|(_, f)| f.clone())
                    else {
                        continue;
                    };
                    if let Found::Window(_, ws) = &f {
                        pin.workspace = ws.clone();
                    }
                    let introducing = pin.introduce_until.is_some_and(|t| now < t);
                    if !introducing {
                        pin.introduce_until = None;
                    }
                    let show =
                        !held && (introducing || (!tucked && !on_screen.contains(&pin.workspace)));
                    match f {
                        Found::Workspace(scene) => update(pin, Some(scene), show),
                        Found::Window(window, _) => update_region(pin, &window, show),
                    }
                }
                drop(inner);
                this.stack();
                if gone {
                    this.publish();
                }
            },
        );
    }
}

/// The workspaces on screen, `visible` plus one the switcher is switching
/// to, while it is still on its way: until `visible` has it, or its time is
/// up, after which it is forgotten.
fn with_arrival(
    mut visible: Vec<String>,
    arriving: &mut Option<(String, Instant)>,
    now: Instant,
) -> Vec<String> {
    if let Some((name, until)) = arriving.as_ref() {
        if visible.contains(name) || now >= *until {
            *arriving = None;
        } else {
            visible.push(name.clone());
        }
    }
    visible
}

/// Tree reads in the order they were asked for.
#[derive(Default)]
struct Reads {
    asked: u64,
    applied: u64,
}

impl Reads {
    /// A new read's number.
    fn ask(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    /// Whether read `n`, just landed, is newer than every one applied; if
    /// so it counts as applied.
    fn land(&mut self, n: u64) -> bool {
        if n <= self.applied {
            return false;
        }
        self.applied = n;
        true
    }
}

/// The screen a fixed pin stays on, while it is connected.
fn home<'a>(fixed: Option<&'a Spot>, connected: &[String]) -> Option<&'a str> {
    fixed
        .map(|s| s.output.as_str())
        .filter(|o| connected.iter().any(|c| c == o))
}

/// The pin's card size, for the move sheet's outline: as drawn when it is
/// on screen, else what the picture box makes it.
fn card_size(pin: &Pin, picture: (i32, i32)) -> (i32, i32) {
    let card = pin.surface.card();
    let (w, h) = (card.width(), card.height());
    if w > 0 && h > 0 {
        return (w, h);
    }
    (
        picture.0 + 2 * swaypplet_tokens::space(3),
        pin_step(picture.1) - GAP,
    )
}

/// What a refresh found for a pin.
#[derive(Clone)]
enum Found {
    Workspace(Scene),
    Window(scene::Window, String),
}

/// Hide a pin whose workspace is on a screen.
fn hide(pin: &mut Pin) {
    pin.view.stop();
    // Only a pin that is shown has anything to hide. A surface `follow` has
    // just rebuilt on another output was never shown, so it was never
    // realized, and Reveal's exit path on it reached for a GDK surface that
    // did not exist: the process went down, and every pin with it. That was
    // "switching to a pinned workspace unpins it", whenever the switch also
    // moved focus to the other screen.
    if pin.surface.is_shown() {
        pin.surface.hide();
    }
}

/// Show or hide a region pin; its view rebuilds when the window resized.
fn update_region(pin: &mut Pin, window: &scene::Window, show: bool) {
    if !show {
        hide(pin);
        return;
    }
    let Some(region) = pin.region.as_ref() else {
        return;
    };
    pin.view
        .show_region(&region.id, region.crop, (window.w, window.h), view::fps());
    if !pin.surface.is_shown() {
        pin.surface.show();
    }
}

/// Show or hide a pin; its view rebuilds when the scene changed.
fn update(pin: &mut Pin, scene: Option<Scene>, show: bool) {
    if !show {
        hide(pin);
        return;
    }
    pin.view.show_scene(scene, view::fps());
    if !pin.surface.is_shown() {
        pin.surface.show();
    }
}

/// A region pin's label: the app, and where its window is.
fn region_label(app: &str, workspace: &str) -> String {
    format!(
        "{app} \u{00b7} {}",
        swaypplet_base_core::sway::workspace::label_for_name(workspace)
    )
}

struct Parts {
    surface: Surface,
    view: View,
}

fn build_window(
    app: &gtk4::Application,
    monitor: Option<&gdk::Monitor>,
    label: &str,
    at: &Placement,
) -> Parts {
    let builder = Surface::builder(app, Namespace::Pin)
        .monitor(monitor)
        // Top, not Overlay: a fullscreen window covers a pin, the way it
        // covers the bar.
        .layer(gtk4_layer_shell::Layer::Top)
        .anchor(&[at.stack, at.side])
        // No side margin on the surface: it reaches the screen's edge, and
        // the gap to the card is the card's own (below). The entrance slides
        // the card toward that edge and back, and a card moving inside its
        // surface is what the compositor's glass follows (the pin
        // namespace's glass entry masks it to the card's pixels, as the
        // notifications' does); a surface that ended at the card clipped it
        // instead, and its glass stood still.
        .margin(at.stack, at.margin)
        .margin(at.side, at.side_margin)
        .card(swaypplet_ui::ui::Card::Floating)
        // Slides in from the side's edge and fades up, and leaves the same
        // way (anim::Reveal, the shell's one entrance).
        .slide(gtk4::Orientation::Horizontal, at.slide);
    let surface = if at.over_bar {
        builder.over_exclusive_zones()
    } else {
        builder
    }
    .build();
    let frame = surface.card();
    frame.add_css_class("jump-pin");
    if let Some(slide) = surface.slide() {
        if at.side == Edge::Left {
            slide.set_margin_start(MARGIN_SIDE);
        } else {
            slide.set_margin_end(MARGIN_SIDE);
        }
    }

    let mut view = View::new(label, "click to go \u{00b7} right-click to unpin");
    // The output's own scale, fractional when it is: the surface does not
    // exist yet to ask.
    view.set_scale(monitor.map_or(1.0, |m| m.scale()));
    frame.append(view.widget());
    surface.set_content(view.widget());

    Parts { surface, view }
}

#[cfg(test)]
mod tests {
    use super::{MARGIN_BOTTOM, MARGIN_TOP, Reads, SLIDE_PX, pin_step, placement, with_arrival};
    use gtk4_layer_shell::Edge;
    use std::time::{Duration, Instant};
    use swaypplet_model::store::{Corner, PinSize};

    #[test]
    fn pins_stand_in_their_corner_and_slide_in_from_its_side() {
        for corner in Corner::ALL {
            let at = placement(corner);
            // The bottom corners keep the bar's margin; the top ones only
            // the edge's.
            if corner.is_bottom() {
                assert!(at.stack == Edge::Bottom && at.margin == MARGIN_BOTTOM);
            } else {
                assert!(at.stack == Edge::Top && at.margin == MARGIN_TOP);
            }
            // In from the side they stand against: a left corner's slide is
            // negative, which `SlideBin` and sway's motion both read as left.
            if corner.is_left() {
                assert!(at.side == Edge::Left && at.slide == -SLIDE_PX);
            } else {
                assert!(at.side == Edge::Right && at.slide == SLIDE_PX);
            }
        }
    }

    #[test]
    fn a_fixed_pin_stands_at_its_spot_whatever_the_setting_says() {
        let spot = super::Spot {
            output: "DP-1".into(),
            corner: Corner::BottomLeft,
            x: 80,
            y: 60,
        };
        for corner in Corner::ALL {
            let at = super::placement_for(corner, Some(&spot));
            assert!(at.stack == Edge::Bottom && at.margin == 60);
            assert!(at.side == Edge::Left && at.slide == -SLIDE_PX);
            // The card keeps its own side gap inside the surface.
            assert_eq!(at.side_margin + super::MARGIN_SIDE, 80);
            assert!(at.over_bar);
            // Not fixed: the setting's corner, from the bar's edge as before.
            let free = super::placement_for(corner, None);
            assert!(free.side_margin == 0 && !free.over_bar);
        }
    }

    #[test]
    fn the_stack_step_grows_with_the_picture() {
        let steps: Vec<i32> = PinSize::ALL
            .iter()
            .map(|s| pin_step(s.picture().1))
            .collect();
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
        // Medium is the step pins always had: 250 + footer + padding + gap.
        assert_eq!(
            pin_step(PinSize::Medium.picture().1),
            250 + 32 + 16 + super::GAP
        );
    }

    #[test]
    fn a_workspace_on_its_way_counts_as_on_screen_until_it_lands() {
        let now = Instant::now();
        let later = now + Duration::from_millis(1000);
        let mut arriving = Some(("7".to_string(), later));
        // Switch not landed yet: 7 counts as shown, so its pin stays hidden.
        let shown = with_arrival(vec!["1".into()], &mut arriving, now);
        assert_eq!(shown, ["1", "7"]);
        assert!(arriving.is_some());
        // Landed: sway reports it, and the expectation is spent.
        let shown = with_arrival(vec!["7".into()], &mut arriving, now);
        assert_eq!(shown, ["7"]);
        assert!(arriving.is_none());
        // Never landed: forgotten once its time is up.
        let mut arriving = Some(("7".to_string(), later));
        let shown = with_arrival(vec!["1".into()], &mut arriving, later);
        assert_eq!(shown, ["1"]);
        assert!(arriving.is_none());
    }

    #[test]
    fn a_read_that_lands_after_a_newer_one_is_dropped() {
        let mut reads = Reads::default();
        let (a, b, c) = (reads.ask(), reads.ask(), reads.ask());
        assert!(reads.land(b));
        assert!(!reads.land(a), "older than one applied");
        assert!(reads.land(c));
        assert!(!reads.land(c), "applied once");
    }
}
