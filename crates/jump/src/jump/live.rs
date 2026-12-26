//! Live window pixels, over `ext-image-copy-capture-v1`: one worker for the
//! whole process, one capture for each window.
//!
//! A picture is a [`View`]: a window, or a piece of it, at the size it is
//! drawn. However many views a window has, and at whatever sizes, the
//! compositor copies it once per picture it draws, into one dmabuf, and the
//! worker averages that into each view's own small dmabuf, which GTK draws
//! one pixel to one (`gpu.rs`). Frames never touch the CPU.
//!
//! What is on screen plays at full speed, whatever its size. What saves work
//! is that nothing is done twice or for nobody:
//!
//! - The compositor answers a capture only when the window has drawn, so an
//!   idle window costs its first frame.
//! - A frame is asked for only when a picture has painted an earlier one
//!   (`pace.rs`). The screen's refresh is the most there is, and a picture
//!   nobody sees asks for nothing.
//! - A frame that looks as the last one did is not sent (`gpu::Drawn::Same`).
//! - Nothing here ticks. The worker sleeps on the compositor's socket and on
//!   a bell that the main thread rings; it wakes by itself only to try again
//!   what failed. It ends [`LINGER`] after the last view, and its connection
//!   and its GPU context with it.
//!
//! It is one thread with its own Wayland connection for the reason
//! `screenshot::capture` gives: the toplevel handles a capture source needs
//! only exist on the connection that bound the list.
//!
//! There is no CPU path. A window the compositor offers no dmabuf for, or a
//! session without a GPU context, gets no frames, and its picture keeps the
//! app icon it starts with (`card.rs`); the journal says why. A screenshot,
//! which wants the pixels in memory, is taken by `screenshot::capture`.

use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use wayland_client::protocol::{wl_buffer, wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self, ExtForeignToplevelHandleV1},
    ext_foreign_toplevel_list_v1::{self, ExtForeignToplevelListV1},
};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
    ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1},
    ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};

use super::gpu::{self, Gpu, GpuFrame};
use super::pace::{Bell, Gate, Permit};

/// One view's frame, averaged to the size its picture is drawn at.
pub struct Frame {
    /// The `foreign_toplevel_identifier` the compositor reports for the
    /// window.
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub buffer: GpuFrame,
    /// The [`View::number`] it is for.
    pub view: u64,
    /// Held until it is painted (`pace.rs`); more than one when frames were
    /// skipped on the way to the picture.
    pub permits: Vec<Permit>,
}

/// A piece of a window, as fractions of it: x, y, width, height in 0..=1.
pub type Crop = (f64, f64, f64, f64);

/// What a [`Want`]'s `id` starts with when it names a whole output by its
/// connector (`output:eDP-1`) instead of a window: the Displays tab's
/// pictures of each screen. Everything after the worker (the feed, the
/// pictures, the last-frame cache) keys by the id and needs no other case.
pub const OUTPUT: &str = "output:";

/// The [`Want`] id of output `connector`.
pub fn output_id(connector: &str) -> String {
    format!("{OUTPUT}{connector}")
}

/// One window, or one output (`output_id`), as one view shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    /// The `foreign_toplevel_identifier` the compositor reports for the
    /// window.
    pub id: String,
    /// Only this piece of it, cut from the full buffer before scaling, so a
    /// small piece stays as sharp as the window is.
    pub crop: Option<Crop>,
    /// The box its picture is drawn in, in device pixels. The frame is
    /// that box's size where the window's shape fills it, and contained in
    /// it otherwise, never larger than the window: GTK then draws it one
    /// pixel to one.
    pub size: (u32, u32),
}

/// A picture that is kept live: dropping it stops its frames.
///
/// The worker outlives what goes wrong under it. A window whose session
/// stops (it closed, or the compositor replaced its capture) is asked for
/// again with a growing delay, and found again when it comes back under the
/// same identifier; a lost connection is made again the same way. A picture
/// therefore never freezes because its capture died: it freezes only while
/// its window draws nothing.
pub struct View {
    number: u64,
}

impl View {
    /// Send every picture `want`'s window draws to `tx`, the first one at
    /// once, for as long as the ones before are painted.
    pub fn start(want: Want, tx: async_channel::Sender<Frame>) -> View {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        order(Order::Show { number, want, tx });
        View { number }
    }

    /// What its frames carry as [`Frame::view`].
    pub fn number(&self) -> u64 {
        self.number
    }
}

impl Drop for View {
    fn drop(&mut self) {
        order(Order::Forget(self.number));
    }
}

/// Several views with one receiver, for a card that has its own pictures.
pub struct Stream {
    _views: Vec<View>,
}

impl Stream {
    /// Every window of `wants`, each cut as it asks, until dropped.
    pub fn start_wants(wants: Vec<Want>, tx: async_channel::Sender<Frame>) -> Stream {
        Stream {
            _views: (wants.into_iter())
                .map(|want| View::start(want, tx.clone()))
                .collect(),
        }
    }
}

// ── The way to the worker ───────────────────────────────────────────────

enum Order {
    Show {
        number: u64,
        want: Want,
        tx: async_channel::Sender<Frame>,
    },
    Forget(u64),
}

struct Link {
    orders: mpsc::Sender<Order>,
    bell: Arc<Bell>,
}

/// The running worker, if one runs.
static WORKER: Mutex<Option<Link>> = Mutex::new(None);

/// Hand `order` to the worker, started for the first view.
fn order(order: Order) {
    let mut worker = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
    if worker.is_none() {
        if matches!(order, Order::Forget(_)) {
            return;
        }
        *worker = start_worker();
    }
    let Some(link) = &*worker else { return };
    match link.orders.send(order) {
        Ok(()) => link.bell.ring(),
        // It panicked. The next view starts another; the ones it had are
        // still pictures, which keep their last frame.
        Err(_) => {
            log::warn!("jump: the capture worker is gone");
            *worker = None;
        }
    }
}

fn start_worker() -> Option<Link> {
    let bell = Bell::new()
        .map_err(|e| log::warn!("jump: live capture bell: {e}"))
        .ok()?;
    let (orders, taken) = mpsc::channel();
    let ring = bell.clone();
    std::thread::Builder::new()
        .name("jump-live".into())
        .spawn(move || work(&taken, &ring))
        .map_err(|e| log::warn!("jump: live capture thread: {e}"))
        .ok()?;
    Some(Link { orders, bell })
}

/// How long the worker waits for another view before it ends. A panel
/// opened again within it has its first frame without a new connection and
/// GPU context.
const LINGER: Duration = Duration::from_secs(10);
/// How long a window stays captured without a view: a list rebuilt on a
/// keystroke lets its views go and starts them again at once.
const GRACE: Duration = Duration::from_millis(500);
/// The first delay before a stopped window, or a lost connection, is tried
/// again, and the longest one: each failure in a row doubles it.
const RESTART_MIN: Duration = Duration::from_millis(100);
const RESTART_MAX: Duration = Duration::from_secs(5);
/// How long a frame goes unanswered before the capture is made anew. Sway
/// answers a frame only on new damage, and has been seen to stop answering
/// one for a window that went on drawing. A new session gets the window's
/// current frame at once, so one that was stuck catches up. A window that
/// was only idle has then cost one frame, so each time that is all that
/// came the wait doubles, to the longest.
const STALL: Duration = Duration::from_secs(10);
const STALL_MAX: Duration = Duration::from_secs(600);
/// A window that drew at least this often was drawing steadily, and one that
/// then falls silent for this long is looked at again at once ([`hush`]).
///
/// Sway answers a copy only when the window draws, and a window out of sight
/// is told to draw only by a copy that is answered. A video whose workspace
/// is left in the middle of a refresh waits for a word that never comes; the
/// first copy of a new session is always answered, and breaks the tie. One
/// that only paused has cost that one copy.
const STEADY: Duration = Duration::from_millis(100);
/// Pictures one session must have brought before their pace counts. The
/// first few of a new one may come close together for a window at rest, and
/// that window must not be looked at again and again.
const STEADY_AFTER: u32 = 5;

/// How long a new session may take to send its first frame. Sway answers a
/// new session at once, so a longer wait means the window was not asked to
/// draw (seen on a hidden workspace: 10 s of nothing, and the window drew
/// again the moment the session was reopened). The session is reopened
/// instead of waited on, up to [`FIRST_FRAME_TRIES`] times in a row.
const FIRST_FRAME: Duration = Duration::from_millis(1500);
const FIRST_FRAME_TRIES: u32 = 6;
/// How soon a frame that found every output buffer on screen tries again:
/// GTK lets one go after its next render, well within a refresh.
const SLOT_RETRY: Duration = Duration::from_millis(4);
/// How long after a failed copy the next one is asked for.
const FAILED_RETRY: Duration = Duration::from_millis(100);

/// How long a window that drew `pace` apart may be silent before that is
/// looked at. `None` for one that draws now and then, whose silence is
/// nothing special.
fn hush(pace: Option<Duration>) -> Option<Duration> {
    pace.filter(|p| *p <= STEADY).map(|p| (p * 3).max(STEADY))
}

/// The delay after `d` when the retry after `d` failed too.
fn next_backoff(d: Duration) -> Duration {
    (d * 2).clamp(RESTART_MIN, RESTART_MAX)
}

/// The worker's GPU context, if it has one.
enum GpuState {
    /// The context could not be made.
    Off,
    /// Not needed yet.
    Untried,
    On(Rc<Gpu>),
}

impl GpuState {
    /// The context for the compositor's dmabuf device `dev`, made on first
    /// use.
    fn for_device(&mut self, dev: u64) -> Option<Rc<Gpu>> {
        if matches!(self, GpuState::Untried) {
            *self = match Gpu::open(dev) {
                Ok(g) => GpuState::On(Rc::new(g)),
                Err(e) => {
                    log::info!("jump: no gpu frames: {e}");
                    GpuState::Off
                }
            };
        }
        match self {
            GpuState::On(g) if g.serves(dev) => Some(g.clone()),
            _ => None,
        }
    }
}

// ── The worker ──────────────────────────────────────────────────────────

/// A view, on the worker's side.
struct Shown {
    number: u64,
    want: Want,
    tx: async_channel::Sender<Frame>,
    gate: Arc<Gate>,
    /// The buffers its frames are averaged into, and the context they are
    /// of, from its first frame on.
    out: gpu::Pool,
    gpu: Option<Rc<Gpu>>,
    /// The window's captured picture is newer than what this view was sent.
    behind: bool,
}

impl Drop for Shown {
    fn drop(&mut self) {
        if let Some(gpu) = &self.gpu {
            gpu.release_pool(&mut self.out);
        }
    }
}

/// What the worker keeps while connections come and go.
struct Desk<'a> {
    orders: &'a mpsc::Receiver<Order>,
    bell: &'a Arc<Bell>,
    views: Vec<Shown>,
    /// When the last view went; `None` while there is one.
    empty_since: Option<Instant>,
}

impl Desk<'_> {
    /// Take what the main thread asked for since the last pass.
    fn take_orders(&mut self) {
        self.bell.hush();
        while let Ok(order) = self.orders.try_recv() {
            match order {
                Order::Show { number, want, tx } => self.views.push(Shown {
                    number,
                    want,
                    tx,
                    gate: Gate::new(self.bell.clone()),
                    out: gpu::Pool::default(),
                    gpu: None,
                    behind: true,
                }),
                Order::Forget(number) => self.views.retain(|v| v.number != number),
            }
        }
        self.views.retain(|v| !v.tx.is_closed());
        if self.views.is_empty() {
            self.empty_since.get_or_insert_with(Instant::now);
        } else {
            self.empty_since = None;
        }
    }

    /// When the worker ends, if no view comes.
    fn ends(&self) -> Option<Instant> {
        self.empty_since.map(|t| t + LINGER)
    }

    /// End the worker, unless a view was ordered this instant.
    fn end(&mut self) -> bool {
        let mut worker = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
        self.take_orders();
        if self.views.is_empty() {
            *worker = None;
        }
        self.views.is_empty()
    }
}

fn work(orders: &mpsc::Receiver<Order>, bell: &Arc<Bell>) {
    log::info!("jump: capture worker start");
    let mut desk = Desk {
        orders,
        bell,
        views: Vec::new(),
        empty_since: None,
    };
    // Made on the first dmabuf device the compositor names, and kept across
    // reconnects: the context belongs to this thread.
    let mut gpu = GpuState::Untried;
    let mut backoff = RESTART_MIN;
    loop {
        let started = Instant::now();
        match run(&mut desk, &mut gpu) {
            Ok(()) => break,
            // Every time: the backoff below spaces them out to one in 5 s at
            // most, and a picture that froze needs the reason in the journal.
            Err(e) => log::info!("jump: capture: {e}; again in {backoff:?}"),
        }
        if started.elapsed() > Duration::from_secs(10) {
            backoff = RESTART_MIN;
        }
        let until = Instant::now() + backoff;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            wait(bell.fd(), None, Some(left));
            desk.take_orders();
        }
        backoff = next_backoff(backoff);
        if desk.views.is_empty() && desk.end() {
            break;
        }
    }
    log::info!("jump: capture worker end");
}

/// Serve the desk's views over one connection, until there are none left to
/// serve or the connection fails.
fn run(desk: &mut Desk, gpu: &mut GpuState) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("wayland connect: {e}"))?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());

    let mut state = State::default();
    // The first round trip brings the globals, the second the toplevels'
    // `identifier` events.
    for _ in 0..2 {
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("wayland roundtrip: {e}"))?;
    }
    let globals = Globals {
        manager: state
            .manager
            .clone()
            .ok_or("compositor does not advertise ext-image-copy-capture-v1")?,
        // Each kind of source is needed only by the views of that kind; one
        // the compositor lacks leaves those without frames, said once.
        toplevel_sources: state.toplevel_sources.clone(),
        output_sources: state.output_sources.clone(),
        dmabuf: state
            .dmabuf
            .clone()
            .ok_or("compositor does not advertise zwp_linux_dmabuf_v1 3")?,
    };

    let result = loop {
        desk.take_orders();
        let now = Instant::now();
        state.follow(&desk.views, now);
        // Nothing left to do by itself: the socket and the bell say when.
        let mut wake: Option<Instant> = None;
        let mut by = |t: Instant| wake = Some(wake.map_or(t, |w| w.min(t)));
        if let Some(end) = desk.ends() {
            if now >= end && desk.end() {
                break Ok(());
            }
            by(end);
        }
        // A toplevel came or went since the last pass: a window waiting for
        // its identifier looks again now instead of after its delay.
        let toplevels_changed = std::mem::take(&mut state.toplevels_changed);
        let (toplevels, outputs) = (&state.toplevels, &state.outputs);
        for s in &mut state.sources {
            if let Some(since) = s.spare_since {
                by(since + GRACE);
            }
            if s.capture.is_none() && (now >= s.retry_at || toplevels_changed) {
                match globals.source(&s.id, toplevels, outputs, &qh) {
                    Ok(source) => s.open(&globals.manager, source, &qh, now),
                    Err(why) => s.missing(why),
                }
            }
            s.reopen_if_stuck(now);
            if s.take_picture() {
                for v in desk.views.iter_mut().filter(|v| v.want.id == s.id) {
                    v.behind = true;
                }
            }
            let mut wanted = false;
            for v in desk.views.iter_mut().filter(|v| v.want.id == s.id) {
                if v.behind && s.complete && v.gate.open() {
                    match s.send(v) {
                        Sent::Done => v.behind = false,
                        // Every output buffer is still GTK's. The picture
                        // stays in the capture buffer and goes out when one
                        // is free.
                        Sent::Busy => by(now + SLOT_RETRY),
                    }
                }
                // A view that has not painted what it was sent asks for no
                // more; its gate rings when it has.
                wanted |= (!v.behind || !s.complete) && v.gate.open();
            }
            if wanted {
                s.ask(gpu, &globals.dmabuf, &qh, now);
            }
            if let Some(at) = s.next_try(now) {
                by(at);
            }
        }
        let timeout = wake.map(|w| w.saturating_duration_since(Instant::now()));
        if let Err(e) = dispatch(&conn, &mut queue, &mut state, desk.bell, timeout) {
            break Err(e);
        }
    };

    // The captures first, and the compositor's word that it has let go of
    // them: a copy it still had to start would find the buffer freed under
    // it, or keep it busy (`Gpu::release_capture`).
    let mut sources = std::mem::take(&mut state.sources);
    for s in &mut sources {
        s.stop();
    }
    if result.is_ok() {
        let _ = queue.roundtrip(&mut state);
    }
    drop(sources);
    let _ = conn.flush();
    result
}

/// What a capture is made from.
struct Globals {
    manager: ExtImageCopyCaptureManagerV1,
    toplevel_sources: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
    output_sources: Option<ExtOutputImageCaptureSourceManagerV1>,
    dmabuf: ZwpLinuxDmabufV1,
}

impl Globals {
    fn source(
        &self,
        id: &str,
        toplevels: &[(ExtForeignToplevelHandleV1, Option<String>)],
        outputs: &[(u32, wl_output::WlOutput, Option<String>)],
        qh: &QueueHandle<State>,
    ) -> Result<ExtImageCaptureSourceV1, &'static str> {
        if let Some(connector) = id.strip_prefix(OUTPUT) {
            let sources = (self.output_sources.as_ref())
                .ok_or("compositor does not advertise ext-output-image-capture-source-v1")?;
            let (_, output, _) = (outputs.iter())
                .find(|(_, _, name)| name.as_deref() == Some(connector))
                .ok_or("no such output yet")?;
            return Ok(sources.create_source(output, qh, ()));
        }
        let sources = self
            .toplevel_sources
            .as_ref()
            .ok_or("compositor does not advertise ext-foreign-toplevel-image-capture-source-v1")?;
        let (handle, _) = (toplevels.iter())
            .find(|(_, ident)| ident.as_deref() == Some(id))
            .ok_or("no such window yet")?;
        Ok(sources.create_source(handle, qh, ()))
    }
}

/// Flush, then read and dispatch what comes until the bell rings or
/// `timeout` has gone; without one, for as long as it takes.
fn dispatch(
    conn: &Connection,
    queue: &mut wayland_client::EventQueue<State>,
    state: &mut State,
    bell: &Bell,
    timeout: Option<Duration>,
) -> Result<(), String> {
    let failed = |e| format!("wayland dispatch: {e}");
    let had = queue.dispatch_pending(state).map_err(failed)?;
    conn.flush().map_err(|e| format!("wayland flush: {e}"))?;
    // What was already here may be what the caller waits for.
    if had > 0 {
        return Ok(());
    }
    let Some(guard) = conn.prepare_read() else {
        return Ok(());
    };
    let fd = std::os::fd::AsRawFd::as_raw_fd(&guard.connection_fd());
    if wait(bell.fd(), Some(fd), timeout) {
        guard.read().map_err(|e| format!("wayland read: {e}"))?;
        queue.dispatch_pending(state).map_err(failed)?;
    }
    Ok(())
}

/// Sleep until the bell or the socket has something, or `timeout` has gone.
/// Whether the socket has.
fn wait(bell: i32, socket: Option<i32>, timeout: Option<Duration>) -> bool {
    let fd = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // A negative descriptor is passed over.
    let mut fds = [fd(socket.unwrap_or(-1)), fd(bell)];
    // Rounded up: a wake just before the time would only sleep again.
    let millis = timeout.map_or(-1, |t| {
        t.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32
    });
    // SAFETY: two initialised pollfds, for the length of the call.
    let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, millis) };
    // Interrupted reads as nothing: the caller looks again.
    n > 0 && fds[0].revents != 0
}

/// The pixels of `crop` in a `w` by `h` buffer, as x, y, width, height;
/// the whole buffer without one. At least one pixel each way.
fn region(crop: Option<Crop>, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let Some((fx, fy, fw, fh)) = crop else {
        return (0, 0, w, h);
    };
    let (wf, hf) = (f64::from(w), f64::from(h));
    let x = ((fx * wf).round() as u32).min(w.saturating_sub(1));
    let y = ((fy * hf).round() as u32).min(h.saturating_sub(1));
    let rw = ((fw * wf).round() as u32).clamp(1, w - x);
    let rh = ((fh * hf).round() as u32).clamp(1, h - y);
    (x, y, rw, rh)
}

/// The size a `w` by `h` region is sent at to be drawn contained in a
/// `bw` by `bh` box, never larger than it is.
pub(super) fn out_size(w: u32, h: u32, (bw, bh): (u32, u32)) -> (u32, u32) {
    let s = (f64::from(bw) / f64::from(w.max(1)))
        .min(f64::from(bh) / f64::from(h.max(1)))
        .min(1.0);
    let px = |v: u32| ((f64::from(v) * s).round() as u32).max(1);
    (px(w), px(h))
}

// ── Per-window state ────────────────────────────────────────────────────

/// What the compositor can copy a window into: its size, and the dmabuf
/// format the shader reads that it offered, on its device.
#[derive(Clone, Debug, PartialEq)]
struct Constraints {
    width: u32,
    height: u32,
    /// The device number of sway's render node.
    device: u64,
    fourcc: u32,
    modifiers: Vec<u64>,
}

/// What became of a view's frame.
enum Sent {
    /// Sent, or nothing to send: it looks as the last one, or it failed,
    /// which is logged, and the next one tries again.
    Done,
    /// Every output buffer is still on screen; try the same picture again.
    Busy,
}

/// A window's dmabuf, which the compositor copies it into on the GPU.
struct Buffer {
    gpu: Rc<Gpu>,
    capture: Option<gpu::CaptureBuffer>,
    buffer: wl_buffer::WlBuffer,
}

impl Buffer {
    fn new(
        gpu: Rc<Gpu>,
        dmabuf: &ZwpLinuxDmabufV1,
        c: &Constraints,
        qh: &QueueHandle<State>,
    ) -> Result<Buffer, String> {
        let capture = gpu.capture_buffer(c.width, c.height, c.fourcc, &c.modifiers)?;
        // The modifier decides the cost: a linear buffer took the shader
        // 2.2 ms a frame at 2x, Intel's Tile4 0.6 ms (gpu.rs, the bench).
        log::info!(
            "jump: capture dmabuf {}x{} {:#x} modifier {:#x}",
            c.width,
            c.height,
            c.fourcc,
            capture.modifier
        );
        let params = dmabuf.create_params(qh, ());
        for (plane, (fd, offset, stride)) in capture.planes().enumerate() {
            params.add(
                fd,
                plane as u32,
                offset,
                stride,
                (capture.modifier >> 32) as u32,
                capture.modifier as u32,
            );
        }
        let buffer = params.create_immed(
            c.width as i32,
            c.height as i32,
            c.fourcc,
            zwp_linux_buffer_params_v1::Flags::empty(),
            qh,
            (),
        );
        params.destroy();
        Ok(Buffer {
            gpu,
            capture: Some(capture),
            buffer,
        })
    }

    fn size(&self) -> (u32, u32) {
        self.capture
            .as_ref()
            .map_or((0, 0), |c| (c.width, c.height))
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        if let Some(capture) = self.capture.take() {
            self.gpu.release_capture(capture);
        }
    }
}

/// A window, or an output, that some view shows, and its capture.
struct Source {
    id: String,
    /// What its proxies' events carry, with `generation`.
    key: u64,
    /// The capture source and session while it is captured; `None` until
    /// its toplevel is found, and again after it stopped.
    capture: Option<(ExtImageCaptureSourceV1, ExtImageCopyCaptureSessionV1)>,
    /// Bumped whenever the capture is let go. Its session's and frames'
    /// events carry the number they were made under, and an event from an
    /// older one is ignored rather than landing on the new capture.
    generation: u32,
    /// When the last view of it went; `None` while there is one.
    spare_since: Option<Instant>,
    /// When to look for the toplevel again, while `capture` is `None`.
    retry_at: Instant,
    /// The delay after the next failed try; back to the start on a frame.
    backoff: Duration,
    /// That it was not found is in the journal.
    said_missing: bool,
    pending_size: Option<(u32, u32)>,
    pending_device: Option<u64>,
    /// Every dmabuf format offered in this round, with its modifiers.
    pending_dmabuf: Vec<(u32, Vec<u64>)>,
    constraints: Option<Constraints>,
    /// Why it has no buffer, once that was said; cleared by new constraints.
    no_buffer: Option<String>,
    buffer: Option<Buffer>,
    /// `buffer` holds a whole picture.
    complete: bool,
    /// The copy in flight, if any. One at a time.
    frame: Option<ExtImageCopyCaptureFrameV1>,
    /// Set when the copy in flight turned `ready`, until the loop takes it.
    ready: bool,
    /// When the session was opened, for the first-frame deadline.
    opened: Instant,
    /// Copies since the session opened, to [`STEADY_AFTER`].
    frames: u32,
    /// Sessions reopened in a row for want of a first frame.
    reopens: u32,
    /// When the copy in flight was asked for.
    asked: Instant,
    /// Not before this: a failed copy is not asked again at once.
    ask_at: Instant,
    /// How long that may go unanswered ([`STALL`]).
    stall: Duration,
    /// When this session's last picture came, and how long after the one
    /// before it.
    came: Option<Instant>,
    pace: Option<Duration>,
}

impl Source {
    fn new(id: String, key: u64, now: Instant) -> Source {
        Source {
            id,
            key,
            capture: None,
            generation: 0,
            spare_since: None,
            retry_at: now,
            backoff: RESTART_MIN,
            said_missing: false,
            pending_size: None,
            pending_device: None,
            pending_dmabuf: Vec::new(),
            constraints: None,
            no_buffer: None,
            buffer: None,
            complete: false,
            frame: None,
            ready: false,
            opened: now,
            frames: 0,
            reopens: 0,
            asked: now,
            ask_at: now,
            stall: STALL,
            came: None,
            pace: None,
        }
    }

    fn open(
        &mut self,
        manager: &ExtImageCopyCaptureManagerV1,
        source: ExtImageCaptureSourceV1,
        qh: &QueueHandle<State>,
        now: Instant,
    ) {
        let session = manager.create_session(
            &source,
            ext_image_copy_capture_manager_v1::Options::empty(),
            qh,
            (self.key, self.generation),
        );
        self.capture = Some((source, session));
        self.opened = now;
        self.said_missing = false;
        log::info!("jump: capture {}: session open", self.id);
    }

    /// Its toplevel or output is not there. Nothing to try again until one
    /// comes, which the compositor says.
    fn missing(&mut self, why: &str) {
        if !std::mem::replace(&mut self.said_missing, true) {
            log::info!("jump: capture {}: {why}", self.id);
        }
        self.retry_at = Instant::now() + STALL_MAX;
    }

    /// [`hush`], for a window. A screen is never out of its own sight.
    fn hush(&self) -> Option<Duration> {
        hush(self.pace).filter(|_| !self.id.starts_with(OUTPUT))
    }

    /// When the copy in flight counts as stuck. None in flight is this
    /// side's to end, not the compositor's.
    fn stuck_at(&self) -> Option<Instant> {
        self.frame.as_ref()?;
        if self.frames == 0 && self.reopens < FIRST_FRAME_TRIES {
            return Some(self.opened.max(self.asked) + FIRST_FRAME);
        }
        Some(self.asked + self.hush().unwrap_or(self.stall))
    }

    /// Make the capture anew when its frame has gone unanswered too long.
    fn reopen_if_stuck(&mut self, now: Instant) {
        if self.stuck_at().is_none_or(|t| now < t) {
            return;
        }
        if self.frames == 0 {
            self.reopens += 1;
        }
        if self.hush().is_none() {
            self.stall = (self.stall * 2).min(STALL_MAX);
        }
        log::info!(
            "jump: capture {}: no frame for {:?}; reopen",
            self.id,
            now.saturating_duration_since(self.asked)
        );
        // What it showed stays: the views have it, and the new session's
        // first frame is not sent when it looks the same.
        self.release();
        self.retry_at = now;
    }

    /// When this has something to do without being told: open again, ask
    /// again, or find itself stuck.
    fn next_try(&self, now: Instant) -> Option<Instant> {
        if self.capture.is_none() {
            return Some(self.retry_at);
        }
        let ask = (self.frame.is_none() && self.ask_at > now).then_some(self.ask_at);
        self.stuck_at().into_iter().chain(ask).min()
    }

    /// Whether a new picture came since the last call.
    fn take_picture(&mut self) -> bool {
        let new = std::mem::take(&mut self.ready) && self.buffer.is_some();
        self.complete |= new;
        new
    }

    /// Average the captured picture to what `view` shows, and send it.
    fn send(&self, view: &mut Shown) -> Sent {
        let Some((buffer, capture)) =
            (self.buffer.as_ref()).and_then(|b| Some((b, b.capture.as_ref()?)))
        else {
            return Sent::Done;
        };
        let cut = region(view.want.crop, capture.width, capture.height);
        let size = out_size(cut.2, cut.3, view.want.size);
        view.gpu.get_or_insert_with(|| buffer.gpu.clone());
        match buffer.gpu.downscale(capture, cut, size, &mut view.out) {
            Ok(gpu::Drawn::Frame(buffer)) => {
                let frame = Frame {
                    id: self.id.clone(),
                    width: size.0,
                    height: size.1,
                    buffer,
                    view: view.number,
                    permits: vec![view.gate.take()],
                };
                // A closed receiver is swept up on the next pass.
                let _ = view.tx.try_send(frame);
                Sent::Done
            }
            Ok(gpu::Drawn::Same) => {
                log::debug!(target: "posture::feed", "same {}", self.id);
                Sent::Done
            }
            Ok(gpu::Drawn::Busy) => Sent::Busy,
            Err(e) => {
                log::info!("jump: capture {}: gpu frame: {e}", self.id);
                Sent::Done
            }
        }
    }

    /// Ask for the window's next picture, unless one is on its way.
    fn ask(
        &mut self,
        gpu: &mut GpuState,
        dmabuf: &ZwpLinuxDmabufV1,
        qh: &QueueHandle<State>,
        now: Instant,
    ) {
        if self.frame.is_some() || now < self.ask_at {
            return;
        }
        let Some((_, session)) = &self.capture else {
            return;
        };
        if let Some(until) = gpu::refused_until() {
            self.ask_at = until;
            return;
        }
        if self.buffer.is_none() {
            let Some(c) = &self.constraints else {
                return;
            };
            if self.no_buffer.is_some() {
                return;
            }
            let made = match gpu.for_device(c.device) {
                Some(g) => Buffer::new(g, dmabuf, c, qh),
                None => Err("no gpu context on the compositor's device".into()),
            };
            match made {
                Ok(b) => self.buffer = Some(b),
                // Said once; the picture keeps its icon until the
                // compositor sends new constraints.
                Err(e) => {
                    log::info!("jump: capture {}: no frames: {e}", self.id);
                    self.no_buffer = Some(e);
                }
            }
        }
        let Some(buffer) = &self.buffer else {
            return;
        };
        let frame = session.create_frame(qh, (self.key, self.generation));
        let (width, height) = buffer.size();
        frame.attach_buffer(&buffer.buffer);
        frame.damage_buffer(0, 0, width as i32, height as i32);
        frame.capture();
        self.frame = Some(frame);
        self.asked = now;
    }

    /// End the capture, keeping the buffer it copies into.
    fn stop(&mut self) {
        if let Some(frame) = self.frame.take() {
            frame.destroy();
        }
        if let Some((source, session)) = self.capture.take() {
            session.destroy();
            source.destroy();
        }
    }

    /// Let go of the capture and everything made for it.
    fn release(&mut self) {
        self.stop();
        self.buffer = None;
        self.complete = false;
        self.constraints = None;
        self.pending_size = None;
        self.pending_device = None;
        self.pending_dmabuf.clear();
        self.no_buffer = None;
        self.ready = false;
        self.frames = 0;
        self.came = None;
        self.pace = None;
        self.generation = self.generation.wrapping_add(1);
    }

    /// The compositor stopped the capture: the window closed, or it let go
    /// of what it captured from. Try again after the delay; a window that
    /// is still there, or back under the same identifier, picks up.
    fn stopped(&mut self) {
        log::info!(
            "jump: capture {}: stopped by the compositor; again in {:?}",
            self.id,
            self.backoff
        );
        self.release();
        self.retry_at = Instant::now() + self.backoff;
        self.backoff = next_backoff(self.backoff);
    }
}

#[derive(Default)]
struct State {
    manager: Option<ExtImageCopyCaptureManagerV1>,
    toplevel_sources: Option<ExtForeignToplevelImageCaptureSourceManagerV1>,
    output_sources: Option<ExtOutputImageCaptureSourceManagerV1>,
    /// Every output: its global's name, the proxy, and its connector once
    /// `wl_output` v4 sent it.
    outputs: Vec<(u32, wl_output::WlOutput, Option<String>)>,
    dmabuf: Option<ZwpLinuxDmabufV1>,
    toplevels: Vec<(ExtForeignToplevelHandleV1, Option<String>)>,
    /// A toplevel was named or closed since the loop last looked.
    toplevels_changed: bool,
    sources: Vec<Source>,
    /// The next [`Source::key`].
    next: u64,
}

impl State {
    /// One source for every window the views show, and none for long that
    /// no view does.
    fn follow(&mut self, views: &[Shown], now: Instant) {
        for v in views {
            if !self.sources.iter().any(|s| s.id == v.want.id) {
                let source = Source::new(v.want.id.clone(), self.next, now);
                self.next += 1;
                self.sources.push(source);
            }
        }
        self.sources.retain_mut(|s| {
            if views.iter().any(|v| v.want.id == s.id) {
                s.spare_since = None;
                return true;
            }
            let keep = now < *s.spare_since.get_or_insert(now) + GRACE;
            if !keep {
                s.stop();
            }
            keep
        });
    }

    /// The source an event is for: the one with `key`, while its capture is
    /// still the one of `generation`.
    fn current(&mut self, (key, generation): (u64, u32)) -> Option<&mut Source> {
        (self.sources.iter_mut())
            .find(|s| s.key == key && s.generation == generation && s.capture.is_some())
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
        let (name, interface, version) = match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => (name, interface, version),
            // An output unplugged: its sessions stop by themselves, and it
            // must not be captured again.
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(i) = state.outputs.iter().position(|(n, _, _)| *n == name) {
                    let (_, output, _) = state.outputs.remove(i);
                    output.release();
                }
                return;
            }
            _ => return,
        };
        match interface.as_str() {
            "ext_image_copy_capture_manager_v1" => {
                state.manager = Some(registry.bind(name, 1, qh, ()));
            }
            "ext_foreign_toplevel_image_capture_source_manager_v1" => {
                state.toplevel_sources = Some(registry.bind(name, 1, qh, ()));
            }
            "ext_foreign_toplevel_list_v1" => {
                let _: ExtForeignToplevelListV1 = registry.bind(name, 1, qh, ());
            }
            "ext_output_image_capture_source_manager_v1" => {
                state.output_sources = Some(registry.bind(name, 1, qh, ()));
            }
            // Version 4 for `name`, the connector an output want names.
            "wl_output" if version >= 4 => {
                let output: wl_output::WlOutput = registry.bind(name, 4, qh, ());
                state.outputs.push((name, output, None));
            }
            // Version 3 has `create_immed`; the formats come from the
            // capture session, not from this global.
            "zwp_linux_dmabuf_v1" if version >= 3 => {
                state.dmabuf = Some(registry.bind(name, 3, qh, ()));
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, (u64, u32)> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        of: &(u64, u32),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event;
        let Some(s) = state.current(*of) else {
            return;
        };
        match event {
            Event::BufferSize { width, height } => s.pending_size = Some((width, height)),
            Event::DmabufDevice { device } => {
                s.pending_device = device
                    .get(..8)
                    .and_then(|b| b.try_into().ok())
                    .map(u64::from_ne_bytes);
            }
            Event::DmabufFormat { format, modifiers } => {
                let modifiers = modifiers
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|b| u64::from_ne_bytes(*b))
                    .collect();
                s.pending_dmabuf.push((format, modifiers));
            }
            Event::Done => {
                // Alpha over none (gpu::rank), so a translucent window keeps
                // its transparency where the compositor offers a format with it.
                let best = std::mem::take(&mut s.pending_dmabuf)
                    .into_iter()
                    .filter_map(|(f, m)| gpu::rank(f).map(|r| (r, f, m)))
                    .min_by_key(|(r, _, _)| *r);
                if let (Some((width, height)), Some(device), Some((_, fourcc, modifiers))) =
                    (s.pending_size, s.pending_device, best)
                {
                    let next = Constraints {
                        width,
                        height,
                        device,
                        fourcc,
                        modifiers,
                    };
                    // A resized window: the old buffer no longer fits. The
                    // loop builds a new one before the next frame. A frame
                    // in flight in the old one fails with
                    // `buffer_constraints` and is asked again.
                    if s.constraints.as_ref() != Some(&next) {
                        log::info!(
                            "jump: capture {}: buffer {width}x{height} {fourcc:#x}, {} modifiers",
                            s.id,
                            next.modifiers.len()
                        );
                        s.buffer = None;
                        s.no_buffer = None;
                        // The new one holds nothing yet.
                        s.complete = false;
                        s.ready = false;
                    }
                    s.constraints = Some(next);
                }
                s.pending_size = None;
                s.pending_device = None;
                s.pending_dmabuf.clear();
            }
            Event::Stopped => s.stopped(),
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, (u64, u32)> for State {
    fn event(
        state: &mut Self,
        frame: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        of: &(u64, u32),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_frame_v1::{Event, FailureReason};
        // Without one it is a late event: `release` destroyed the frame.
        let Some(s) = state.current(*of) else {
            return;
        };
        match event {
            Event::Ready => {
                frame.destroy();
                s.frame = None;
                s.ready = true;
                // One line per copy the compositor made, for dev/live-bench.sh.
                log::debug!(target: "posture::feed", "copy {}", s.id);
                s.frames = (s.frames + 1).min(STEADY_AFTER);
                let now = Instant::now();
                let last = s.came.replace(now);
                s.pace = (last.filter(|_| s.frames == STEADY_AFTER))
                    .map(|t| now.saturating_duration_since(t));
                // One that came by itself: the window draws, and the capture
                // hears of it.
                if s.frames > 1 {
                    s.stall = STALL;
                }
                s.reopens = 0;
                s.backoff = RESTART_MIN;
            }
            Event::Failed { reason } => {
                frame.destroy();
                s.frame = None;
                log::info!("jump: capture {}: frame failed: {reason:?}", s.id);
                match reason.into_result() {
                    // New constraints come before this; the `done` that
                    // closed them dropped the buffer.
                    Ok(FailureReason::BufferConstraints) => {}
                    Ok(FailureReason::Stopped) => s.stopped(),
                    // Nothing paces the next try but this: without it a
                    // copy that keeps failing is asked for in a tight loop.
                    _ => s.ask_at = Instant::now() + FAILED_RETRY,
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtForeignToplevelListV1,
        event: ext_foreign_toplevel_list_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } = event {
            state.toplevels.push((toplevel, None));
        }
    }

    wayland_client::event_created_child!(State, ExtForeignToplevelListV1, [
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &ExtForeignToplevelHandleV1,
        event: ext_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_foreign_toplevel_handle_v1::Event::Identifier { identifier } => {
                if let Some(slot) = state
                    .toplevels
                    .iter_mut()
                    .find(|(h, _)| h.id() == handle.id())
                {
                    slot.1 = Some(identifier);
                    state.toplevels_changed = true;
                }
            }
            // A closed toplevel is gone for good; its handle is only ours
            // to free.
            ext_foreign_toplevel_handle_v1::Event::Closed => {
                state.toplevels.retain(|(h, _)| h.id() != handle.id());
                handle.destroy();
                state.toplevels_changed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(slot) = state
                .outputs
                .iter_mut()
                .find(|(_, o, _)| o.id() == output.id())
        {
            slot.2 = Some(name);
            state.toplevels_changed = true;
        }
    }
}

delegate_noop!(State: ignore ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ignore ExtImageCopyCaptureManagerV1);
delegate_noop!(State: ignore ExtForeignToplevelImageCaptureSourceManagerV1);
delegate_noop!(State: ignore ExtImageCaptureSourceV1);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore ZwpLinuxDmabufV1);
delegate_noop!(State: ignore ZwpLinuxBufferParamsV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_that_drew_steadily_is_looked_at_when_it_falls_silent() {
        let ms = Duration::from_millis;
        assert_eq!(hush(None), None);
        // A clock's second hand.
        assert_eq!(hush(Some(ms(1000))), None);
        // A video at 60, and one at 24: three pictures, 100 ms at least.
        assert_eq!(hush(Some(ms(16))), Some(ms(100)));
        assert_eq!(hush(Some(ms(42))), Some(ms(126)));
    }

    #[test]
    fn restarts_back_off_to_a_ceiling() {
        let mut d = RESTART_MIN;
        let mut seen = vec![d];
        for _ in 0..10 {
            d = next_backoff(d);
            seen.push(d);
        }
        assert_eq!(seen[1], RESTART_MIN * 2);
        assert!(seen.windows(2).all(|w| w[1] >= w[0]));
        assert_eq!(*seen.last().unwrap(), RESTART_MAX);
    }

    #[test]
    fn a_frame_is_sent_at_the_size_it_is_drawn() {
        // A 700x870 window drawn in a 200x245 box: height binds.
        assert_eq!(out_size(700, 870, (200, 245)), (197, 245));
        // Wide in a tall box: width binds.
        assert_eq!(out_size(2880, 1800, (800, 800)), (800, 500));
        // Smaller than the box: never scaled up.
        assert_eq!(out_size(100, 60, (400, 250)), (100, 60));
    }

    #[test]
    fn a_crop_in_fractions_becomes_buffer_pixels() {
        // A 2x buffer of a 1440x900 window: the fractions do not care.
        assert_eq!(
            region(Some((0.25, 0.5, 0.5, 0.25)), 2880, 1800),
            (720, 900, 1440, 450)
        );
        assert_eq!(region(None, 2880, 1800), (0, 0, 2880, 1800));
        // A crop running off the edge keeps at least a pixel, and stays in.
        assert_eq!(region(Some((1.0, 1.0, 0.5, 0.5)), 100, 100), (99, 99, 1, 1));
    }
}

#[cfg(test)]
mod session {
    //! Against the real session. Ignored: needs a compositor.
    //!
    //! `JUMP_LIVE_IDS` is a comma-separated list of sway
    //! `foreign_toplevel_identifier`s; every window is captured for three
    //! seconds and the test prints how many frames each one sent.

    #[test]
    #[ignore]
    fn windows_keep_sending_frames() {
        let ids: Vec<String> = std::env::var("JUMP_LIVE_IDS")
            .expect("JUMP_LIVE_IDS")
            .split(',')
            .map(str::to_string)
            .collect();
        let (tx, rx) = async_channel::unbounded();
        let wants = ids
            .iter()
            .map(|id| super::Want {
                id: id.clone(),
                crop: None,
                size: (640, 400),
            })
            .collect();
        let stream = super::Stream::start_wants(wants, tx);
        std::thread::sleep(std::time::Duration::from_secs(3));
        drop(stream);
        let mut counts = std::collections::HashMap::<String, (usize, u32, u32)>::new();
        while let Ok(frame) = rx.try_recv() {
            let e = counts.entry(frame.id).or_default();
            *e = (e.0 + 1, frame.width, frame.height);
        }
        for id in ids {
            let (n, w, h) = counts.get(&id).copied().unwrap_or_default();
            println!("{id}: {n} frames, {w}x{h}");
        }
    }
}
