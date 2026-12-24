//! Human presence sensor — the one walk-away signal this machine reports.
//!
//! The Integrated Sensor Hub publishes a HID sensor with usage 0x200011
//! (human presence) as an IIO device named "prox": `in_proximity0_raw` reads 1
//! while someone is detected and 0 once they leave, `in_attention_input`
//! tracks engagement and sits at 100 while facing the machine. Both sample at
//! 10 Hz (measured 2026-08-12, ThinkPad X9-14 Gen 1).
//!
//! Why this sensor carries the feature: the IR camera (Himax HM1092) has no
//! Linux driver, and the power button never reaches the OS at all — the EC
//! consumes the press and raises no ACPI query — so neither is available as a
//! lock trigger. This one needs no vendor driver.
//!
//! The IIO index moves across boots, so the device is resolved by name.
//!
//! Transitions are reported raw. The sensor does its own filtering in the
//! ISH, so debouncing here was a second layer over one that already exists,
//! and it cost the thing presence is for: a 10 s absence hold meant the screen
//! stayed lit for ten seconds after you left, and a 1 s return hold delayed
//! every wake and every face-unlock attempt.
//!
//! An older note here measured 1 → 0 → 0 (attention 100) → 1 across 8 s for a
//! step away and back, which is what the debounce was built for. That blip did
//! come back, so the idle manager holds the *absence* edge before it locks
//! (`AWAY_HOLD` and `AWAY_QUIET` in its policy). Not here, and never on the
//! return, which must stay immediate.
//!
//! # What a read costs
//!
//! Both attributes are plain sysfs files and neither is cheap: a read is a
//! synchronous round trip to the sensor hub that parks the calling thread in
//! uninterruptible sleep for **94–200 ms** (re-measured 2026-08-13, after the
//! contention below was removed; the earlier 250–400 ms figure was mostly
//! three readers queueing behind each other).
//!
//! # The buffered path
//!
//! The driver also exposes an IIO buffer, and that is what this reads when it
//! is available. udev enables the proximity and attention scan elements and
//! turns the buffer on, so samples land in a kernel FIFO at the sensor's own
//! 10 Hz and a read is a memcpy rather than a round trip to the hub.
//!
//! Two things this buys. Reads stop costing the idle loop 94–200 ms of its
//! 250 ms tick, and a change is visible within one sample period rather than
//! whenever the next poll happens to land.
//!
//! The sysfs path stays as a fallback for a kernel or a device without the
//! buffer, and it keeps working while the buffer is on (verified on this
//! hardware), so the fallback is not theoretical.
//!
//! # Why one reader
//!
//! Three processes wanted presence and all three read the device themselves:
//! the bar at 1 Hz (twice per tick, for the value and the tooltip), the idle
//! manager at 4 Hz, and the lock screen's face engine at 4 Hz while locked.
//! That is around six reads per second asked of hardware that serves about
//! three, so every reader queued behind the others and each read got slower.
//!
//! The bar's share was the visible damage, because its reads ran on the GTK
//! main thread: the panel's main loop was parked for roughly half of every
//! second, and anything arriving in that window waited on it. A volume key
//! routed through `swaypplet-osd` took 281–491 ms to be answered, uniformly,
//! whatever the key actually did.
//!
//! So the sensor gets one owner. The idle manager takes it: it is always
//! running, and it is the process that acts on presence soonest. Everything
//! else subscribes over the session bus and never touches sysfs.
//!
//! # Why not iio-sensor-proxy
//!
//! It is already running, and owning proximity sensors is its whole job,
//! which would have made it the obvious answer. It cannot serve this one.
//! Its poll driver computes `is_near` as `prox > near_level * 1.1` and
//! rejects a `near_level` of 0 as "unset", so the smallest threshold it will
//! accept is effectively 1.1 — and this sensor reads 0 or 1. It is built for
//! analog proximity sensors reading in the hundreds; a binary presence bit
//! can never cross its threshold. The `PROXIMITY_NEAR_LEVEL=5` udev rule on
//! the nixos side is inert for the same reason.
//!
//! # A sensor that comes late, or goes away
//!
//! The sensor hub can fail to start at boot (2026-12-19: no IIO device for
//! four days, and nobody noticed). The nixos side then rebinds its driver,
//! which can bring the device up a minute into the session, so the owner
//! waits for it on the kernel's uevents rather than giving up at start. A
//! device can also go away; the owner says so with [`Event::Gone`], because
//! a last reading of "present" would hold off the idle lock for the rest of
//! the session, and then waits for the device again.
//!
//! # Cadence
//!
//! The ISH does its own hysteresis, so a poll asks about settled state
//! rather than taking a sample to be filtered. The cadence therefore only
//! has to beat human reaction, and its floor is what the hardware serves:
//! below [`POLL`] a reader spends its time queueing rather than sampling.
//!
//! The owner reads at [`POLL`] only while an edge would be acted on at once
//! (the idle manager decides: a lock in force, or the walk-away lock on) and
//! at [`SLOW_POLL`] otherwise, which is still quick for the bar's readout.
//! The sensor cannot be waited on: it samples at a fixed 10 Hz whether
//! anything changed or not, and reports no hysteresis to set, so a blocking
//! read of the buffer would wake ten times a second rather than two. The
//! read runs on a plain thread that sleeps between samples; the D-Bus side
//! wakes only when a value changed.

use std::fs;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::uevent::Listener;

const IIO_DEVICES: &str = "/sys/bus/iio/devices";
const RAW: &str = "in_proximity0_raw";
const ATTENTION: &str = "in_attention_input";

/// Where the owner publishes, and where everyone else listens.
pub const BUS_NAME: &str = "dev.swaypplet.presence";
pub const OBJECT_PATH: &str = "/dev/swaypplet/Presence";

/// Sampling cadence for the owner. One read costs 250–400 ms, so anything
/// shorter than this spends its time queueing.
pub const POLL: Duration = Duration::from_millis(500);

/// Sampling cadence for the owner when nothing acts on an edge at once.
/// Under the 1.6 s the IIO buffer holds (16 records at 10 Hz), so the FIFO
/// never fills and drops the newest samples between two drains.
pub const SLOW_POLL: Duration = Duration::from_millis(1500);

/// Attention is a tooltip readout, not a trigger, and it costs a second full
/// read. It rides every Nth cycle so the owner stays inside its [`POLL`]
/// budget.
const ATTENTION_EVERY: u32 = 4;

/// Cadence for a subscriber with no owner to listen to. Slower than [`POLL`]
/// deliberately: that path exists so a lone process still works, not so it
/// can compete for the device.
const FALLBACK_POLL: Duration = Duration::from_millis(1000);

/// How long a device that just appeared gets before its first reading. The
/// kernel announces it before udev has enabled the buffer and opened the
/// chardev to the `presence` group.
const SETTLE: Duration = Duration::from_secs(2);

// ── The device ──────────────────────────────────────────────────────────

/// The sensor itself. Only the owner should hold one; everything else wants
/// [`subscribe`].
pub struct Presence {
    dir: PathBuf,
    /// Last reported state; seeded by the first reading without reporting it.
    state: Option<bool>,
    /// The IIO buffer chardev, open non-blocking, when the buffer is enabled.
    /// `None` falls the whole struct back to sysfs reads.
    chardev: Option<File>,
    /// Bytes per buffered record: 4 per enabled scan element.
    record: usize,
    /// Position of each channel within a record, in units of 4 bytes.
    prox_slot: usize,
    attention_slot: Option<usize>,
    /// Newest attention value seen on the buffered path, so `attention()`
    /// costs nothing when the buffer is running.
    last_attention: Option<i32>,
}

/// The sensor's IIO directory, or why there is none.
fn find() -> Result<PathBuf, String> {
    let entries = fs::read_dir(IIO_DEVICES).map_err(|e| format!("no IIO devices ({e})"))?;
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(name) = fs::read_to_string(dir.join("name")) else {
            continue;
        };
        if name.trim() == "prox" && dir.join(RAW).exists() {
            return Ok(dir);
        }
    }
    Err("no IIO device named \"prox\"".to_string())
}

impl Presence {
    /// Resolve the sensor by IIO name. `None` on a machine without one, which
    /// leaves every caller on its pre-presence behaviour.
    ///
    /// This opens the device, so it is the owner's call. A process that only
    /// wants to know whether there is a sensor asks [`Presence::exists`].
    pub fn detect() -> Option<Self> {
        let dir = match find() {
            Ok(dir) => dir,
            Err(why) => {
                log::info!("presence: {why} — presence rules off");
                return None;
            }
        };
        log::info!("presence: sensor at {}", dir.display());
        let mut sensor = Self {
            dir,
            state: None,
            chardev: None,
            record: 0,
            prox_slot: 0,
            attention_slot: None,
            last_attention: None,
        };
        sensor.open_buffer();
        Some(sensor)
    }

    /// Whether this machine has the sensor, without touching it.
    ///
    /// For the processes that listen to the owner rather than read the
    /// device: the lock screen and the bar. [`Presence::detect`] tries the
    /// buffer chardev, which the idle manager holds, so from anywhere else it
    /// failed with EBUSY and logged a fall back to sysfs reads that never
    /// happened.
    pub fn exists() -> bool {
        find().is_ok()
    }

    /// Whether the device went away under us (its driver was unbound). Only
    /// looked at once the buffer is closed, which its first failed read does,
    /// so it costs nothing while samples are arriving.
    fn gone(&self) -> bool {
        self.chardev.is_none() && !self.dir.join(RAW).exists()
    }

    /// Attach to the IIO buffer if udev has enabled it.
    ///
    /// Deliberately read-only: this process never writes the scan elements or
    /// buffer/enable. Configuring the sensor is root's job (a udev rule), and
    /// leaving it that way means an unprivileged session can read presence but
    /// cannot reconfigure or disable the sensor that locks the machine.
    fn open_buffer(&mut self) {
        let enabled = |attr: &str| {
            std::fs::read_to_string(self.dir.join("scan_elements").join(attr))
                .is_ok_and(|v| v.trim() == "1")
        };
        if !std::fs::read_to_string(self.dir.join("buffer/enable")).is_ok_and(|v| v.trim() == "1") {
            log::info!("presence: IIO buffer not enabled — using sysfs reads");
            return;
        }
        if !enabled("in_proximity0_en") {
            log::info!("presence: proximity not in the buffer — using sysfs reads");
            return;
        }

        // Records pack enabled channels in scan-index order, each padded to
        // its 4-byte storage size. Derive the layout rather than assuming it:
        // if the attention channel is left disabled the record halves, and a
        // hardcoded stride would silently read every other sample as garbage.
        let with_attention = enabled("in_attention_en");
        self.prox_slot = 0;
        self.attention_slot = with_attention.then_some(1);
        self.record = if with_attention { 8 } else { 4 };

        let Some(node) = self.dir.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let path = format!("/dev/{node}");
        match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
        {
            Ok(f) => {
                log::info!(
                    "presence: buffered via {path} ({}-byte records)",
                    self.record
                );
                self.chardev = Some(f);
            }
            Err(e) => log::info!("presence: cannot open {path} ({e}) — using sysfs reads"),
        }
    }

    /// Drain the FIFO and return the newest record as (present, attention).
    ///
    /// Newest, not oldest: this is a level signal, and after a stall the only
    /// interesting sample is the current one. Returning the oldest would walk
    /// the state machine through history one tick at a time.
    fn drain_buffer(&mut self) -> Option<(bool, Option<i32>)> {
        let record = self.record;
        let file = self.chardev.as_mut()?;
        let mut buf = [0u8; 64];
        let len = record.min(buf.len());
        let mut newest: Option<[u8; 8]> = None;
        loop {
            match file.read(&mut buf[..len]) {
                Ok(n) if n == record => {
                    let mut r = [0u8; 8];
                    r[..record].copy_from_slice(&buf[..record]);
                    newest = Some(r);
                }
                // A short read means a torn record; treat what we already
                // have as current rather than misparsing the remainder.
                Ok(_) => break,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    log::warn!("presence: buffered read failed ({e}) — falling back to sysfs");
                    self.chardev = None;
                    return None;
                }
            }
        }
        let r = newest?;
        let slot = |i: usize| {
            let b = &r[i * 4..i * 4 + 4];
            i32::from_le_bytes([b[0], b[1], b[2], b[3]])
        };
        let present = slot(self.prox_slot) != 0;
        let attention = self.attention_slot.map(slot);
        if let Some(a) = attention {
            self.last_attention = Some(a);
        }
        Some((present, attention))
    }

    fn read_i32(&self, file: &str) -> Option<i32> {
        fs::read_to_string(self.dir.join(file))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Instantaneous reading. Blocks for 250–400 ms; never call it from a
    /// thread that draws anything.
    pub fn read(&self) -> Option<bool> {
        Some(self.read_i32(RAW)? != 0)
    }

    /// Engagement, 0-100, unsmoothed and undebounced. Display only.
    ///
    /// Free on the buffered path, since the value rides along in every record.
    /// Only the sysfs fallback pays the read.
    pub fn attention(&self) -> Option<i32> {
        if self.chardev.is_some() {
            return self.last_attention;
        }
        self.read_i32(ATTENTION)
    }

    /// Read once. Returns `Some(new_state)` only on a settled transition, so
    /// callers can drive this from an existing tick without tracking edges.
    /// Report a change in presence, or `None` when nothing changed.
    ///
    /// Edge-triggered: every caller acts on transitions, and the first reading
    /// is the starting state rather than a transition — reporting it would
    /// fire "user back" at every service start, which on the lock screen would
    /// arm a face attempt against whoever locked the machine a moment ago.
    pub fn poll(&mut self) -> Option<bool> {
        let present = match self.drain_buffer() {
            Some((present, _)) => present,
            // No new sample since the last drain. On the buffered path that
            // means nothing changed, which is exactly what `None` says; only
            // fall through to sysfs when there is no buffer at all.
            None if self.chardev.is_some() => return None,
            None => self.read_i32(RAW)? != 0,
        };

        if self.state.is_none() {
            self.state = Some(present);
            return None;
        }

        if Some(present) == self.state {
            return None;
        }

        self.state = Some(present);
        Some(present)
    }
}

// ── What subscribers receive ────────────────────────────────────────────

/// A settled change.
///
/// Presence is sent on transitions only, matching [`Presence::poll`], so a
/// subscriber handles it the same whether it arrived over the bus or off the
/// fallback path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Changed(bool),
    /// Engagement. Display only; nothing acts on it.
    Attention(i32),
    /// The sensor went away, so what it last said no longer holds. Only the
    /// owner's own channel carries it; on the bus it reads as not present.
    Gone,
}

// ── The owner ───────────────────────────────────────────────────────────

/// How often the owner reads the sensor, set by whoever acts on its edges.
/// Starts at [`POLL`]. A change wakes the reader, so a switch to the fast
/// cadence takes effect at once rather than after the slow sleep.
#[derive(Clone)]
pub struct Cadence(Arc<(Mutex<Duration>, Condvar)>);

impl Cadence {
    fn new(period: Duration) -> Self {
        Self(Arc::new((Mutex::new(period), Condvar::new())))
    }

    /// Read every `period` from now on.
    pub fn set(&self, period: Duration) {
        let (lock, wake) = &*self.0;
        let Ok(mut current) = lock.lock() else {
            return;
        };
        if *current != period {
            *current = period;
            wake.notify_all();
        }
    }

    /// Sleep one period, measured against the cadence in force as the sleep
    /// goes on: shortening it mid-sleep ends the sleep as soon as the new
    /// period has passed.
    fn sleep(&self) {
        let started = Instant::now();
        let (lock, wake) = &*self.0;
        let Ok(mut period) = lock.lock() else {
            std::thread::sleep(POLL);
            return;
        };
        loop {
            let Some(left) = period
                .checked_sub(started.elapsed())
                .filter(|d| !d.is_zero())
            else {
                return;
            };
            period = match wake.wait_timeout(period, left) {
                Ok((guard, _)) => guard,
                Err(_) => return,
            };
        }
    }
}

/// Take the sensor and publish it on the session bus.
///
/// Without a sensor the channel stays silent, which leaves the caller on its
/// timer-only behaviour, until one appears. Events also come back on the returned channel, so
/// the owner does not have to listen to itself over D-Bus to learn what it
/// just read. The [`Cadence`] sets how often the sensor is read.
///
/// The channel is an `async_channel` because the three consumers are three
/// different runtimes: the idle manager and the face engine take it with
/// `recv_blocking`/`try_recv` from a plain loop, the bar awaits it on the
/// GTK main context. One transport, no adapters.
pub fn serve() -> (async_channel::Receiver<Event>, Cadence) {
    let found = Presence::detect();
    let (tx, rx) = async_channel::unbounded();
    let cadence = Cadence::new(POLL);
    let reader_cadence = cadence.clone();

    swaypplet_base_core::spawn::spawn_tokio("presence", async move {
        let sensor = match found {
            Some(sensor) => sensor,
            None => {
                // The wait blocks, so it gets a thread; this only awaits it.
                let (late_tx, late) = async_channel::bounded(1);
                swaypplet_base_core::spawn::spawn_thread("presence-wait", move || {
                    if let Some(sensor) = wait_for_sensor() {
                        let _ = late_tx.send_blocking(sensor);
                    }
                });
                let Ok(sensor) = late.recv().await else {
                    return;
                };
                sensor
            }
        };
        // Own it, or fall in behind whoever already does, or read it here.
        // A second idle manager losing the name race must not leave this one
        // blind to presence for the rest of the session — that would stop
        // absence locking with nothing but a log line to say so.
        if let Err(e) = own(sensor, &tx, reader_cadence).await {
            log::warn!("presence: could not own the sensor ({e}); following instead");
            if let Err(e) = follow(&tx).await {
                log::info!("presence: no owner to follow either ({e}); reading the device here");
                read_here(tx);
            }
        }
    });
    (rx, cadence)
}

/// Block until the sensor is there. `None` only when uevents cannot be read.
fn wait_for_sensor() -> Option<Presence> {
    // Opened before the look, so a device that appears in between is heard.
    let mut uevents = Listener::open()
        .inspect_err(|e| log::warn!("presence: no uevent socket ({e}); not waiting for a sensor"))
        .ok()?;
    loop {
        if find().is_ok() {
            std::thread::sleep(SETTLE);
            if let Some(sensor) = Presence::detect() {
                return Some(sensor);
            }
        }
        if let Err(e) = uevents.wait_for("iio") {
            log::warn!("presence: uevent socket failed ({e}); not waiting for a sensor");
            return None;
        }
    }
}

/// The published state. zbus emits `PropertiesChanged` when the generated
/// `*_changed` methods are called.
struct Published {
    present: bool,
    attention: i32,
}

#[zbus::interface(name = "dev.swaypplet.Presence")]
impl Published {
    #[zbus(property)]
    async fn present(&self) -> bool {
        self.present
    }

    #[zbus(property)]
    async fn attention(&self) -> i32 {
        self.attention
    }
}

async fn own(
    mut sensor: Presence,
    events: &async_channel::Sender<Event>,
    cadence: Cadence,
) -> zbus::Result<()> {
    // Seed from the device before claiming the name, so the first thing a
    // subscriber reads is the real state rather than a default.
    let present = sensor.read().unwrap_or(false);
    sensor.state = Some(present);
    let attention = sensor.attention().unwrap_or(0);

    let conn = zbus::connection::Builder::session()?
        .name(BUS_NAME)?
        .serve_at(OBJECT_PATH, Published { present, attention })?
        .build()
        .await?;
    log::info!("presence: owning the sensor, published on {BUS_NAME}");

    let iface = conn
        .object_server()
        .interface::<_, Published>(OBJECT_PATH)
        .await?;

    // The reads happen on their own thread and only changes come back here,
    // so this runtime sleeps until there is something to publish.
    let (changes_tx, changes) = async_channel::unbounded::<Event>();
    let events = events.clone();
    swaypplet_base_core::spawn::spawn_thread("presence-read", move || {
        let mut emit =
            |event| events.send_blocking(event).is_ok() && changes_tx.send_blocking(event).is_ok();
        let mut attention = attention;
        while sample(&mut sensor, attention, &cadence, &mut emit) == Ended::Gone {
            log::warn!("presence: the sensor went away — waiting for it");
            if !emit(Event::Gone) {
                return;
            }
            let Some(found) = wait_for_sensor() else {
                return;
            };
            sensor = found;
            // An opening reading, so it is published but not sent to the
            // owner: "nobody there" from a sensor that just started must not
            // lock the session as if someone had left.
            let present = sensor.read().unwrap_or(false);
            sensor.state = Some(present);
            attention = sensor.attention().unwrap_or(0);
            if changes_tx.send_blocking(Event::Changed(present)).is_err() {
                return;
            }
        }
    });

    while let Ok(event) = changes.recv().await {
        let mut published = iface.get_mut().await;
        match event {
            Event::Changed(present) => {
                published.present = present;
                published.present_changed(iface.signal_context()).await?;
            }
            Event::Attention(attention) => {
                published.attention = attention;
                published.attention_changed(iface.signal_context()).await?;
            }
            Event::Gone => {
                published.present = false;
                published.present_changed(iface.signal_context()).await?;
            }
        }
    }
    // The reader stopped because the consumer is gone, and so is the process.
    Ok(())
}

/// Why [`sample`] stopped.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    /// `emit` said nobody is listening.
    Unheard,
    /// The device went away.
    Gone,
}

/// The attention readings between two changes of presence, for the log. A
/// "gone" while someone sits reading and one from an empty chair look alike
/// in the presence bit; this is kept to learn whether attention tells them
/// apart.
#[derive(Default)]
struct Attentions(Option<(i32, i32)>);

impl Attentions {
    fn add(&mut self, value: i32) {
        let (low, high) = self.0.unwrap_or((value, value));
        self.0 = Some((low.min(value), high.max(value)));
    }

    /// Say what `present` came with, `now` being the reading of that same
    /// moment, and start over from it.
    fn change(&mut self, present: bool, now: Option<i32>) -> String {
        let state = if present { "back" } else { "gone" };
        let before = std::mem::take(self).0;
        let Some(now) = now else {
            return format!("{state}, attention not known");
        };
        self.add(now);
        match before {
            Some((low, high)) => {
                format!("{state}, attention {now}, {low} to {high} since the last change")
            }
            None => format!("{state}, attention {now}"),
        }
    }
}

/// Read the sensor at `cadence` and hand every change to `emit`, until
/// nobody is listening or the sensor is gone.
fn sample(
    sensor: &mut Presence,
    attention: i32,
    cadence: &Cadence,
    mut emit: impl FnMut(Event) -> bool,
) -> Ended {
    let mut last_attention = attention;
    let mut attentions = Attentions::default();
    let mut tick: u32 = 0;
    loop {
        cadence.sleep();
        tick = tick.wrapping_add(1);

        let changed = sensor.poll();
        // What rode along with the sample just polled. Never a read of its
        // own: without the buffer that would be another trip to the hub.
        let now = sensor.last_attention;
        if let Some(present) = changed {
            log::info!("presence: sensor says {}", attentions.change(present, now));
            if !emit(Event::Changed(present)) {
                return Ended::Unheard;
            }
        } else if let Some(now) = now {
            attentions.add(now);
        }
        if sensor.gone() {
            return Ended::Gone;
        }

        if tick.is_multiple_of(ATTENTION_EVERY)
            && let Some(attention) = sensor.attention()
            && attention != last_attention
        {
            last_attention = attention;
            if !emit(Event::Attention(attention)) {
                return Ended::Unheard;
            }
        }
    }
}

// ── Subscribers ─────────────────────────────────────────────────────────

#[zbus::proxy(
    interface = "dev.swaypplet.Presence",
    default_service = "dev.swaypplet.presence",
    default_path = "/dev/swaypplet/Presence"
)]
trait PresenceOwner {
    #[zbus(property)]
    fn present(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn attention(&self) -> zbus::Result<i32>;
}

/// Listen to whoever owns the sensor.
///
/// Falls back to reading the device here when no owner answers, which is the
/// greeter's situation: it runs as a different user with no idle manager
/// behind it. The fallback reads on a thread of its own rather than the
/// caller's, so a UI thread is never parked either way.
pub fn subscribe() -> async_channel::Receiver<Event> {
    let (tx, rx) = async_channel::unbounded();
    swaypplet_base_core::spawn::spawn_tokio("presence-sub", async move {
        if let Err(e) = follow(&tx).await {
            log::info!("presence: no owner on the bus ({e}); reading the device here");
            read_here(tx);
        }
    });
    rx
}

async fn follow(events: &async_channel::Sender<Event>) -> zbus::Result<()> {
    use zbus::export::futures_util::StreamExt;

    let conn = zbus::Connection::session().await?;
    let proxy = PresenceOwnerProxy::new(&conn).await?;

    // Reading a property fails when nobody owns the name, which is what
    // sends us to the fallback rather than waiting on an owner that is
    // never going to arrive.
    let mut present = proxy.present().await?;
    let _ = events.send_blocking(Event::Changed(present));
    if let Ok(attention) = proxy.attention().await {
        let _ = events.send_blocking(Event::Attention(attention));
    }

    let mut presents = proxy.receive_present_changed().await;
    let mut attentions = proxy.receive_attention_changed().await;

    loop {
        tokio::select! {
            Some(change) = presents.next() => {
                let Ok(next) = change.get().await else { continue };
                if next == present {
                    continue;
                }
                present = next;
                if events.send_blocking(Event::Changed(present)).is_err() {
                    return Ok(());
                }
            }
            Some(change) = attentions.next() => {
                let Ok(attention) = change.get().await else { continue };
                if events.send_blocking(Event::Attention(attention)).is_err() {
                    return Ok(());
                }
            }
            // Both streams ended: the owner dropped off the bus. That is a
            // failure to be recovered from by falling back, not a finish.
            else => return Err(zbus::Error::Failure("presence owner went away".into())),
        }
    }
}

/// Read the device here, for want of an owner. Same edge semantics as the
/// bus path, so a caller cannot tell which one it got.
/// [`fallback`] on a thread of its own: it sleeps between reads, and the
/// runtime the followers run on is shared and must never be blocked.
fn read_here(events: async_channel::Sender<Event>) {
    swaypplet_base_core::spawn::spawn_thread("presence-read", move || fallback(&events));
}

fn fallback(events: &async_channel::Sender<Event>) {
    let Some(mut sensor) = Presence::detect() else {
        return;
    };

    if let Some(present) = sensor.read() {
        sensor.state = Some(present);
        if events.send_blocking(Event::Changed(present)).is_err() {
            return;
        }
    }

    let mut tick: u32 = 0;
    loop {
        std::thread::sleep(FALLBACK_POLL);
        tick = tick.wrapping_add(1);

        if let Some(present) = sensor.poll()
            && events.send_blocking(Event::Changed(present)).is_err()
        {
            return;
        }
        if tick.is_multiple_of(ATTENTION_EVERY)
            && let Some(attention) = sensor.attention()
            && events.send_blocking(Event::Attention(attention)).is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_logged_with_the_attention_around_it() {
        let mut seen = Attentions::default();
        assert_eq!(seen.change(true, Some(80)), "back, attention 80");
        seen.add(100);
        seen.add(95);
        assert_eq!(
            seen.change(false, Some(60)),
            "gone, attention 60, 80 to 100 since the last change"
        );
        // Nothing from before the last change is counted twice.
        seen.add(0);
        assert_eq!(
            seen.change(true, Some(100)),
            "back, attention 100, 0 to 60 since the last change"
        );
        assert_eq!(seen.change(false, None), "gone, attention not known");
    }

    /// Unbinding the driver removes the IIO directory under the owner.
    #[test]
    fn a_device_that_goes_away_ends_the_sampling() {
        let dir = std::env::temp_dir().join(format!("swpp-presence-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(RAW), "1\n").unwrap();
        let mut sensor = Presence {
            dir: dir.clone(),
            state: Some(false),
            chardev: None,
            record: 0,
            prox_slot: 0,
            attention_slot: None,
            last_attention: None,
        };
        let cadence = Cadence::new(Duration::from_millis(1));
        let mut seen = Vec::new();
        let ended = sample(&mut sensor, 0, &cadence, |event| {
            seen.push(event);
            fs::remove_dir_all(&dir).unwrap();
            true
        });
        assert_eq!(ended, Ended::Gone);
        assert_eq!(seen, [Event::Changed(true)]);
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::time::Instant;

    /// One reader, and everyone else hears it. Ignored: needs a session bus
    /// and the sensor.
    ///
    /// Tolerant about who owns the device: if the idle manager is already
    /// running it holds the name and this only exercises the subscriber,
    /// which is the interesting half either way.
    #[test]
    #[ignore]
    fn a_subscriber_hears_the_owner() {
        let _owner = serve();

        let events = subscribe();
        let started = Instant::now();
        let deadline = Duration::from_secs(5);

        let mut present = None;
        while started.elapsed() < deadline {
            match events.try_recv() {
                Ok(Event::Changed(state)) => {
                    present = Some(state);
                    break;
                }
                Ok(Event::Attention(_) | Event::Gone) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }

        let present = present.expect("no opening state in 5s");
        println!(
            "opening state: present={present} after {:?}",
            started.elapsed()
        );
    }

    /// The device is only ever touched by the owner. Ignored: needs the
    /// sensor.
    ///
    /// This is the property the whole module exists for, so it is worth
    /// stating as a test rather than a comment: a read costs 250-400 ms, and
    /// the regression was three processes each paying it.
    #[test]
    #[ignore]
    fn a_read_is_as_slow_as_the_comments_claim() {
        let Some(sensor) = Presence::detect() else {
            println!("no sensor here; nothing to measure");
            return;
        };
        let started = Instant::now();
        let value = sensor.read();
        let elapsed = started.elapsed();
        println!("one read: {value:?} in {elapsed:?}");
        assert!(
            elapsed > Duration::from_millis(50),
            "a read got cheap ({elapsed:?}); the one-owner rule may be worth revisiting"
        );
    }
}
