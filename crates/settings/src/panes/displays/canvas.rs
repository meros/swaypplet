//! The arrangement canvas: one tile per enabled output, each a live picture
//! of what that screen shows, laid out as the outputs stand.
//!
//! # The pictures
//!
//! Each tile is a toggle button (selection, focus and the arrow keys stay
//! GTK's) holding a [`LivePicture`] fed by `jump::feed`, the capture the
//! pins and the bar's peek share, of the whole output (`live::output_id`).
//! The frames are cut on the GPU to the tile's size, every one the screen
//! shows. The screen this page is on has these pictures in it, so a frame
//! there is damage that asks for the next; it ends once a frame looks as
//! the last did (`gpu::Drawn::Same`), a few in. They come only while the canvas is on screen: from [`SETTLE`] after it maps
//! (a tab flicked past starts no capture) until it unmaps. An
//! output not on yet (switched on in the draft, not applied) has nothing to
//! show and keeps the plain ground with its name.
//!
//! # The drag
//!
//! One `GestureDrag` on the canvas, not one per tile. A gesture on the tile
//! measured the pointer in the tile's own coordinates while the tile moved
//! under it, so each update fed the last move back into the next: the tile
//! swam, and with two or more outputs it flicked between the sides it could
//! land on. The canvas never moves, so its offsets are the hand's.
//!
//! While dragged, the tile follows the pointer freely and stays on top; a
//! drop outline shows where it will land (`arrange::settle`, against the
//! nearest edge). On release it glides into that place, and every other
//! tile glides to where the refitted layout puts it. Arrow keys and size
//! changes glide too.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;
use posture_jump::jump::card::{Corners, Live, LivePicture};
use posture_jump::jump::{feed, live};
use posture_ui::anim;
use posture_ui::ui::screen_tile;

use crate::panes::displays::arrange::{self, Draft, Fit, Rect};
use crate::panes::displays::{Pane, SNAP};

/// How long the canvas is on screen before its pictures are captured: a
/// tab passed on the way to another starts and stops no capture.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(300);
/// Capture sizes are rounded up to this many device pixels, so a canvas
/// resized by a few pixels keeps its stream.
const QUANTUM: u32 = 64;

/// A drag in progress: the output, where it was, and the canvas fit frozen
/// at its start (refitting under the pointer would make it swim).
#[derive(Clone, Copy)]
pub(crate) struct Drag {
    index: usize,
    /// Where the press was, on the canvas.
    press: (f64, f64),
    /// Where on the tile it was, as fractions of its size: the tile stays
    /// held there when the canvas zooms out under it.
    grab: (f64, f64),
    /// The tile's canvas position now, following the pointer.
    at: (f64, f64),
    fit: Fit,
    moved: bool,
}

/// One output on the canvas.
struct Tile {
    index: usize,
    button: gtk4::ToggleButton,
    picture: LivePicture,
}

/// Where each tile stood when a glide began, by draft index.
type Boxes = HashMap<usize, (f64, f64, f64, f64)>;

pub(crate) struct Canvas {
    /// The canvas, and the drag's coordinate space.
    pub(crate) overlay: gtk4::Overlay,
    /// Sizes the canvas; draws nothing.
    pub(crate) area: gtk4::DrawingArea,
    fixed: gtk4::Fixed,
    /// The outline of where a dragged tile lands.
    drop: gtk4::Box,
    tiles: RefCell<Vec<Tile>>,
    pub(crate) drag: Cell<Option<Drag>>,
    /// The pictures' registry, new with every rebuild.
    live: RefCell<Rc<RefCell<Live>>>,
    /// The capture feeding them, and what it captures.
    feed: RefCell<Option<(String, feed::Feed)>>,
    /// A glide in progress: where the tiles started and how far along.
    glide: RefCell<Option<(Boxes, anim::Frames)>>,
    progress: Cell<f64>,
    /// On screen for [`SETTLE`]: the pictures may be captured.
    awake: Cell<bool>,
    wake: posture_base_core::spawn::Timeout,
}

impl Canvas {
    pub(crate) fn new() -> Canvas {
        let area = gtk4::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        let fixed = gtk4::Fixed::new();
        let drop = screen_tile::drop_slot();
        drop.set_visible(false);
        fixed.put(&drop, 0.0, 0.0);
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&area));
        overlay.add_overlay(&fixed);
        overlay.set_vexpand(true);
        // A tile carried to the edge, or its outline, never draws over the
        // rows below.
        overlay.set_overflow(gtk4::Overflow::Hidden);
        Canvas {
            overlay,
            area,
            fixed,
            drop,
            tiles: RefCell::default(),
            drag: Cell::new(None),
            live: RefCell::new(Rc::default()),
            feed: RefCell::default(),
            glide: RefCell::default(),
            progress: Cell::new(1.0),
            awake: Cell::new(false),
            wake: posture_base_core::spawn::Timeout::new(),
        }
    }

    pub(crate) fn has_focus(&self) -> bool {
        self.tiles.borrow().iter().any(|t| t.button.has_focus())
    }

    pub(crate) fn clear(&self) {
        self.stop_glide();
        for t in self.tiles.borrow_mut().drain(..) {
            self.fixed.remove(&t.button);
        }
        *self.live.borrow_mut() = Rc::default();
        // Kept until the new pictures subscribe, so a stream both share
        // runs on instead of starting over.
        if let Some((key, _)) = &mut *self.feed.borrow_mut() {
            key.clear();
        }
    }

    /// Stop the capture: the canvas is off screen.
    pub(crate) fn sleep(&self) {
        self.wake.cancel();
        self.awake.set(false);
        self.feed.borrow_mut().take();
        self.drag.set(None);
        self.drop.set_visible(false);
    }

    pub(crate) fn mark(&self, i: usize) {
        for t in self.tiles.borrow().iter() {
            if t.index == i {
                t.button.set_active(true);
            }
        }
    }

    pub(crate) fn focus(&self, i: usize) {
        if let Some(t) = self.tiles.borrow().iter().find(|t| t.index == i) {
            t.button.grab_focus();
        }
    }

    /// The topmost tile under canvas point `(x, y)`.
    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        let tiles = self.tiles.borrow();
        let mut child = self.fixed.last_child();
        while let Some(w) = child {
            if let Some(t) = tiles
                .iter()
                .find(|t| t.button.upcast_ref::<gtk4::Widget>() == &w)
            {
                let (tx, ty) = self.fixed.child_position(&w);
                if x >= tx
                    && y >= ty
                    && x < tx + f64::from(w.width())
                    && y < ty + f64::from(w.height())
                {
                    return Some(t.index);
                }
            }
            child = w.prev_sibling();
        }
        None
    }

    fn stop_glide(&self) {
        if let Some((_, frames)) = self.glide.borrow_mut().take() {
            frames.cancel();
        }
        self.progress.set(1.0);
    }

    /// Every tile's box on the canvas now.
    fn boxes(&self) -> Boxes {
        self.tiles
            .borrow()
            .iter()
            .map(|t| {
                let (x, y) = self.fixed.child_position(&t.button);
                let (w, h) = t.button.size_request();
                (t.index, (x, y, f64::from(w), f64::from(h)))
            })
            .collect()
    }
}

impl Pane {
    /// The canvas is on screen: capture its pictures once it has stayed
    /// there [`SETTLE`].
    pub(crate) fn wake_canvas(self: &Rc<Pane>) {
        let q = Rc::downgrade(self);
        self.canvas.wake.arm(SETTLE, move || {
            if let Some(p) = q.upgrade() {
                p.canvas.awake.set(true);
                p.relayout();
            }
        });
    }

    /// Build the tiles again: the outputs, or which of them are on, changed.
    pub(crate) fn build_tiles(self: &Rc<Pane>, drafts: &[Draft]) {
        let c = &self.canvas;
        c.clear();
        let on_screen: Vec<String> = self
            .heads
            .borrow()
            .iter()
            .filter(|h| h.enabled)
            .map(|h| h.name.clone())
            .collect();
        let mut first: Option<gtk4::ToggleButton> = None;
        for (i, d) in drafts.iter().enumerate() {
            if !d.enabled {
                continue;
            }
            let (button, picture) = self.tile(i, d);
            match &first {
                Some(f) => button.set_group(Some(f)),
                None => first = Some(button.clone()),
            }
            if on_screen.contains(&d.name) {
                c.live
                    .borrow()
                    .borrow_mut()
                    .add(live::output_id(&d.name), picture.clone());
            }
            c.fixed.put(&button, 0.0, 0.0);
            c.tiles.borrow_mut().push(Tile {
                index: i,
                button,
                picture,
            });
        }
    }

    /// One output: its picture, its name on a plate at the foot.
    fn tile(self: &Rc<Pane>, i: usize, d: &Draft) -> (gtk4::ToggleButton, LivePicture) {
        let picture = LivePicture::new();
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        picture.set_can_target(false);
        let r = (Corners::Tile.px() - 2.0).max(0.0);
        picture.set_corners([r; 4]);

        // The connector too, when the name is not already it.
        let shown = d.shown_name();
        let plate = screen_tile::plate(&shown, (shown != d.name).then_some(d.name.as_str()));

        let stack = gtk4::Overlay::new();
        stack.set_child(Some(&picture));
        stack.add_overlay(&plate);
        stack.set_overflow(gtk4::Overflow::Hidden);

        let button = screen_tile::new(&stack);
        let tip = if d.shown_name() == d.name {
            d.name.clone()
        } else {
            format!("{} · {}", d.shown_name(), d.name)
        };
        button.set_tooltip_text(Some(&tip));
        {
            let q = self.clone();
            button.connect_toggled(move |t| {
                if t.is_active() {
                    q.select(i);
                }
            });
        }
        let keys = gtk4::EventControllerKey::new();
        {
            let q = self.clone();
            keys.connect_key_pressed(move |_, key, _, mods| {
                use gtk4::gdk::Key;
                let dir = match key {
                    Key::Left => (-1, 0),
                    Key::Right => (1, 0),
                    Key::Up => (0, -1),
                    Key::Down => (0, 1),
                    _ => return glib::Propagation::Proceed,
                };
                let step = if mods.contains(gtk4::gdk::ModifierType::SHIFT_MASK) {
                    crate::panes::displays::STEP * 10
                } else {
                    crate::panes::displays::STEP
                };
                q.nudge(i, dir, step);
                glib::Propagation::Stop
            });
        }
        button.add_controller(keys);
        (button, picture)
    }

    /// The drag, on the canvas (the module comment says why not the tile).
    pub(crate) fn connect_canvas(self: &Rc<Pane>) {
        let drag = gtk4::GestureDrag::new();
        drag.set_propagation_phase(gtk4::PropagationPhase::Capture);
        {
            let q = self.clone();
            drag.connect_drag_begin(move |g, x, y| {
                if !q.drag_begin(x, y) {
                    // Not on a tile: the gesture is not ours, and a click
                    // on the ground goes where it goes.
                    g.set_state(gtk4::EventSequenceState::Denied);
                }
            });
        }
        {
            let q = self.clone();
            drag.connect_drag_update(move |g, dx, dy| {
                if q.drag_update(dx, dy) {
                    g.set_state(gtk4::EventSequenceState::Claimed);
                }
            });
        }
        {
            let q = self.clone();
            drag.connect_drag_end(move |_, _, _| q.drag_end());
        }
        self.canvas.overlay.add_controller(drag);
        {
            let q = self.clone();
            self.canvas.area.connect_resize(move |_, _, _| q.relayout());
        }
    }

    /// A press at canvas point `(x, y)`: whether it is on a tile that may
    /// be dragged.
    pub(crate) fn drag_begin(&self, x: f64, y: f64) -> bool {
        let c = &self.canvas;
        let (Some(i), Some(fit)) = (c.hit(x, y), self.fit()) else {
            return false;
        };
        if !self.keep.borrow().idle() {
            return false;
        }
        c.stop_glide();
        let Some(&(tx, ty, tw, th)) = c.boxes().get(&i) else {
            return false;
        };
        c.drag.set(Some(Drag {
            index: i,
            press: (x, y),
            grab: ((x - tx) / tw.max(1.0), (y - ty) / th.max(1.0)),
            at: (tx, ty),
            fit,
            moved: false,
        }));
        true
    }

    /// The hand moved `(dx, dy)` canvas pixels from the press. True the
    /// first time it is a drag rather than a click: the gesture claims it.
    pub(crate) fn drag_update(&self, dx: f64, dy: f64) -> bool {
        let c = &self.canvas;
        let Some(mut d) = c.drag.get() else {
            return false;
        };
        let mut claimed = false;
        if !d.moved {
            // A press that barely moves is a click: the button takes it
            // and selects.
            if dx.hypot(dy) < f64::from(posture_tokens::space(2)) {
                return false;
            }
            claimed = true;
            d.moved = true;
            // Room for it against every side of the others: the canvas
            // zooms out under the hand, the others gliding there.
            let from = c.boxes();
            let (rects, k) = self.rects(d.index);
            d.fit = Fit::carrying(
                &rects,
                k,
                f64::from(c.area.width()),
                f64::from(c.area.height()),
                f64::from(posture_tokens::space(4)),
            );
            c.drag.set(Some(d));
            self.rc().glide_from(from);
            self.select(d.index);
            if let Some(t) = c.tiles.borrow().iter().find(|t| t.index == d.index) {
                // On top of the others, lifted, with the grabbing hand.
                t.button.insert_before(&c.fixed, None::<&gtk4::Widget>);
                screen_tile::carry(&t.button, true);
                t.button.grab_focus();
            }
            c.drop.set_visible(true);
        }
        let (w, h) = (f64::from(c.overlay.width()), f64::from(c.overlay.height()));
        let (rects, k) = self.rects(d.index);
        // Its size in the carrying fit, held at the grab point.
        let (tw, th) = (
            f64::from(rects[k].w) * d.fit.scale,
            f64::from(rects[k].h) * d.fit.scale,
        );
        let hand = (d.press.0 + dx, d.press.1 + dy);
        // The tile stays on the canvas however far the hand goes.
        d.at = (
            (hand.0 - d.grab.0 * tw).clamp(0.0, (w - tw).max(0.0)),
            (hand.1 - d.grab.1 * th).clamp(0.0, (h - th).max(0.0)),
        );
        c.drag.set(Some(d));
        let want = d.fit.to_layout_point(d.at);
        let snap = d.fit.to_layout(f64::from(posture_tokens::space(SNAP)));
        let p = arrange::settle(&rects, k, want, snap);
        self.drafts.borrow_mut()[d.index].position = p;
        self.relayout();
        claimed
    }

    /// The hand let go: the tile glides into the place the outline showed.
    pub(crate) fn drag_end(&self) {
        let c = &self.canvas;
        let Some(d) = c.drag.get() else { return };
        if !d.moved {
            c.drag.set(None);
            return;
        }
        // Where every tile stands now, the dragged one under the hand,
        // before the layout is refitted around the drop.
        let from = c.boxes();
        c.drag.set(None);
        c.drop.set_visible(false);
        if let Some(t) = c.tiles.borrow().iter().find(|t| t.index == d.index) {
            screen_tile::carry(&t.button, false);
        }
        arrange::normalize(&mut self.drafts.borrow_mut());
        self.rc().glide_from(from);
        self.edited();
    }

    /// For the render harness: the canvas centre of draft `i`'s tile.
    pub(crate) fn tile_centre(&self, i: usize) -> Option<(f64, f64)> {
        let (x, y, w, h) = *self.canvas.boxes().get(&i)?;
        Some((x + w / 2.0, y + h / 2.0))
    }

    /// Lay the tiles out again, gliding each from where it stands now.
    pub(crate) fn relayout_glide(self: &Rc<Pane>) {
        let from = self.canvas.boxes();
        self.glide_from(from);
    }

    fn glide_from(self: &Rc<Pane>, from: Boxes) {
        let c = &self.canvas;
        c.stop_glide();
        let ms = anim::ms(posture_tokens::motion::MOVE);
        if from.is_empty() || ms <= 1.0 || !c.overlay.is_mapped() {
            self.relayout();
            return;
        }
        c.progress.set(0.0);
        let (q, r) = (self.clone(), self.clone());
        let frames = anim::Frames::start(
            ms,
            move |t| {
                q.canvas.progress.set(anim::standard(t));
                q.relayout();
            },
            move || {
                r.canvas.glide.borrow_mut().take();
                r.canvas.progress.set(1.0);
                r.relayout();
            },
        );
        match frames {
            Some(frames) => {
                *c.glide.borrow_mut() = Some((from, frames));
                self.relayout();
            }
            None => {
                c.progress.set(1.0);
                self.relayout();
            }
        }
    }

    /// How the layout fits the canvas now: frozen during a drag.
    pub(crate) fn fit(&self) -> Option<Fit> {
        let c = &self.canvas;
        if let Some(d) = c.drag.get() {
            return Some(d.fit);
        }
        let (w, h) = (c.area.width(), c.area.height());
        if w <= 0 || h <= 0 {
            return None;
        }
        let rects: Vec<Rect> = self
            .drafts
            .borrow()
            .iter()
            .filter(|d| d.enabled)
            .map(Draft::rect)
            .collect();
        Some(Fit::new(
            &rects,
            f64::from(w),
            f64::from(h),
            f64::from(posture_tokens::space(4)),
        ))
    }

    /// Put every tile where its output is, at its size; the dragged one
    /// under the hand with the drop outline where it lands; a gliding one
    /// on its way there. Then ask the capture for the sizes drawn.
    pub(crate) fn relayout(&self) {
        let Some(fit) = self.fit() else { return };
        let c = &self.canvas;
        // Each tile stands a little inside its rectangle, so two outputs
        // that touch read as two.
        let inset = f64::from(posture_tokens::space(1));
        let place = |r: Rect| {
            let (x, y) = fit.to_canvas((r.x, r.y));
            (
                (x + inset).round(),
                (y + inset).round(),
                (f64::from(r.w) * fit.scale - 2.0 * inset).round().max(1.0),
                (f64::from(r.h) * fit.scale - 2.0 * inset).round().max(1.0),
            )
        };
        let drafts = self.drafts.borrow();
        let drag = c.drag.get().filter(|d| d.moved);
        let glide = c.glide.borrow();
        let t = c.progress.get();
        for tile in c.tiles.borrow().iter() {
            let Some(d) = drafts.get(tile.index) else {
                continue;
            };
            let (mut x, mut y, mut w, mut h) = place(d.rect());
            if let Some(dg) = drag.filter(|dg| dg.index == tile.index) {
                // Under the hand; the outline where it lands.
                c.drop.set_size_request(w as i32, h as i32);
                c.fixed.move_(&c.drop, x, y);
                (x, y) = dg.at;
            } else if let Some((from, _)) = &*glide
                && let Some(&(fx, fy, fw, fh)) = from.get(&tile.index)
            {
                let lerp = |a: f64, b: f64| (a + (b - a) * t).round();
                (x, y, w, h) = (lerp(fx, x), lerp(fy, y), lerp(fw, w), lerp(fh, h));
            }
            tile.button.set_size_request(w as i32, h as i32);
            c.fixed.move_(&tile.button, x, y);
        }
        drop(glide);
        drop(drafts);
        self.feed_pictures();
    }

    /// Subscribe the pictures to their capture at the size they are drawn,
    /// when that changed. Off screen, nothing is captured.
    fn feed_pictures(&self) {
        let c = &self.canvas;
        if !c.awake.get() || !c.overlay.is_mapped() {
            return;
        }
        let live = c.live.borrow().clone();
        let scale = live.borrow().device_scale().max(1.0);
        let quantum = |v: i32| {
            let px = (f64::from(v.max(1)) * scale).ceil() as u32;
            px.div_ceil(QUANTUM) * QUANTUM
        };
        let mut wants: Vec<live::Want> = Vec::new();
        for tile in c.tiles.borrow().iter() {
            let Some(id) = live.borrow().window_ids().into_iter().find(|id| {
                self.drafts
                    .borrow()
                    .get(tile.index)
                    .is_some_and(|d| *id == live::output_id(&d.name))
            }) else {
                continue;
            };
            let (w, h) = tile.button.size_request();
            wants.push(live::Want {
                id,
                crop: None,
                size: (quantum(w), quantum(h)),
            });
        }
        wants.sort_by(|a, b| a.id.cmp(&b.id));
        let key = format!("{wants:?}");
        if c.feed.borrow().as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        // The new subscription joins before the old one leaves, so a
        // stream they share keeps running.
        let fed = feed::subscribe(wants, &live).map(|f| (key, f));
        let old = std::mem::replace(&mut *c.feed.borrow_mut(), fed);
        drop(old);
        for tile in c.tiles.borrow().iter() {
            tile.picture.queue_draw();
        }
    }
}
