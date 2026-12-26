//! Live windows that the compositor draws itself, inside a surface of ours,
//! through `poise_window_view_v1` (`crates/ui/protocols/`).
//!
//! A picture of a window can be captured and painted (`posture-jump`'s
//! `live.rs`), which costs a copy of the window, an average and a repaint
//! for every picture the window draws. With this protocol the widget only
//! says where it is, and the compositor draws the window there, at the
//! window's own pace: no copy, no repaint, and as sharp as its own overview.
//!
//! [`available`] says whether the compositor has it. Everywhere else the
//! capture is used, exactly as before. Poise can be replaced by another build
//! while we run (its live switch), so the protocol can go and come back:
//! [`View::is_alive`] says whether a view still shows its window.
//!
//! # When
//!
//! As the glass shapes ([`crate::effect_shape`]): after the `layout` phase of
//! the frame clock, so that a picture that moves (a pin that slides in) and
//! the window in it land in one commit. A view that stands still sends
//! nothing.
//!
//! # What it cannot do
//!
//! The compositor draws a view above everything the surface paints, so
//! nothing of ours can lie over the picture, and a scrolled list does not
//! clip it. A fade of the whole surface (`posture_base_gtk::alpha`) takes the
//! view with it, a fade of a widget does not: below half the view is left
//! out.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use gdk4_wayland::prelude::*;
use gtk4::prelude::*;
use gtk4::{gdk, glib, graphene};
use wayland_client::protocol::wl_registry;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};

use protocol::poise_window_view_manager_v1::PoiseWindowViewManagerV1 as Manager;
use protocol::poise_window_view_v1::PoiseWindowViewV1 as ViewObject;

mod protocol {
    #![allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
    #![allow(non_upper_case_globals, non_snake_case, unused_imports)]
    #![allow(missing_docs, clippy::all)]

    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::backend as wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/poise-window-view-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/poise-window-view-v1.xml");
}

/// What of a widget the window fills, from its top left corner, in the
/// widget's own pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub w: f64,
    pub h: f64,
    /// Top left first and clockwise.
    pub radii: [f64; 4],
}

/// A rectangle and its corners in surface-local coordinates, as sent.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radii: [f64; 4],
}

/// `shape` at `(x, y)` on the surface, drawn `scale` times its size. `None`
/// for one with no area, which the protocol refuses.
fn place((x, y): (f64, f64), scale: f64, shape: Shape) -> Option<Place> {
    let (w, h) = (shape.w * scale, shape.h * scale);
    // Below one wl_fixed step a size is sent as zero.
    let step = 1.0 / 256.0;
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w < step || h < step {
        return None;
    }
    let half = w.min(h) / 2.0;
    let radii = shape.radii.map(|r| {
        let r = r * scale;
        if r.is_finite() {
            r.clamp(0.0, half)
        } else {
            0.0
        }
    });
    Some(Place { x, y, w, h, radii })
}

/// The window named by an identifier of `ext-foreign-toplevel-list-v1`, drawn
/// by the compositor where a widget is while that is mapped. Drop it to take
/// the window away.
pub struct View {
    inner: Rc<Inner>,
    /// The [`Finder::found`] it was made with.
    made_with: u32,
    signals: Cell<Option<[glib::SignalHandlerId; 2]>>,
}

struct Inner {
    widget: glib::WeakRef<gtk4::Widget>,
    identifier: String,
    /// The part of the window that shows, in its own pixels; all of it for
    /// `None`.
    source: Option<[f64; 4]>,
    shape: Box<dyn Fn() -> Shape>,
    bound: RefCell<Option<Bound>>,
}

/// What exists only while the widget is mapped.
struct Bound {
    native: gtk4::Native,
    clock: gdk::FrameClock,
    handler: glib::SignalHandlerId,
    /// The object and what it was last told. None while nothing shows.
    object: RefCell<Option<(ViewObject, Cell<Place>)>>,
}

impl View {
    /// Show the window over `widget`, as large and as round as `shape` says
    /// each time the widget is laid out. `None` when the compositor cannot.
    pub fn new(
        widget: &impl IsA<gtk4::Widget>,
        identifier: &str,
        source: Option<[f64; 4]>,
        shape: impl Fn() -> Shape + 'static,
    ) -> Option<View> {
        let made_with = current()?;
        let widget = widget.upcast_ref::<gtk4::Widget>();
        let inner = Rc::new(Inner {
            widget: widget.downgrade(),
            identifier: identifier.to_string(),
            source,
            shape: Box::new(shape),
            bound: RefCell::new(None),
        });
        let on_map = Rc::downgrade(&inner);
        let on_unmap = Rc::downgrade(&inner);
        let signals = [
            widget.connect_map(move |_| {
                if let Some(inner) = on_map.upgrade() {
                    inner.bind();
                }
            }),
            // Before the surface goes, so the view is never the last to know.
            widget.connect_unmap(move |_| {
                if let Some(inner) = on_unmap.upgrade() {
                    inner.unbind();
                }
            }),
        ];
        if widget.is_mapped() {
            inner.bind();
        }
        Some(View {
            inner,
            made_with,
            signals: Cell::new(Some(signals)),
        })
    }

    /// Whether the compositor it was made with is still there. One that is
    /// not shows nothing, also when the protocol is back.
    pub fn is_alive(&self) -> bool {
        current() == Some(self.made_with)
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.inner.unbind();
        if let (Some(widget), Some(ids)) = (self.inner.widget.upgrade(), self.signals.take()) {
            for id in ids {
                widget.disconnect(id);
            }
        }
    }
}

impl Inner {
    fn bind(self: &Rc<Self>) {
        self.unbind();
        let Some(widget) = self.widget.upgrade() else {
            return;
        };
        let (Some(native), Some(clock)) = (widget.native(), widget.frame_clock()) else {
            return;
        };
        let weak = Rc::downgrade(self);
        let handler = clock.connect_local("layout", true, move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.send();
            }
            None
        });
        clock.request_phase(gdk::FrameClockPhase::LAYOUT);
        *self.bound.borrow_mut() = Some(Bound {
            native,
            clock,
            handler,
            object: RefCell::new(None),
        });
    }

    fn unbind(&self) {
        let Some(bound) = self.bound.borrow_mut().take() else {
            return;
        };
        bound.clock.disconnect(bound.handler);
        if let Some((object, _)) = bound.object.take() {
            take_away(&object, &bound.native);
        }
    }

    /// Tell the compositor where the widget is now, if that changed.
    fn send(&self) {
        let bound = self.bound.borrow();
        let (Some(bound), Some(widget)) = (&*bound, self.widget.upgrade()) else {
            return;
        };
        let native = &bound.native;
        let mut object = bound.object.borrow_mut();
        let Some(place) = measure(&widget, native, (self.shape)()) else {
            if let Some((object, _)) = object.take() {
                take_away(&object, native);
            }
            return;
        };
        if let Some((_, sent)) = &*object
            && sent.get() == place
        {
            return;
        }
        if object.is_none() {
            *object = wl_surface(native).and_then(|surface| {
                let object = with_link(|link| {
                    let qh = link.queue.handle();
                    let (_, manager) = link.finder.manager.as_ref()?;
                    Some(manager.get_view(&surface, self.identifier.clone(), &qh, ()))
                })??;
                if let Some([x, y, w, h]) = self.source {
                    object.set_source(x, y, w, h);
                }
                Some((object, Cell::new(place)))
            });
        }
        let Some((object, sent)) = &*object else {
            return;
        };
        object.set_destination(place.x, place.y, place.w, place.h);
        let [tl, tr, br, bl] = place.radii;
        object.set_corner_radii(tl, tr, br, bl);
        sent.set(place);
        commit(native);
    }
}

fn take_away(object: &ViewObject, native: &gtk4::Native) {
    object.destroy();
    commit(native);
}

/// Flush, and make sure that a commit follows: what was sent waits for it.
fn commit(native: &gtk4::Native) {
    with_link(|link| {
        let _ = link.conn.flush();
    });
    native.queue_draw();
}

/// Where `shape` of `widget` is on `native`'s surface; `None` when it shows
/// nothing.
fn measure(widget: &gtk4::Widget, native: &gtk4::Native, shape: Shape) -> Option<Place> {
    if !widget.is_drawable() {
        return None;
    }
    let mut opacity = 1.0;
    let mut next = Some(widget.clone());
    while let Some(w) = next {
        opacity *= w.opacity();
        next = w.parent();
    }
    if opacity < 0.5 {
        return None;
    }
    let at = |x: f64| {
        let point = graphene::Point::new(x as f32, 0.0);
        widget.compute_point(native, &point)
    };
    let (origin, right) = (at(0.0)?, at(shape.w)?);
    let scale = f64::from(right.x() - origin.x()) / shape.w;
    let (ox, oy) = native.surface_transform();
    let origin = (f64::from(origin.x()) + ox, f64::from(origin.y()) + oy);
    place(origin, scale, shape)
}

fn wl_surface(native: &gtk4::Native) -> Option<WlSurface> {
    native
        .surface()?
        .downcast::<gdk4_wayland::WaylandSurface>()
        .ok()?
        .wl_surface()
}

/// The manager, on a queue of our own. Only the registry
/// sends events on it, when the compositor is replaced.
struct Link {
    conn: Connection,
    queue: EventQueue<Finder>,
    finder: Finder,
}

fn with_link<R>(f: impl FnOnce(&Link) -> R) -> Option<R> {
    thread_local! {
        static LINK: OnceCell<Option<RefCell<Link>>> = const { OnceCell::new() };
    }
    LINK.with(|link| {
        let mut link = link.get_or_init(connect).as_ref()?.borrow_mut();
        let Link { queue, finder, .. } = &mut *link;
        // GDK reads the socket; what came for us waits in the queue.
        let _ = queue.dispatch_pending(finder);
        Some(f(&link))
    })
}

/// Whether the compositor draws windows for us. `POSTURE_LIVE=capture` says
/// no, to compare the two.
pub fn available() -> bool {
    current().is_some()
}

/// Which manager there is now, by [`Finder::found`].
fn current() -> Option<u32> {
    with_link(|link| link.finder.manager.as_ref().map(|_| link.finder.found)).flatten()
}

fn connect() -> Option<RefCell<Link>> {
    if std::env::var("POSTURE_LIVE").is_ok_and(|v| v == "capture") {
        return None;
    }
    let display = gdk::Display::default()?
        .downcast::<gdk4_wayland::WaylandDisplay>()
        .ok()?;
    let conn = Connection::from_backend(display.wl_display()?.backend().upgrade()?);
    let mut queue = conn.new_event_queue::<Finder>();
    let _registry = conn.display().get_registry(&queue.handle(), ());
    let mut finder = Finder::default();
    queue.roundtrip(&mut finder).ok()?;
    Some(RefCell::new(Link {
        conn,
        queue,
        finder,
    }))
}

#[derive(Default)]
struct Finder {
    /// By the name of its global.
    manager: Option<(u32, Manager)>,
    /// How many managers there have been.
    found: u32,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Finder {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name, interface, ..
            } if interface == Manager::interface().name => {
                log::info!("poise_window_view_v1: the compositor draws pinned windows itself");
                state.manager = Some((name, registry.bind(name, 1, qh, ())));
                state.found += 1;
            }
            wl_registry::Event::GlobalRemove { name }
                if state.manager.as_ref().is_some_and(|(n, _)| *n == name) =>
            {
                log::info!("poise_window_view_v1 is gone: pinned windows are captured");
                state.manager = None;
            }
            _ => {}
        }
    }
}

delegate_noop!(Finder: ignore Manager);
delegate_noop!(Finder: ignore ViewObject);

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPE: Shape = Shape {
        w: 200.0,
        h: 100.0,
        radii: [12.0, 0.0, 90.0, -3.0],
    };

    #[test]
    fn a_place_scales_with_the_widget_and_keeps_its_corners_in_reach() {
        let got = place((10.0, 20.0), 0.5, SHAPE).unwrap();
        assert_eq!((got.x, got.y, got.w, got.h), (10.0, 20.0, 100.0, 50.0));
        assert_eq!(got.radii, [6.0, 0.0, 25.0, 0.0]);
    }

    #[test]
    fn a_place_without_an_area_is_never_sent() {
        assert!(place((0.0, 0.0), 0.0, SHAPE).is_none());
        assert!(place((f64::NAN, 0.0), 1.0, SHAPE).is_none());
        assert!(place((0.0, 0.0), 1.0, Shape { w: 0.0, ..SHAPE }).is_none());
    }
}
