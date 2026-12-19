//! An extra screen for a TV: a virtual sway output (`output`), sent
//! somewhere by a stream backend (`backend`), to a target found on the
//! network (`discovery`), in the panel process.
//!
//! One at a time. Starting makes the output and starts the backend on it,
//! on a worker; the output is removed again when the backend cannot start.
//! Stopping ends the stream and removes the output, on a worker (a cast
//! tells the TV first), and its workspaces move to the screens. A stream
//! that ends by itself (the TV went away, the encoder died, wayvnc exited)
//! is noticed within [`WATCH`] and stopped the same way, with the reason in
//! the view.
//!
//! What runs at rest: nothing without a session; with one, a check of the
//! stream every [`WATCH`]. The device list is one avahi browse, when the
//! Displays page is shown ([`search_if_stale`]).

pub mod backend;
pub mod channel;
mod children;
pub mod discovery;
pub mod fmp4;
pub mod hls;
pub mod http;
pub mod live;
pub mod output;

use std::cell::RefCell;
use std::time::{Duration, Instant};

use backend::{Stream, Target};
use discovery::Device;

use swaypplet_base_core::service::Observed;
use swaypplet_base_core::spawn::spawn_work;

/// How long a browse waits for avahi to list its cache.
const BROWSE_WAIT: Duration = Duration::from_secs(3);
/// A list younger than this is not searched again when the page is shown.
const FRESH: Duration = Duration::from_secs(30);
/// How often a running stream is checked.
const WATCH: Duration = Duration::from_secs(2);

/// What the section shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    /// The Cast devices with a screen, from the last search.
    pub devices: Vec<Device>,
    pub searching: bool,
    /// Starting or stopping: the buttons wait.
    pub busy: bool,
    pub session: Option<SessionView>,
    /// The last thing that went wrong, in words, until the next action.
    pub problem: Option<String>,
}

/// The extra screen that is on.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionView {
    /// Its sway output, HEADLESS-N.
    pub output: String,
    pub target: Target,
    /// The backend's name and where the stream can be seen.
    pub backend: &'static str,
    pub location: String,
}

struct Session {
    view: SessionView,
    stream: Box<dyn Stream>,
    watch: glib::SourceId,
}

thread_local! {
    static VIEW: Observed<View> = Observed::new(View::default());
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    static SEARCHED: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

/// Read the current view.
pub fn view() -> View {
    VIEW.with(|v| v.with(Clone::clone))
}

/// Run `cb` after every change, until the guard drops.
pub fn subscribe(cb: impl Fn() + 'static) -> swaypplet_base_core::service::Subscription {
    VIEW.with(|v| v.subscribe(cb))
}

/// Run `cb` with `owner` after every change, while `owner` lives.
pub fn watch<O: glib::prelude::IsA<glib::Object>>(owner: &O, cb: impl Fn(&O) + 'static) {
    VIEW.with(|v| v.watch(owner, cb));
}

/// Run `cb` after every change, for the rest of the process.
pub fn observe_forever(cb: impl Fn() + 'static) {
    VIEW.with(|v| v.connect_change_forever(cb));
}

/// Observers registered now.
pub fn slot_count() -> usize {
    VIEW.with(|v| v.slot_count())
}

fn edit(f: impl FnOnce(&mut View)) {
    let mut v = view();
    f(&mut v);
    VIEW.with(|o| o.set_if_changed(v));
}

/// Call once, in the panel process: stops the TV session and removes the
/// extra screen the panel before this one left (`backend::sweep`,
/// `output::sweep`). Its child processes died with it (`children`).
pub fn start() {
    spawn_work(
        || {
            backend::sweep();
            output::sweep();
        },
        |()| {},
    );
}

/// Search the network for Cast devices, unless the list is fresh or a
/// search runs.
pub fn search_if_stale() {
    let fresh = SEARCHED.with(|s| s.borrow().is_some_and(|t| t.elapsed() < FRESH));
    if !fresh {
        search();
    }
}

/// Search the network for Cast devices now.
pub fn search() {
    if view().searching {
        return;
    }
    SEARCHED.with(|s| *s.borrow_mut() = Some(Instant::now()));
    edit(|v| v.searching = true);
    spawn_work(
        || discovery::browse_blocking(BROWSE_WAIT),
        |found| {
            edit(|v| {
                v.searching = false;
                match found {
                    Ok(devices) => {
                        v.devices = devices.into_iter().filter(|d| d.video).collect();
                    }
                    Err(e) => {
                        log::info!("cast: {e}");
                        v.problem = Some(format!("Could not look for Cast devices: {e}"));
                    }
                }
            });
        },
    );
}

/// Make the extra screen and send it to `target`.
pub fn begin(target: Target) {
    let v = view();
    if v.busy || v.session.is_some() {
        return;
    }
    let Some(backend) = backend::for_target(&target) else {
        edit(|v| v.problem = Some("Nothing here can send to that device.".into()));
        return;
    };
    edit(|v| {
        v.busy = true;
        v.problem = None;
    });
    let for_worker = target.clone();
    // The profile on screen may say where the extra screen goes.
    let layout = swaypplet_displays::extra_layout().unwrap_or_default();
    spawn_work(
        move || {
            let name = output::create(&layout)?;
            match backend.start(&name, &for_worker) {
                Ok(stream) => Ok((name, stream)),
                Err(e) => {
                    if let Err(r) = output::remove(&name) {
                        log::warn!("cast: {r}");
                    }
                    Err(e)
                }
            }
        },
        move |result: Result<(String, Box<dyn Stream>), String>| match result {
            Ok((name, stream)) => {
                let view = SessionView {
                    output: name,
                    target,
                    backend: backend.name(),
                    location: stream.describe(),
                };
                let watch = glib::timeout_add_local(WATCH, watch_stream);
                SESSION.with(|s| {
                    *s.borrow_mut() = Some(Session {
                        view: view.clone(),
                        stream,
                        watch,
                    })
                });
                edit(|v| {
                    v.busy = false;
                    v.session = Some(view);
                });
            }
            Err(e) => {
                log::warn!("cast: {e}");
                edit(|v| {
                    v.busy = false;
                    v.problem = Some(e);
                });
            }
        },
    );
}

/// End the stream and remove the extra screen.
pub fn end() {
    end_with(None);
}

fn end_with(problem: Option<String>) {
    let Some(session) = SESSION.with(|s| s.borrow_mut().take()) else {
        return;
    };
    swaypplet_base_core::spawn::remove_source(session.watch);
    let mut stream = session.stream;
    let name = session.view.output.clone();
    edit(|v| {
        v.busy = true;
        v.problem = problem;
    });
    spawn_work(
        move || {
            stream.stop();
            output::remove(&name)
        },
        |result| {
            edit(|v| {
                v.busy = false;
                v.session = None;
                if let Err(e) = result {
                    log::warn!("cast: {e}");
                    v.problem.get_or_insert(e);
                }
            });
        },
    );
}

/// `swaypplet cast list`: every Cast device on the network, speakers too,
/// one per line: name, model, address and port, and whether it has a
/// screen, tab separated. No GTK.
pub fn cli(mut args: impl Iterator<Item = String>) {
    match args.next().as_deref() {
        Some("list") => match discovery::browse_blocking(BROWSE_WAIT) {
            Ok(devices) => {
                for d in devices {
                    let kind = match (d.video, d.group) {
                        (true, _) => "screen",
                        (false, true) => "group",
                        (false, false) => "audio",
                    };
                    println!(
                        "{}\t{}\t{}:{}\t{kind}",
                        d.name,
                        d.model.as_deref().unwrap_or("-"),
                        d.address,
                        d.port
                    );
                }
            }
            Err(e) => {
                eprintln!("swaypplet cast: {e}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!("usage: swaypplet cast list");
            std::process::exit(2);
        }
    }
}

fn watch_stream() -> glib::ControlFlow {
    let ended = SESSION.with(|s| match s.borrow_mut().as_mut() {
        Some(s) => (!s.stream.running()).then(|| {
            s.stream
                .why_ended()
                .unwrap_or_else(|| "The stream ended by itself.".into())
        }),
        None => Some(String::new()),
    });
    if let Some(why) = ended {
        // `end_with` removes this source; it is still running, so break
        // instead and let the removal find it gone.
        glib::idle_add_local_once(move || end_with((!why.is_empty()).then_some(why)));
        return glib::ControlFlow::Break;
    }
    glib::ControlFlow::Continue
}
