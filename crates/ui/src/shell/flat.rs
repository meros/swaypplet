//! A flat black sheet over a whole output, at any opacity, for the price of
//! one pixel.
//!
//! A [`Surface`](super::Surface) that spans its output costs four buffers of
//! the output's size, whatever is on it: 127 MiB on a 4K screen, allocated
//! and cleared before its first frame can be drawn. For one colour that is
//! all waste. This is a layer surface without GTK: a `wp_single_pixel_buffer`
//! that `wp_viewporter` stretches over the output, so the compositor draws a
//! rectangle and neither side holds a buffer. A new opacity is a new pixel.
//!
//! It takes no input and no keyboard, and nothing of it ticks: whoever
//! animates it calls [`FlatSheet::set`] on a frame clock of its own.
//!
//! The objects live on GDK's connection, on a queue of their own. GDK reads
//! the socket, which sorts our events into that queue, and [`FlatSheet::set`]
//! dispatches them: the first few calls after a map may find the compositor
//! has not yet said how large the output is, and say so.

use gdk4_wayland::prelude::*;
use gtk4::gdk;
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{self, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, ZwlrLayerSurfaceV1},
};

use super::Namespace;

/// What the compositor offers, bound once per process.
struct Globals {
    conn: Connection,
    compositor: WlCompositor,
    shell: ZwlrLayerShellV1,
    viewporter: WpViewporter,
    pixels: WpSinglePixelBufferManagerV1,
}

thread_local! {
    static GLOBALS: std::cell::OnceCell<Option<Globals>> = const { std::cell::OnceCell::new() };
}

fn with_globals<T>(f: impl FnOnce(&Globals) -> T) -> Option<T> {
    GLOBALS.with(|cell| {
        cell.get_or_init(|| {
            let globals = bind();
            if globals.is_none() {
                log::info!("shell: no layer shell, viewporter or single-pixel buffers; no veil");
            }
            globals
        })
        .as_ref()
        .map(f)
    })
}

fn bind() -> Option<Globals> {
    let display = gdk::Display::default()?
        .downcast::<gdk4_wayland::WaylandDisplay>()
        .ok()?
        .wl_display()?;
    let conn = Connection::from_backend(wayland_client::Proxy::backend(&display).upgrade()?);
    // The roundtrip runs on this queue alone; GDK's keeps its own events.
    let (list, queue): (GlobalList, EventQueue<State>) = registry_queue_init(&conn).ok()?;
    let qh = queue.handle();
    let (compositor, shell, viewporter, pixels) = (
        list.bind(&qh, 1..=4, ()).ok()?,
        list.bind(&qh, 1..=1, ()).ok()?,
        list.bind(&qh, 1..=1, ()).ok()?,
        list.bind(&qh, 1..=1, ()).ok()?,
    );
    Some(Globals {
        conn,
        compositor,
        shell,
        viewporter,
        pixels,
    })
}

/// What the compositor has said about one sheet.
#[derive(Default)]
struct State {
    /// The size of the last configure, acknowledged and not yet drawn at.
    size: Option<(i32, i32)>,
    resized: bool,
    closed: bool,
    /// Pixels the compositor may still be showing.
    buffers: Vec<WlBuffer>,
}

/// One sheet on one output, up for as long as this is kept.
pub struct FlatSheet {
    queue: EventQueue<State>,
    state: State,
    conn: Connection,
    surface: WlSurface,
    layer: ZwlrLayerSurfaceV1,
    viewport: WpViewport,
    pixels: WpSinglePixelBufferManagerV1,
    /// The opacity on screen, as the pixel's alpha.
    shown: Option<u32>,
}

impl FlatSheet {
    /// Ask for a sheet on `monitor` (or where the compositor likes), over
    /// everyone's exclusive zones, on the top layer: above windows, below
    /// the overlay surfaces. Nothing shows before the first [`Self::set`]
    /// that returns true. `None` where the compositor lacks a protocol.
    pub fn new(namespace: Namespace, monitor: Option<&gdk::Monitor>) -> Option<FlatSheet> {
        with_globals(|g| {
            let queue = g.conn.new_event_queue::<State>();
            let qh = queue.handle();
            let output = monitor
                .and_then(|m| m.downcast_ref::<gdk4_wayland::WaylandMonitor>())
                .and_then(|m| m.wl_output());
            let surface = g.compositor.create_surface(&qh, ());
            let viewport = g.viewporter.get_viewport(&surface, &qh, ());
            let layer = g.shell.get_layer_surface(
                &surface,
                output.as_ref(),
                zwlr_layer_shell_v1::Layer::Top,
                namespace.as_str().to_string(),
                &qh,
                (),
            );
            layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
            layer.set_exclusive_zone(-1);
            // An empty region: the pointer goes to what is under the sheet.
            let nothing = g.compositor.create_region(&qh, ());
            surface.set_input_region(Some(&nothing));
            nothing.destroy();
            surface.commit();
            let _ = g.conn.flush();
            FlatSheet {
                queue,
                state: State::default(),
                conn: g.conn.clone(),
                surface,
                layer,
                viewport,
                pixels: g.pixels.clone(),
                shown: None,
            }
        })
    }

    /// Show the sheet at `alpha`, at the size the output has now. False
    /// while the compositor has not said what that is: ask again.
    pub fn set(&mut self, alpha: f64) -> bool {
        if self.queue.dispatch_pending(&mut self.state).is_err() || self.state.closed {
            return false;
        }
        let Some((w, h)) = self.state.size else {
            return false;
        };
        let pixel = (alpha.clamp(0.0, 1.0) * f64::from(u32::MAX)).round() as u32;
        let resized = std::mem::take(&mut self.state.resized);
        if !resized && self.shown == Some(pixel) {
            return true;
        }
        // Premultiplied, so black at any opacity is only its alpha.
        let buffer = self
            .pixels
            .create_u32_rgba_buffer(0, 0, 0, pixel, &self.queue.handle(), ());
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage(0, 0, w, h);
        self.viewport.set_destination(w, h);
        self.surface.commit();
        let _ = self.conn.flush();
        self.state.buffers.push(buffer);
        self.shown = Some(pixel);
        true
    }

    /// The compositor took the sheet down (its output went): it shows
    /// nothing again, and a new one has to be made.
    pub fn is_closed(&self) -> bool {
        self.state.closed
    }
}

impl Drop for FlatSheet {
    fn drop(&mut self) {
        // Roles and add-ons before the surface they are on, buffers last.
        self.layer.destroy();
        self.viewport.destroy();
        self.surface.destroy();
        for buffer in self.state.buffers.drain(..) {
            buffer.destroy();
        }
        let _ = self.conn.flush();
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                let size = (width as i32, height as i32);
                if size.0 > 0 && size.1 > 0 {
                    state.size = Some(size);
                    state.resized = true;
                }
            }
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<WlBuffer, ()> for State {
    fn event(
        state: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            state.buffers.retain(|b| b != buffer);
            buffer.destroy();
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: WlCompositor);
delegate_noop!(State: WlRegion);
delegate_noop!(State: ZwlrLayerShellV1);
delegate_noop!(State: WpViewporter);
delegate_noop!(State: WpViewport);
delegate_noop!(State: WpSinglePixelBufferManagerV1);
delegate_noop!(State: ignore WlSurface);
