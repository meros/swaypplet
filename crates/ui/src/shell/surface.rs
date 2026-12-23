//! One swaypplet surface: a layer-shell window, its root, its card and the
//! transition that shows and hides them, built and torn down in one place.
//!
//! Every glass surface is the same object: a transparent root on a layer
//! surface (`ui::surface` on the window's child, never the window), a card on
//! it (`ui::card`) that the compositor frosts, and an [`anim::Reveal`] that
//! fades the two in and out as a material. The builder names the parts that
//! differ (where the surface sits, whether it takes the keyboard, which card,
//! whether the card slides as it fades) and the rest is decided here:
//!
//! ```ignore
//! let surface = Surface::builder(app, Namespace::Osd)
//!     .monitor(Some(&monitor))
//!     .anchor(&[Edge::Bottom])
//!     .margin(Edge::Bottom, 72)
//!     .card(ui::Card::Thin)
//!     .build();
//! surface.card().append(&content);
//! surface.set_content(&content);
//! surface.show();
//! ```
//!
//! Teardown is the other half, and the reason this is a type rather than a
//! helper. The window is the application's from the moment it is built
//! (`.application(app)`), and a `GtkApplication` holds that reference until
//! the window is *destroyed*: hiding only unmaps, and the window keeps its
//! buffers (the notification stack once walked the process into its fd limit
//! that way, four dmabufs and eight syncobjs per stranded card). Destroying
//! has an order, too: the compositor alpha handle is bound to the window's
//! `wl_surface` and must go first, or every request on it, its destructor
//! included, is a fatal protocol error (`crate::alpha`); and a window that
//! was never shown has to be realized before GTK will destroy it without a
//! NULL dereference ([`layer::destroy_window`]). Dropping the last handle to
//! a [`Surface`] does all three, once, in that order.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use swaypplet_base_core::spawn::Timeout;

use super::layer::{self, LayerShellConfig};
use super::namespace::Namespace;
use crate::{anim, anim::SlideBin};

/// Cached integer input-region rectangles for deduplicating Wayland requests.
type InputKey = Vec<(i32, i32, i32, i32)>;

/// A layer surface and what is on it. Cloning shares it; the surface is
/// destroyed with the last handle (see the module docs).
#[derive(Clone)]
pub struct Surface {
    inner: Rc<Inner>,
}

struct Inner {
    window: gtk4::Window,
    /// The window's child, carrying `ui::surface`.
    root: gtk4::Box,
    /// The glass card, when the surface has a single outer one. Its alpha is
    /// what the compositor stencils glass against, so the [`anim::Reveal`]
    /// owns it.
    card: Option<gtk4::Box>,
    /// Additional slab widgets explicitly tracked on a multi-card surface
    /// (weak, so tracking never keeps a removed slab alive).
    cards: RefCell<Vec<glib::WeakRef<gtk4::Widget>>>,
    /// The settle the card rides as it fades, when it has one.
    slide: Option<SlideBin>,
    /// Present for single-card and multi-card glass surfaces.
    reveal: Option<anim::Reveal>,
    /// Last input-region rectangle list sent to the current `gdk::Surface`,
    /// to avoid redundant Wayland `set_input_region` requests.
    last_input: Rc<RefCell<Option<InputKey>>>,
    /// Set once [`Surface::teardown`] has run: the window is gone already.
    torn: std::cell::Cell<bool>,
    /// Counts down to [`Inner::release_buffers`] while hidden.
    rest: Timeout,
}

/// How long a surface that spans its output stays hidden before its buffers
/// go. Long enough that closing and opening again at once finds them, so
/// only an open after a pause pays for new ones.
///
/// `SWAYPPLET_REST_AFTER_MS` sets it, for the gate and the bench.
fn rest_after() -> Duration {
    static AFTER: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *AFTER.get_or_init(|| {
        std::env::var("SWAYPPLET_REST_AFTER_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .map_or(Duration::from_secs(5), Duration::from_millis)
    })
}

impl Inner {
    /// Let go of the surface's buffers once it has stayed hidden for
    /// [`rest_after`].
    ///
    /// Hiding a window only detaches its buffer. The renderer keeps its
    /// swapchain, four images the size of the output (GTK 4.24,
    /// `gdk_vulkan_context_check_swapchain`): 127 MiB on a 4K screen for a
    /// surface that shows nothing, and every one of them imported by the
    /// compositor, which locks them all at each frame it submits.
    fn rest_when_hidden(this: &Rc<Self>) {
        let weak = Rc::downgrade(this);
        this.window.connect_unmap(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            let weak = weak.clone();
            inner.rest.arm(rest_after(), move || {
                if let Some(inner) = weak.upgrade() {
                    inner.release_buffers();
                }
            });
        });
        let weak = Rc::downgrade(this);
        this.window.connect_map(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.rest.cancel();
            }
        });
    }

    /// Unrealize the hidden window, which frees its renderer and with it the
    /// swapchain, and realize it again: the next show then finds the
    /// `wl_surface` and the renderer made, and only the buffers missing.
    /// They come back with the first configure, at the size it names.
    fn release_buffers(&self) {
        if self.torn.get() || self.window.is_visible() || !self.window.is_realized() {
            return;
        }
        // The alpha handle goes before its `wl_surface` (module docs).
        if let Some(reveal) = &self.reveal {
            reveal.release();
        }
        gtk4::prelude::WidgetExt::unrealize(&self.window);
        gtk4::prelude::WidgetExt::realize(&self.window);
        log::debug!(target: "swaypplet::metrics", "released the buffers of a hidden surface");
    }

    fn destroy(&self) {
        // Order is load-bearing (module docs): the alpha handle and the
        // namespace's glass count go while the `wl_surface` still exists,
        // and the window follows.
        if let Some(reveal) = &self.reveal {
            reveal.release();
        }
        layer::destroy_window(&self.window);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if !self.torn.get() {
            self.destroy();
        }
    }
}

/// How a [`Surface`] owns glass cards and its [`anim::Reveal`].
enum CardMode {
    /// One outer card built on `root`, with an [`anim::Reveal`] bound to it.
    Single(crate::ui::Card),
    /// Multiple independent glass slabs adopted by the caller (`ui::card::adopt`)
    /// inside `root`, sharing one [`anim::Reveal`] bound to `root` so show/hide
    /// safely toggles compositor glass and fades the surface without an outer
    /// `.ui-card` wrapper (which would overlap every slab in `effect_shape`).
    Multi,
    /// No outer card and no [`anim::Reveal`]: maps and unmaps outright.
    None,
}

/// What wraps a surface's card before it is placed (`Builder::wrap`).
type Wrap<'a> = Box<dyn FnOnce(&gtk4::Widget) -> gtk4::Widget + 'a>;

/// Describes a [`Surface`]; [`Surface::builder`] starts one.
#[must_use]
pub struct Builder<'a> {
    app: &'a gtk4::Application,
    namespace: Namespace,
    monitor: Option<gdk::Monitor>,
    layer: Layer,
    anchors: Vec<(Edge, bool)>,
    margins: Vec<(Edge, i32)>,
    keyboard: KeyboardMode,
    exclusive: bool,
    ignore_exclusive_zones: bool,
    width: Option<i32>,
    height: Option<i32>,
    opaque: bool,
    resizable: Option<bool>,
    /// `None` until the caller picks `.card(kind)`, `.multi_card()`, or
    /// `.no_card()`.
    card: Option<CardMode>,
    slide: Option<(gtk4::Orientation, f64)>,
    scatter: bool,
    wrap: Option<Wrap<'a>>,
    apron: Option<(gtk4::Align, &'a str)>,
}

impl Surface {
    /// Start describing a surface in `namespace`. It defaults to the overlay
    /// layer, unanchored (centred on its output), and without the keyboard.
    pub fn builder(app: &gtk4::Application, namespace: Namespace) -> Builder<'_> {
        Builder {
            app,
            namespace,
            monitor: None,
            layer: Layer::Overlay,
            anchors: Vec::new(),
            margins: Vec::new(),
            keyboard: KeyboardMode::None,
            exclusive: false,
            ignore_exclusive_zones: false,
            width: None,
            height: None,
            opaque: false,
            resizable: None,
            card: None,
            slide: None,
            scatter: false,
            wrap: None,
            apron: None,
        }
    }

    pub fn window(&self) -> &gtk4::Window {
        &self.inner.window
    }

    /// The window's child: `ui::surface`, transparent, holding the card (or,
    /// for a surface without one, whatever the caller puts in it).
    pub fn root(&self) -> &gtk4::Box {
        &self.inner.root
    }

    /// The glass card. Panics on a surface built with [`Builder::no_card`] or
    /// [`Builder::multi_card`], which is a bug at the call site rather than a
    /// state to handle.
    pub fn card(&self) -> &gtk4::Box {
        self.inner
            .card
            .as_ref()
            .expect("Surface::card on a surface built with no_card() or multi_card()")
    }

    /// Track an additional slab widget on a multi-card surface for backdrop
    /// hit-testing and [`Self::clip_input_to_cards`]. Adopted `.ui-card`
    /// descendants under [`Self::root`] are recognized automatically; this
    /// registers slabs that do not carry `.ui-card` or need explicit lookup.
    pub fn track_card(&self, card: &impl IsA<gtk4::Widget>) {
        let w = card.upcast_ref();
        let mut cards = self.inner.cards.borrow_mut();
        cards.retain(|c| c.upgrade().is_some());
        if !cards.iter().any(|c| c.upgrade().as_ref() == Some(w)) {
            cards.push(w.downgrade());
        }
    }

    /// Stop tracking a slab previously passed to [`Self::track_card`].
    pub fn untrack_card(&self, card: &impl IsA<gtk4::Widget>) {
        let w = card.upcast_ref();
        self.inner
            .cards
            .borrow_mut()
            .retain(|c| c.upgrade().is_some_and(|live| &live != w));
    }

    /// The bin the card slides in, for a surface built with
    /// [`Builder::slide`].
    pub fn slide(&self) -> Option<&SlideBin> {
        self.inner.slide.as_ref()
    }

    /// The card's transition, for a surface that has a card.
    pub fn reveal(&self) -> Option<&anim::Reveal> {
        self.inner.reveal.as_ref()
    }

    /// Point the transition at what is drawn on the card, which fades over
    /// the whole enter and exit while the card's tint arrives with the glass
    /// (motion on glass, `anim.rs`). Without it card and content fade as one.
    pub fn set_content(&self, content: &impl IsA<gtk4::Widget>) {
        if let Some(reveal) = &self.inner.reveal {
            reveal.set_content(content);
        }
    }

    /// What the surface is transitioning toward.
    pub fn is_shown(&self) -> bool {
        match &self.inner.reveal {
            Some(reveal) => reveal.is_shown(),
            None => self.inner.window.is_visible(),
        }
    }

    /// [`Self::show`] on the output that has sway's focus, pinned there.
    ///
    /// For a surface built without a monitor (the Helm, settings), which the
    /// compositor would place by itself. Left unpinned, gtk4-layer-shell
    /// remaps it on every change to the monitor list (1.3.0,
    /// `monitors_changed` in gtk4-layer-shell.c), and sway places the new
    /// surface on the focused output again; while such a surface holds the
    /// keyboard, sway gives a new output's workspace the focus, so making an
    /// extra screen for a cast moved the open Helm onto the TV. Pinned, it
    /// stays where it opened: gtk4-layer-shell leaves a surface with a
    /// monitor alone, and only unpins it when that monitor goes away.
    /// Without an answer from sway it is left to the compositor, as before.
    pub fn show_on_focused_output(&self) {
        let monitor = layer::focused_monitor();
        self.inner.window.set_monitor(monitor.as_ref());
        self.show();
    }

    /// Pin this layer surface to `monitor` (or unpin when `None`), skipping
    /// the request when it is already pinned to the same monitor so no remap
    /// occurs.
    pub fn set_monitor(&self, monitor: Option<&gdk::Monitor>) {
        if self.inner.window.monitor().as_ref() != monitor {
            self.inner.window.set_monitor(monitor);
        }
    }

    /// The monitor this layer surface is currently pinned to, if any.
    pub fn monitor(&self) -> Option<gdk::Monitor> {
        self.inner.window.monitor()
    }

    /// Map, and fade in when there is a card to fade.
    pub fn show(&self) {
        match &self.inner.reveal {
            Some(reveal) => reveal.show(),
            None => self.inner.window.set_visible(true),
        }
    }

    /// Fade out and unmap (or just unmap, without a card).
    pub fn hide(&self) {
        match &self.inner.reveal {
            Some(reveal) => reveal.hide(),
            None => self.inner.window.set_visible(false),
        }
    }

    /// Destroy the surface now, whoever still holds a handle, and dispose
    /// every widget on it: for a surface dropped when it closes (the Helm,
    /// settings) and built again on the next open.
    ///
    /// Cutting every handler on the tree (`teardown::cut`) is what frees a
    /// tree whose handlers hold their own widgets or the state that owns
    /// them (docs/LEAKS.md). What it cannot let go of is a holder outside
    /// the tree: a service subscription kept `forever`, a thread-local, a
    /// repeating timer. The drop test says whether there is one
    /// (`gtk_test::assert_freed` after a cut). The handles that are left
    /// point at a destroyed window; dropping them is all they are for.
    pub fn teardown(&self) {
        if self.inner.torn.replace(true) {
            return;
        }
        self.inner.destroy();
        crate::teardown::cut_window(&self.inner.window);
    }

    /// Run `f` once a hide has finished and the surface is unmapped: the
    /// moment it is safe to drop the last handle. A surface without a card
    /// unmaps at once, so there is nothing to wait for and nothing is run.
    pub fn connect_hidden(&self, f: impl Fn() + 'static) {
        if let Some(reveal) = &self.inner.reveal {
            reveal.connect_hidden(f);
        }
    }

    /// Whether the surface may take the keyboard, on a click
    /// (`OnDemand`), or never.
    pub fn set_wants_keyboard(&self, wants: bool) {
        self.inner.window.set_keyboard_mode(if wants {
            KeyboardMode::OnDemand
        } else {
            KeyboardMode::None
        });
    }

    /// Run `f` on a click that lands on the root outside every card: the
    /// dismiss gesture of a surface that spans its output. On a single-card
    /// surface a click on [`Self::card`] never reaches `f`; on a multi-card or
    /// `.no_card()` surface a click on any adopted `.ui-card` slab (or widget
    /// registered with [`Self::track_card`]) never reaches `f`.
    ///
    /// A hit test, not a claiming gesture on the card: an ancestor gesture
    /// that claims a press can starve the widget the press was aimed at, and
    /// the failure is silent (the button highlights and then does nothing,
    /// while the keyboard, which does not go through gesture propagation,
    /// keeps working). The polkit card learned this first.
    pub fn connect_backdrop_click(&self, f: impl Fn() + 'static) {
        let gesture = gtk4::GestureClick::new();
        let root = self.inner.root.downgrade();
        let card = self.inner.card.as_ref().map(|c| c.downgrade());
        let inner = Rc::downgrade(&self.inner);
        gesture.connect_released(move |_, _, x, y| {
            let Some(root) = root.upgrade() else { return };
            let single = card.as_ref().and_then(|c| c.upgrade());
            let extras: Vec<gtk4::Widget> = inner
                .upgrade()
                .map(|i| {
                    i.cards
                        .borrow()
                        .iter()
                        .filter_map(|w| w.upgrade())
                        .collect()
                })
                .unwrap_or_default();
            let on_card = root
                .pick(x, y, gtk4::PickFlags::DEFAULT)
                .is_some_and(|hit| hit_on_card(&root, single.as_ref(), &extras, &hit));
            if !on_card {
                f();
            }
        });
        self.inner.root.add_controller(gesture);
    }

    /// Set the Wayland input region on this surface's `gdk::Surface`, or pass
    /// `None` to accept input across the whole surface again.
    pub fn set_input_region(&self, region: Option<&gdk::cairo::Region>) {
        *self.inner.last_input.borrow_mut() = None;
        if let Some(surface) = self.inner.window.surface() {
            surface.set_input_region(region);
        }
    }

    /// Clip pointer input to the union of `rects` in surface-local logical
    /// coordinates; everything outside falls through to whatever sits behind
    /// this layer surface. Skips the Wayland request when `rects` matches the
    /// region already applied to the live `gdk::Surface`.
    pub fn set_input_rects(&self, rects: &[gdk::cairo::RectangleInt]) {
        let Some(surface) = self.inner.window.surface() else {
            return;
        };
        let key: Vec<(i32, i32, i32, i32)> = rects
            .iter()
            .filter(|r| r.width() > 0 && r.height() > 0)
            .map(|r| (r.x(), r.y(), r.width(), r.height()))
            .collect();
        if self.inner.last_input.borrow().as_ref() == Some(&key) {
            return;
        }
        let region = input_region(rects.iter().copied());
        surface.set_input_region(Some(&region));
        *self.inner.last_input.borrow_mut() = Some(key);
    }

    /// Make the whole surface click-through (`true`, empty input region) or
    /// restore full-surface input (`false`).
    pub fn set_click_through(&self, click_through: bool) {
        if click_through {
            self.set_input_rects(&[]);
        } else {
            self.clear_input_clip();
        }
    }

    /// Restore full-surface pointer input (modal click-to-dismiss mode).
    pub fn clear_input_clip(&self) {
        self.set_input_region(None);
    }

    /// Clip pointer input to the union of the current visual bounds of
    /// `widgets` (including any `GskTransform` allocation transforms), letting
    /// clicks in the air gaps between slabs pass straight through to the
    /// desktop behind the surface.
    pub fn clip_input_to_widgets(&self, widgets: &[&gtk4::Widget]) {
        let (ox, oy) = self.inner.window.surface_transform();
        let rects: Vec<gdk::cairo::RectangleInt> = widgets
            .iter()
            .filter(|w| w.is_drawable())
            .filter_map(|w| {
                let b = w.compute_bounds(&self.inner.window)?;
                rect_int(
                    f64::from(b.x()) + ox,
                    f64::from(b.y()) + oy,
                    f64::from(b.width()),
                    f64::from(b.height()),
                )
            })
            .collect();
        self.set_input_rects(&rects);
    }

    /// Clip pointer input to every drawable card on this surface (the outer
    /// card if present, any slab registered with [`Self::track_card`], and
    /// every top-level `.ui-card` descendant under [`Self::root`]).
    pub fn clip_input_to_cards(&self) {
        let mut widgets: Vec<gtk4::Widget> = Vec::new();
        if let Some(card) = &self.inner.card {
            widgets.push(card.clone().upcast());
        } else {
            collect_cards(self.inner.root.upcast_ref(), &mut widgets);
            for weak in self.inner.cards.borrow().iter() {
                if let Some(w) = weak.upgrade()
                    && !widgets.contains(&w)
                {
                    widgets.push(w);
                }
            }
        }
        let refs: Vec<&gtk4::Widget> = widgets.iter().collect();
        self.clip_input_to_widgets(&refs);
    }
}

/// Build a `cairo::Region` covering the union of `rects`, ignoring empty
/// rectangles (`width <= 0` or `height <= 0`).
pub fn input_region(
    rects: impl IntoIterator<Item = gdk::cairo::RectangleInt>,
) -> gdk::cairo::Region {
    let region = gdk::cairo::Region::create();
    for r in rects {
        if r.width() > 0 && r.height() > 0 {
            let _ = region.union_rectangle(&r);
        }
    }
    region
}

/// Convert logical floating-point bounds to an integer rectangle covering the
/// whole box (flooring top-left, ceiling bottom-right), or `None` when the box
/// has no area or is non-finite.
pub fn rect_int(x: f64, y: f64, w: f64, h: f64) -> Option<gdk::cairo::RectangleInt> {
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let left = x.floor() as i32;
    let top = y.floor() as i32;
    let right = (x + w).ceil() as i32;
    let bottom = (y + h).ceil() as i32;
    let rw = right - left;
    let rh = bottom - top;
    (rw > 0 && rh > 0).then(|| gdk::cairo::RectangleInt::new(left, top, rw, rh))
}

fn hit_on_card(
    root: &gtk4::Box,
    single_card: Option<&gtk4::Box>,
    extra_cards: &[gtk4::Widget],
    hit: &gtk4::Widget,
) -> bool {
    if let Some(card) = single_card {
        let card_w: &gtk4::Widget = card.upcast_ref();
        return hit == card_w || hit.is_ancestor(card_w);
    }
    if extra_cards.iter().any(|c| hit == c || hit.is_ancestor(c)) {
        return true;
    }
    let root_w: &gtk4::Widget = root.upcast_ref();
    let mut cur = Some(hit.clone());
    while let Some(w) = cur {
        if &w == root_w {
            break;
        }
        if crate::ui::card::is_card(&w) {
            return true;
        }
        cur = w.parent();
    }
    false
}

/// Depth-first walk collecting top-level `.ui-card` widgets under `node`
/// (without descending past a card already found).
fn collect_cards(node: &gtk4::Widget, out: &mut Vec<gtk4::Widget>) {
    let mut child = node.first_child();
    while let Some(c) = child {
        if crate::ui::card::is_card(&c) {
            out.push(c.clone());
        } else {
            collect_cards(&c, out);
        }
        child = c.next_sibling();
    }
}

impl<'a> Builder<'a> {
    /// Put the surface on `monitor`. `None` leaves the output to the
    /// compositor, which picks the focused one when the surface maps.
    pub fn monitor(mut self, monitor: Option<&gdk::Monitor>) -> Self {
        self.monitor = monitor.cloned();
        self
    }

    pub fn layer(mut self, layer: Layer) -> Self {
        self.layer = layer;
        self
    }

    /// Anchor to each of `edges`.
    pub fn anchor(mut self, edges: &[Edge]) -> Self {
        self.anchors.extend(edges.iter().map(|&e| (e, true)));
        self
    }

    /// Anchor to all four edges: the surface is its output.
    pub fn fill(self) -> Self {
        self.anchor(&[Edge::Top, Edge::Bottom, Edge::Left, Edge::Right])
    }

    pub fn margin(mut self, edge: Edge, px: i32) -> Self {
        self.margins.push((edge, px));
        self
    }

    pub fn keyboard(mut self, mode: KeyboardMode) -> Self {
        self.keyboard = mode;
        self
    }

    /// Reserve the surface's own size from its anchored edge (a bar).
    pub fn exclusive(mut self) -> Self {
        self.exclusive = true;
        self
    }

    /// Lie over everyone else's exclusive zone rather than inside what they
    /// leave: a stage that must cover the whole output, bar included.
    pub fn over_exclusive_zones(mut self) -> Self {
        self.ignore_exclusive_zones = true;
        self
    }

    /// The size asked for on an axis nothing anchors. Zero on such an axis
    /// asks the compositor to choose, and it chooses the whole output.
    pub fn width(mut self, px: i32) -> Self {
        self.width = Some(px);
        self
    }

    pub fn height(mut self, px: i32) -> Self {
        self.height = Some(px);
        self
    }

    /// Fully opaque. Every other surface keeps the near-unity opacity that
    /// forces compositor blending ([`layer::make_layer_window`]); a surface
    /// that paints the whole output itself must not let the live screen
    /// through it.
    pub fn opaque(mut self) -> Self {
        self.opaque = true;
        self
    }

    /// Override whether GTK may size the window away from its natural size
    /// (see `build`). Only for a surface whose size is its default size and
    /// not its content's: the locker's one-pixel warm-up window, which has no
    /// content, and must not ask the compositor for a size of zero.
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = Some(resizable);
        self
    }

    /// A glass card of `kind` on the root, with the transition that owns it.
    pub fn card(mut self, kind: crate::ui::Card) -> Self {
        self.card = Some(CardMode::Single(kind));
        self
    }

    /// Multiple independent glass slabs on one surface: no outer `.ui-card`
    /// wrapper (so slabs adopted via `ui::card::adopt` never overlap an outer
    /// card in `effect_shape`), while still keeping an [`anim::Reveal`] on the
    /// root so show/hide safely toggles compositor glass and fades cleanly.
    pub fn multi_card(mut self) -> Self {
        self.card = Some(CardMode::Multi);
        self
    }

    /// No card and no transition: a full-screen stage, or a surface that
    /// draws something other than a card and maps and unmaps outright.
    pub fn no_card(mut self) -> Self {
        self.card = Some(CardMode::None);
        self
    }

    /// Slide the card `px` along `axis` as it fades: in from there on show,
    /// back out there on hide, on the fade's own clock (`anim::Reveal::slide`).
    pub fn slide(mut self, axis: gtk4::Orientation, px: f64) -> Self {
        self.slide = Some((axis, px));
        self
    }

    /// EXPERIMENT (`crate::scatter`): with `SWAYPPLET_SCATTER=1`, the card
    /// enters and leaves through a mist instead of the fade and the slide.
    /// Without the variable this does nothing.
    pub fn scatter(mut self) -> Self {
        self.scatter = true;
        self
    }

    /// Put something between the root and the card (or its slide bin): `f`
    /// is given that widget and returns what the root holds instead. For a
    /// card placed inside its surface by a parent of its own (a notification
    /// in its column).
    pub fn wrap(mut self, f: impl FnOnce(&gtk4::Widget) -> gtk4::Widget + 'a) -> Self {
        self.wrap = Some(Box::new(f));
        self
    }

    /// A transparent apron around a small card (the OSD, a workspace
    /// label): the root centred across, at `valign` down, carrying `class`,
    /// whose stylesheet rule gives the apron its padding. It must stay
    /// alpha 0, so the compositor's glass clips to the card.
    pub fn apron(mut self, valign: gtk4::Align, class: &'a str) -> Self {
        self.apron = Some((valign, class));
        self
    }

    pub fn build(self) -> Surface {
        let card_mode = self
            .card
            .expect("Surface::builder: say .card(kind), .multi_card(), or .no_card()");
        let config = LayerShellConfig {
            namespace: self.namespace,
            layer: self.layer,
            default_width: self.width,
            default_height: self.height,
            anchors: &self.anchors,
            margins: &self.margins,
            keyboard_mode: self.keyboard,
            exclusive: self.exclusive,
        };
        let window = layer::create_layer_window_on(self.app, &config, self.monitor.as_ref());
        window.set_decorated(false);
        // When the compositor hands this surface the keyboard: what the
        // render harness waits for before it types (dev/render.sh,
        // SWPP_KEYS), since keys sent earlier go nowhere.
        let namespace = self.namespace;
        window.connect_is_active_notify(move |w| {
            if w.is_active() {
                log::debug!(target: "swaypplet::focus", "{namespace:?}: keyboard focus");
            }
        });
        // A surface stretched between two opposite edges takes its size on
        // that axis from the compositor's configure. Non-resizable, GTK would
        // pin it to its natural size instead (a bar that ends after its
        // clock); everything else sizes to its content and must not grow.
        let anchored = |e: Edge| self.anchors.iter().any(|&(a, on)| a == e && on);
        let stretched = (anchored(Edge::Left) && anchored(Edge::Right))
            || (anchored(Edge::Top) && anchored(Edge::Bottom));
        window.set_resizable(self.resizable.unwrap_or(stretched));
        if self.ignore_exclusive_zones {
            window.set_exclusive_zone(-1);
        }
        if self.opaque {
            window.set_opacity(1.0);
        }

        let root = crate::ui::vbox(0);
        // Base type and colour on the window's child, not the window: the
        // GTK theme's `window.background` outranks a class on the window.
        crate::ui::surface::adopt(&root);
        if let Some((valign, class)) = self.apron {
            root.set_halign(gtk4::Align::Center);
            root.set_valign(valign);
            root.add_css_class(class);
        }

        let card = match card_mode {
            CardMode::Single(kind) => {
                let card = crate::ui::vbox(0);
                crate::ui::card::adopt(&card, kind);
                Some(card)
            }
            CardMode::Multi | CardMode::None => None,
        };
        let slide = self.slide.and_then(|(axis, px)| {
            card.as_ref()?;
            let bin = match axis {
                gtk4::Orientation::Horizontal => SlideBin::horizontal(),
                _ => SlideBin::new(),
            };
            // The hidden pose, so a surface mapped before its first show
            // (the panel is presented once at startup) never draws a frame
            // of the card at rest.
            bin.jump_to(px);
            Some((bin, px))
        });

        let held: Option<gtk4::Widget> = match (&card, &slide) {
            (Some(card), Some((bin, _))) => {
                bin.set_child(card);
                Some(bin.clone().upcast())
            }
            (Some(card), None) => Some(card.clone().upcast()),
            _ => None,
        };
        // EXPERIMENT (crates/ui/src/scatter.rs): a surface that asked for
        // it condenses out of a mist instead of sliding, when
        // SWAYPPLET_SCATTER=1.
        let scatter = (self.scatter && card.is_some() && crate::scatter::enabled()).then(|| {
            let bin = crate::scatter::ScatterBin::new();
            // The hidden pose, as the slide bin's: a surface presented
            // before its first show must not draw a frame of the card.
            bin.set_progress(1.0);
            bin
        });
        let held = match (held, &scatter) {
            (Some(held), Some(bin)) => {
                bin.set_child(&held);
                Some(bin.clone().upcast())
            }
            (held, _) => held,
        };
        if let Some(held) = held {
            let held = match self.wrap {
                Some(wrap) => wrap(&held),
                None => held,
            };
            root.append(&held);
        }
        window.set_child(Some(&root));

        let reveal = match card_mode {
            CardMode::Single(_) => card.as_ref().map(|card| {
                let reveal = anim::Reveal::new(&window, card);
                let reveal = match &slide {
                    Some((bin, px)) => reveal.slide(bin, *px),
                    None => reveal,
                };
                match &scatter {
                    Some(bin) => reveal.scatter(bin),
                    None => reveal,
                }
            }),
            CardMode::Multi => Some(anim::Reveal::new(&window, &root)),
            CardMode::None => None,
        };

        let last_input: Rc<RefCell<Option<InputKey>>> = Rc::new(RefCell::new(None));
        let last_input_weak = Rc::downgrade(&last_input);
        window.connect_unrealize(move |_| {
            if let Some(slot) = last_input_weak.upgrade() {
                *slot.borrow_mut() = None;
            }
        });

        let inner = Rc::new(Inner {
            window,
            root,
            card,
            cards: RefCell::new(Vec::new()),
            slide: slide.map(|(bin, _)| bin),
            reveal,
            last_input,
            torn: std::cell::Cell::new(false),
            rest: Timeout::new(),
        });
        // Only what spans its output: a card's buffers are its own size,
        // and a surface that is up all day never gets here.
        let fills = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right]
            .into_iter()
            .all(anchored);
        if fills {
            Inner::rest_when_hidden(&inner);
        }
        Surface { inner }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_region_unions_non_empty_rects_and_leaves_gaps_transparent() {
        let r1 = rect_int(10.2, 20.8, 100.1, 50.0).unwrap();
        assert_eq!((r1.x(), r1.y(), r1.width(), r1.height()), (10, 20, 101, 51));
        let r2 = rect_int(300.0, 20.0, 80.0, 40.0).unwrap();
        let region = input_region([r1, gdk::cairo::RectangleInt::new(0, 0, 0, 50), r2]);
        assert!(!region.is_empty());
        // Inside slab 1 (including its lower overhang past slab 2) and slab 2.
        assert!(region.contains_point(50, 40));
        assert!(region.contains_point(50, 65));
        assert!(region.contains_point(340, 35));
        assert!(!region.contains_point(340, 65));
        // Air gap between slabs falls through.
        assert!(!region.contains_point(200, 40));
        // Empty input region is completely click-through.
        assert!(input_region([]).is_empty());
    }

    #[test]
    fn rect_int_drops_empty_or_non_finite_bounds() {
        assert!(rect_int(0.0, 0.0, 0.0, 10.0).is_none());
        assert!(rect_int(0.0, 0.0, 10.0, -1.0).is_none());
        assert!(rect_int(f64::NAN, 0.0, 10.0, 10.0).is_none());
        assert!(rect_int(0.0, 0.0, f64::INFINITY, 10.0).is_none());
    }

    /// Hidden for a while, a surface has a new renderer without buffers, and
    /// shows as before; shown, it keeps what it has.
    #[test]
    fn a_hidden_surface_gives_its_buffers_back_and_shows_again() {
        use crate::gtk_test::{run, wait_until};
        run("hidden surface buffers", || {
            let app = gtk4::Application::builder()
                .application_id("dev.swaypplet.test.rest")
                .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
                .build();
            let _ = app.register(gtk4::gio::Cancellable::NONE);
            let surface = Surface::builder(&app, Namespace::Label)
                .fill()
                .card(crate::ui::Card::Thin)
                .build();
            let window = surface.window().clone();
            surface.show();
            wait_until("it maps", || window.is_mapped());
            let first = window.renderer().expect("a renderer");

            surface.inner.release_buffers();
            assert_eq!(window.renderer().as_ref(), Some(&first), "shown: kept");

            surface.hide();
            wait_until("it unmaps", || !window.is_mapped());
            surface.inner.release_buffers();
            assert!(!first.is_realized(), "the old renderer let go");
            assert!(window.is_realized(), "ready for the next show");

            surface.show();
            wait_until("it maps again", || window.is_mapped());
            assert!(surface.is_shown());
        });
    }

    #[test]
    fn multi_card_hit_test_recognises_adopted_slabs_and_air_gaps() {
        crate::gtk_test::run("multi-card backdrop hit test", || {
            let root = crate::ui::vbox(0);
            let slab_a = crate::ui::vbox(0);
            crate::ui::card::adopt(&slab_a, crate::ui::Card::Floating);
            let child_a = gtk4::Label::new(Some("a"));
            slab_a.append(&child_a);

            let slab_b = crate::ui::vbox(0);
            let child_b = gtk4::Label::new(Some("b"));
            slab_b.append(&child_b);

            let gap = crate::ui::vbox(0);
            root.append(&slab_a);
            root.append(&slab_b);
            root.append(&gap);

            // Adopted `.ui-card` slab and its children absorb clicks.
            assert!(hit_on_card(&root, None, &[], slab_a.upcast_ref()));
            assert!(hit_on_card(&root, None, &[], child_a.upcast_ref()));
            // Untracked non-card and root count as backdrop.
            assert!(!hit_on_card(&root, None, &[], gap.upcast_ref()));
            assert!(!hit_on_card(&root, None, &[], root.upcast_ref()));
            assert!(!hit_on_card(&root, None, &[], child_b.upcast_ref()));
            // Explicitly tracked slab also absorbs clicks.
            assert!(hit_on_card(
                &root,
                None,
                &[slab_b.clone().upcast()],
                child_b.upcast_ref()
            ));

            let mut collected = Vec::new();
            collect_cards(root.upcast_ref(), &mut collected);
            assert_eq!(collected.len(), 1);
            assert_eq!(collected[0], slab_a.upcast::<gtk4::Widget>());
        });
    }
}
