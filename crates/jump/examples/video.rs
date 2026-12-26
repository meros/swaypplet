//! A window that plays a video, for `dev/live-bench.sh`.
//!
//! `video <fps> <w> <h>`: a new picture `fps` times a second by its own
//! clock, whole window, in GPU buffers filled once, so it costs the client
//! nothing. Like a player, it draws only when the compositor has answered
//! its last frame callback, and skips the picture when it has not: a window
//! that is held back shows here. `0` draws once and rests.
//!
//! One line per event on stdout, for the script to count:
//!
//! ```text
//! draw                  a picture handed to the compositor
//! skip                  a picture not drawn, no callback in time
//! shown <ms>            one that reached the screen, and when
//! ```

use std::io::Write;
use std::os::fd::{AsFd, AsRawFd};
use std::time::{Duration, Instant};

use wayland_client::protocol::{wl_buffer, wl_callback, wl_compositor, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{Flags, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};
use wayland_protocols::wp::presentation_time::client::{
    wp_presentation::WpPresentation,
    wp_presentation_feedback::{self, WpPresentationFeedback},
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};

#[derive(Default)]
struct State {
    compositor: Option<wl_compositor::WlCompositor>,
    shell: Option<XdgWmBase>,
    dmabuf: Option<ZwpLinuxDmabufV1>,
    presentation: Option<WpPresentation>,
    configured: bool,
    /// The compositor answered the last frame callback.
    free: bool,
    closed: bool,
}

fn say(line: std::fmt::Arguments) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn main() {
    let args: Vec<u32> = (std::env::args().skip(1))
        .filter_map(|a| a.parse().ok())
        .collect();
    let [fps, w, h] = args[..] else {
        eprintln!("usage: video <fps> <width> <height>");
        std::process::exit(2);
    };
    let conn = Connection::connect_to_env().expect("a compositor");
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut state = State::default();
    queue.roundtrip(&mut state).expect("roundtrip");
    let surface = state
        .compositor
        .as_ref()
        .expect("wl_compositor")
        .create_surface(&qh, ());
    let shell = state.shell.as_ref().expect("xdg_wm_base");
    let xdg = shell.get_xdg_surface(&surface, &qh, ());
    let toplevel = xdg.get_toplevel(&qh, ());
    toplevel.set_app_id("video".into());
    toplevel.set_title("video".into());
    surface.commit();
    while !state.configured {
        queue.blocking_dispatch(&mut state).expect("configure");
    }

    let node = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .expect("a render node");
    let gbm = gbm::Device::new(node).expect("gbm");
    let dmabuf = state.dmabuf.clone().expect("linux-dmabuf");
    // Four shades, so every picture differs from the one before it.
    let buffers: Vec<_> = (0..4u8)
        .map(|i| {
            let mut bo = gbm
                .create_buffer_object::<()>(
                    w,
                    h,
                    gbm::Format::Xrgb8888,
                    gbm::BufferObjectFlags::RENDERING | gbm::BufferObjectFlags::LINEAR,
                )
                .expect("buffer");
            bo.map_mut(0, 0, w, h, |m| m.buffer_mut().fill(40 + i * 40))
                .expect("fill");
            let params = dmabuf.create_params(&qh, ());
            let fd = bo.fd().expect("fd");
            params.add(fd.as_fd(), 0, bo.offset(0), bo.stride_for_plane(0), 0, 0);
            let xrgb = gbm::Format::Xrgb8888 as u32;
            let buffer = params.create_immed(w as i32, h as i32, xrgb, Flags::empty(), &qh, ());
            params.destroy();
            (bo, buffer)
        })
        .collect();

    state.free = true;
    let start = Instant::now();
    let mut n: u32 = 0;
    // Of the pictures drawn, not of `n`: one drawn after some were skipped
    // must still look different from the one before.
    let mut drawn: usize = 0;
    while !state.closed {
        let due = start + Duration::from_secs(u64::from(n)) / fps.max(1);
        let now = Instant::now();
        if now >= due && (fps > 0 || n == 0) {
            if state.free {
                state.free = false;
                surface.frame(&qh, ());
                if let Some(p) = &state.presentation {
                    p.feedback(&surface, &qh, ());
                }
                surface.attach(Some(&buffers[drawn % 4].1), 0, 0);
                surface.damage_buffer(0, 0, w as i32, h as i32);
                surface.commit();
                drawn += 1;
                say(format_args!("draw"));
            } else {
                say(format_args!("skip"));
            }
            n += 1;
            continue;
        }
        let wait = if fps > 0 {
            due - now
        } else {
            Duration::from_secs(60)
        };
        conn.flush().expect("flush");
        if queue.dispatch_pending(&mut state).expect("dispatch") > 0 {
            continue;
        }
        let Some(guard) = conn.prepare_read() else {
            continue;
        };
        let mut poll = libc::pollfd {
            fd: guard.connection_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout = libc::timespec {
            tv_sec: wait.as_secs() as libc::time_t,
            tv_nsec: libc::c_long::from(wait.subsec_nanos()),
        };
        // SAFETY: one initialised pollfd and a valid timespec.
        if unsafe { libc::ppoll(&mut poll, 1, &timeout, std::ptr::null()) } > 0
            && guard.read().is_err()
        {
            return;
        }
        queue.dispatch_pending(&mut state).expect("dispatch");
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name, interface, ..
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => state.compositor = Some(registry.bind(name, 4, qh, ())),
            "xdg_wm_base" => state.shell = Some(registry.bind(name, 1, qh, ())),
            "zwp_linux_dmabuf_v1" => state.dmabuf = Some(registry.bind(name, 3, qh, ())),
            "wp_presentation" => state.presentation = Some(registry.bind(name, 1, qh, ())),
            _ => {}
        }
    }
}

impl Dispatch<XdgWmBase, ()> for State {
    fn event(
        _: &mut Self,
        shell: &XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            shell.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for State {
    fn event(
        state: &mut Self,
        xdg: &XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg.ack_configure(serial);
            state.configured = true;
        }
    }
}

impl Dispatch<XdgToplevel, ()> for State {
    fn event(
        state: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Close = event {
            state.closed = true;
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.free = true;
    }
}

impl Dispatch<WpPresentationFeedback, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation_feedback::Event::Presented {
            tv_sec_lo, tv_nsec, ..
        } = event
        {
            let ms = f64::from(tv_sec_lo) * 1e3 + f64::from(tv_nsec) / 1e6;
            say(format_args!("shown {ms:.2}"));
        }
    }
}

delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore ZwpLinuxDmabufV1);
delegate_noop!(State: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(State: ignore WpPresentation);
