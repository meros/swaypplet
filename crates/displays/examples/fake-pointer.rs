//! A pointer for a headless compositor, for `dev/screenshot-bench.sh`.
//!
//! A nested headless sway has no input devices, so its seat has no pointer
//! capability and `swaymsg seat - cursor` moves a cursor no client hears.
//! This creates one through `zwlr_virtual_pointer_v1` and reads commands,
//! one per line, from stdin:
//!
//! ```text
//! move <x> <y>   absolute, in the logical coordinates of a <w>×<h> output
//! down | up      the left button
//! ```
//!
//! Run as `fake-pointer <w> <h>`. Lives here only because this crate already
//! links the wlr protocols.

use std::io::BufRead;

use wayland_client::protocol::{wl_pointer, wl_registry};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

#[derive(Default)]
struct State {
    manager: Option<ZwlrVirtualPointerManagerV1>,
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
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == "zwlr_virtual_pointer_manager_v1"
        {
            state.manager = Some(registry.bind(name, 1, qh, ()));
        }
    }
}

delegate_noop!(State: ignore ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ignore ZwlrVirtualPointerV1);

fn main() {
    let args: Vec<u32> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let [w, h] = args[..] else {
        eprintln!("usage: fake-pointer <width> <height>");
        std::process::exit(2);
    };
    let conn = Connection::connect_to_env().expect("wayland");
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut state = State::default();
    queue.roundtrip(&mut state).expect("roundtrip");
    let pointer = state
        .manager
        .as_ref()
        .expect("no zwlr_virtual_pointer_manager_v1")
        .create_virtual_pointer(None, &qh, ());
    queue.roundtrip(&mut state).expect("roundtrip");
    println!("ready");

    let epoch = std::time::Instant::now();
    const BTN_LEFT: u32 = 0x110;
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let time = epoch.elapsed().as_millis() as u32;
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["move", x, y] => {
                let (Ok(x), Ok(y)) = (x.parse::<u32>(), y.parse::<u32>()) else {
                    continue;
                };
                pointer.motion_absolute(time, x.min(w), y.min(h), w, h);
            }
            ["down"] => pointer.button(time, BTN_LEFT, wl_pointer::ButtonState::Pressed),
            ["up"] => pointer.button(time, BTN_LEFT, wl_pointer::ButtonState::Released),
            _ => continue,
        }
        pointer.frame();
        conn.flush().expect("flush");
    }
    pointer.destroy();
    let _ = queue.roundtrip(&mut state);
}
