//! Audio state from the sound server, pushed rather than parsed.
//!
//! # Why not `wpctl`
//!
//! The panel's audio section ran `wpctl status` and read its output with a
//! hand-written parser: indentation depth, box-drawing characters, an
//! asterisk marking the default, and volumes fetched by a second call per
//! device. Six call sites, all of them one WirePlumber release away from
//! being wrong, and all of them a blocking process spawn on the way to
//! drawing a slider. It also had no way to know when anything changed, so
//! every open re-read everything.
//!
//! # Why the PulseAudio protocol
//!
//! The obvious replacement is libpipewire, and it is not usable here: the
//! `pipewire` crate generates its bindings with bindgen 0.72, this binary
//! already links `pam-sys` which generates its own with bindgen 0.69, and
//! cargo's feature unification of the shared `clang-sys` leaves the older
//! one unable to load libclang at build time. That is a build-system
//! collision, not a design judgement, and it is not worth a vendored fork.
//!
//! PipeWire's own PulseAudio server (`services.pipewire.pulse.enable`, on
//! since this machine's audio was set up) speaks a protocol with a mature
//! Rust binding and no bindgen at all, and it exposes exactly what this
//! module needs: sinks and sources with volume and mute, per-application
//! streams, the default device, and — the reason item 4 was waiting on this
//! — *source outputs*, which is a recording application by another name.
//!
//! The dependency is real and worth stating: if pulse compatibility is ever
//! turned off, this goes quiet. Nothing here can tell that from a
//! silent system.
//!
//! # Shape
//!
//! One thread owns the connection and its mainloop; snapshots cross to the
//! GTK side through an `async_channel` into an [`Observed`], the same shape
//! `posture_base_core::sway::ipc` and `posture_system::tray` use. Commands go the other way
//! through an `mpsc`. Nothing polls: the server sends a subscription event,
//! the thread re-reads, and the panel redraws only when the snapshot
//! actually differs.
//!
//! # Why the mainloop blocks
//!
//! `Mainloop::iterate(false)` returns the instant nothing is ready, so an
//! idle loop around it spins a core. The obvious guard is to sleep when a
//! turn dispatched nothing, and that is what this module used to do: 50 ms.
//! It cost one sleep per request/response round trip on a unix socket that
//! answers in well under a millisecond, four of them per read, and a read
//! per key press. Measured end to end, one volume key took 319 ms to reach
//! the server, and a ten-press burst drained at 210 ms each, so the volume
//! went on sliding for two seconds after the last press.
//!
//! `iterate(true)` blocks in `poll()` instead, which is what the sound
//! server's own clients do. Nothing sleeps and nothing spins. The catch is
//! that a command from the GTK thread is not something the *server* says,
//! so it would sit in the channel until the next unrelated event; a
//! [`Waker`] pipe joins the poll set to break the block immediately.

use std::cell::RefCell;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::mpsc;

use posture_base_core::service::{Changes, Observed};

/// Maximum output volume, as a fraction of nominal. Above 1.0 is software
/// amplification. The setting that allows it owns the number
/// (`posture_model::schema::VOLUME_CEILING`); this module clamps to it.
pub use posture_model::schema::VOLUME_CEILING;

mod apply;
#[cfg(test)]
mod live;
mod names;
mod read;
#[cfg(test)]
mod tests;
mod thread;

pub use names::{NodeNames, classify, clean_device_name, detail, device_name};

use thread::{Waker, run};

/// A device's or stream's loudness, as the panel draws it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VolumeState {
    /// 0.0–1.5. Above 1.0 is over-amplification, which the slider marks.
    pub volume: f64,
    pub muted: bool,
}

/// What a device is, for its icon and its place in a picker. Read from the
/// server's own properties (`device.form_factor`, `device.bus`, the active
/// port's name), never guessed from the description.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DeviceKind {
    #[default]
    Speakers,
    Headphones,
    Headset,
    Hdmi,
    Bluetooth,
    Usb,
    Microphone,
    Webcam,
}

/// A sink or a source.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// The server's name (`alsa_output.pci-0000_00_1f.3.analog-stereo`),
    /// which is what selecting a default takes.
    pub id: String,
    /// The server's index, which is what *writing* to it takes. Names are
    /// stable across a reconnect and indices are not, so both are kept.
    pub index: u32,
    /// The automatic name ([`device_name`]); what the person reads is
    /// `posture_devices::display_name` of it, keyed by `id`.
    pub name: String,
    /// The server's own description ("Creative Pebble X Analog Stereo"),
    /// kept for the tooltip so the technical name stays findable.
    pub description: String,
    /// On Bluetooth: named by BlueZ, and renamed there, not here.
    pub bluetooth: bool,
    pub is_default: bool,
    /// How many channels its volume has. A write must carry exactly this
    /// many; see [`from_level`].
    pub channels: u8,
    pub volume: VolumeState,
    pub kind: DeviceKind,
    /// The line under the name: the bus and the port ("Bluetooth",
    /// "Built-in · Headphones"), empty when there is nothing to add.
    pub detail: String,
    /// The card it belongs to, for the profile switch.
    pub card: Option<u32>,
    /// False when the active port reports nothing plugged in.
    pub available: bool,
}

/// A card's profile: how a Bluetooth device is used (high-quality playback,
/// or headset with its microphone).
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub name: String,
    pub description: String,
    pub available: bool,
}

/// A sound card; only Bluetooth cards are kept, since their profile is the
/// one worth switching on the fly.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub index: u32,
    pub profiles: Vec<Profile>,
    pub active: Option<String>,
}

/// One application's audio, playing or recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub index: u32,
    pub name: String,
    /// As on [`Device`]: the channel count a volume write must match.
    pub channels: u8,
    pub volume: VolumeState,
    /// True for a source output — an application reading the microphone.
    pub recording: bool,
    /// `application.icon_name`, for the mixer row's icon.
    pub icon: Option<String>,
}

/// Everything the panel and the bar read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    pub sink: Option<VolumeState>,
    pub source: Option<VolumeState>,
    pub sinks: Vec<Device>,
    pub sources: Vec<Device>,
    /// Playback streams, for the per-application rows.
    pub streams: Vec<Stream>,
    /// Recording streams. Empty is the whole signal the mic indicator needs.
    pub recorders: Vec<Stream>,
    /// Bluetooth cards, for the profile switch.
    pub cards: Vec<Card>,
    /// The server answered at least once. False means the section draws its
    /// unavailable banner rather than an empty list pretending to be silence.
    pub connected: bool,
}

impl AudioState {
    /// Is something recording right now?
    ///
    /// Read by the hazard lane once the microphone indicator lands; the
    /// tests below are its only other caller today.
    ///
    /// The hazard lane's microphone glyph (docs/BAR.md P9/P10) is exactly this
    /// question, and its stand-down is the same list going empty.
    pub fn microphone_in_use(&self) -> bool {
        !self.recorders.is_empty()
    }

    /// What is recording, for the indicator's tooltip. Deduplicated: two
    /// streams from one application is a detail nobody needs.
    pub fn recorder_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.recorders.iter().map(|r| r.name.clone()).collect();
        names.sort();
        names.dedup();
        names
    }
}

/// What the GTK side can ask the server to do.
#[derive(Clone, Debug)]
pub enum Command {
    SetSinkVolume(f64),
    /// Relative change, clamped to [0, ceiling]. The caller cannot do this
    /// arithmetic itself: its snapshot may name a different device than the
    /// one this command will land on, so the base value would be another
    /// sink's. Only this thread knows the target and its level together.
    AdjustSinkVolume(f64),
    SetSourceVolume(f64),
    ToggleSinkMute,
    ToggleSourceMute,
    SetDefaultSink(String),
    SetDefaultSource(String),
    SetStreamVolume {
        index: u32,
        level: f64,
    },
    /// A real mute: the level is kept for when it is unmuted.
    SetStreamMute {
        index: u32,
        mute: bool,
    },
    SetCardProfile {
        card: u32,
        profile: String,
    },
    /// Record the default source's peak level while on, for the input
    /// meter. The panel turns it on for a bounded test and off again; the
    /// stream is left out of `recorders`, so the meter never reports itself
    /// as an application listening.
    Meter(bool),
}

pub struct AudioService {
    state: Rc<Observed<AudioState>>,
    /// The input meter's peak, 0–1, while `Command::Meter(true)` holds.
    level: Rc<Observed<f32>>,
    commands: mpsc::Sender<Command>,
    /// `None` only if the pipe could not be made, which costs latency
    /// rather than correctness: commands then wait for the next event.
    wake: Option<Waker>,
}

impl AudioService {
    /// Connect, and keep reconnecting. Returns immediately; the first
    /// snapshot arrives when the server answers.
    pub fn start() -> Rc<Self> {
        let (tx, rx) = async_channel::unbounded::<AudioState>();
        // Bounded: a slow main thread drops meter readings, never queues them.
        let (level_tx, level_rx) = async_channel::bounded::<f32>(2);
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();

        // Non-blocking on the read side so draining it in the mainloop
        // callback stops at the last byte instead of parking the thread.
        let (wake_tx, wake_rx) = UnixStream::pair()
            .and_then(|(tx, rx)| {
                rx.set_nonblocking(true)?;
                Ok((tx, rx))
            })
            .map_err(|e| {
                log::error!("audio: no wakeup pipe ({e}); commands wait for the next event");
            })
            .ok()
            .unzip();

        posture_base_core::spawn::spawn_thread("audio", move || {
            run(&tx, &level_tx, &cmd_rx, wake_rx.as_ref())
        });

        let service = Rc::new(AudioService {
            state: Rc::new(Observed::new(AudioState::default())),
            level: Rc::new(Observed::new(0.0)),
            commands: cmd_tx,
            wake: wake_tx.map(RefCell::new),
        });
        service.state.follow(rx);
        service.level.follow(level_rx);
        service
    }

    /// A service that never connects: `state` is what it reports, and a
    /// command is dropped with a log line. For the preview, which must be
    /// able to show every state without touching the real sound server.
    pub fn fixture(state: AudioState) -> Rc<Self> {
        let (commands, _) = mpsc::channel::<Command>();
        Rc::new(AudioService {
            state: Rc::new(Observed::new(state)),
            level: Rc::new(Observed::new(0.0)),
            commands,
            wake: None,
        })
    }

    /// Show a meter level, for the preview's fixture.
    pub fn set_fixture_level(&self, peak: f32) {
        self.level.set_if_changed(peak);
    }

    /// Fires when the peak level moves.
    pub fn level_changes(&self) -> &Changes {
        self.level.changes()
    }

    pub fn level(&self) -> f32 {
        self.level.with(|l| *l)
    }

    /// The observers of this service's state.
    pub fn changes(&self) -> &Changes {
        self.state.changes()
    }

    pub fn snapshot(&self) -> AudioState {
        self.state.with(Clone::clone)
    }

    /// Fire and forget. A dropped command means the audio thread died, which
    /// the next snapshot's `connected: false` already says.
    pub fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            log::warn!("audio: command dropped, thread is gone");
            return;
        }
        // Queue first, wake second. The other order would let the thread
        // wake to an empty channel and go back to sleep with work pending.
        if let Some(wake) = &self.wake
            && let Err(e) = wake.borrow_mut().write_all(&[0])
        {
            log::warn!("audio: could not wake the audio thread: {e}");
        }
    }
}
