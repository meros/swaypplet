//! Commands to the server: a burst folded into one batch, and the batch sent to the
//! device that is the default now.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;

use libpulse_binding as pulse;
use pulse::callbacks::ListResult;
use pulse::context::Context;
use pulse::mainloop::standard::Mainloop;
use pulse::volume::{ChannelVolumes, Volume};

use super::read::to_level;
use super::thread::wait;
use super::{AudioState, Command, VOLUME_CEILING};

/// One mainloop turn's worth of commands, folded into a single intent.
///
/// A held volume key repeats at roughly 30 Hz, and the speakers' own knob
/// is a rotary encoder that beats that comfortably. Applying such a burst
/// one command at a time is what made the level keep sliding for seconds
/// after the last press: each one was its own round trip, and they queued.
/// Folded, the burst becomes one write carrying the summed delta, so the
/// volume lands where the last press asked and nothing trails it.
#[derive(Default)]
pub(super) struct Batch {
    /// An absolute level supersedes anything queued before it. `sink_delta`
    /// still applies on top: a slider drag and a key press can share a turn.
    pub(super) sink_level: Option<f64>,
    pub(super) sink_delta: f64,
    /// Toggles cancel in pairs, which is what an even number of presses
    /// means.
    pub(super) sink_mute_toggle: bool,
    source_level: Option<f64>,
    pub(super) source_mute_toggle: bool,
    pub(super) default_sink: Option<String>,
    pub(super) default_source: Option<String>,
    /// Last write per stream wins; a drag emits one per motion event.
    pub(super) stream_levels: Vec<(u32, f64)>,
    pub(super) stream_mutes: Vec<(u32, bool)>,
    pub(super) card_profiles: Vec<(u32, String)>,
    /// The last meter request of the turn.
    pub(super) meter: Option<bool>,
}

impl Batch {
    /// Everything queued right now, folded.
    pub(super) fn collect(commands: &mpsc::Receiver<Command>) -> Self {
        Self::fold(commands.try_iter())
    }

    /// `commands`, in the order they were sent, as one intent.
    pub(super) fn fold(commands: impl IntoIterator<Item = Command>) -> Self {
        let mut batch = Self::default();
        for command in commands {
            match command {
                Command::SetSinkVolume(level) => {
                    batch.sink_level = Some(level);
                    batch.sink_delta = 0.0;
                }
                Command::AdjustSinkVolume(delta) => batch.sink_delta += delta,
                Command::SetSourceVolume(level) => batch.source_level = Some(level),
                Command::ToggleSinkMute => batch.sink_mute_toggle = !batch.sink_mute_toggle,
                Command::ToggleSourceMute => batch.source_mute_toggle = !batch.source_mute_toggle,
                Command::SetDefaultSink(id) => batch.default_sink = Some(id),
                Command::SetDefaultSource(id) => batch.default_source = Some(id),
                Command::SetStreamVolume { index, level } => {
                    match batch.stream_levels.iter_mut().find(|(i, _)| *i == index) {
                        Some(slot) => slot.1 = level,
                        None => batch.stream_levels.push((index, level)),
                    }
                }
                Command::SetStreamMute { index, mute } => {
                    match batch.stream_mutes.iter_mut().find(|(i, _)| *i == index) {
                        Some(slot) => slot.1 = mute,
                        None => batch.stream_mutes.push((index, mute)),
                    }
                }
                Command::SetCardProfile { card, profile } => {
                    batch.card_profiles.retain(|(c, _)| *c != card);
                    batch.card_profiles.push((card, profile));
                }
                Command::Meter(on) => batch.meter = Some(on),
            }
        }
        batch
    }

    pub(super) fn touches_sink(&self) -> bool {
        self.sink_level.is_some() || self.sink_delta != 0.0 || self.sink_mute_toggle
    }

    pub(super) fn touches_source(&self) -> bool {
        self.source_level.is_some() || self.source_mute_toggle
    }

    pub(super) fn is_empty(&self) -> bool {
        !self.touches_sink()
            && !self.touches_source()
            && self.default_sink.is_none()
            && self.default_source.is_none()
            && self.stream_levels.is_empty()
            && self.stream_mutes.is_empty()
            && self.card_profiles.is_empty()
            && self.meter.is_none()
    }
}

/// A device resolved at the moment a command is applied to it.
struct Target {
    pub(super) index: u32,
    pub(super) channels: u8,
    pub(super) level: f64,
    pub(super) muted: bool,
}

/// Apply one folded batch.
///
/// `last` is consulted only for stream channel counts, where an index is an
/// index and cannot go stale the way "the default device" can.
pub(super) fn apply(
    mainloop: &mut Mainloop,
    context: &mut Context,
    last: &AudioState,
    batch: &Batch,
) {
    // Picking a default comes first: anything else in this turn means the
    // device the user just chose.
    if let Some(id) = &batch.default_sink {
        context.set_default_sink(id, |_| {});
    }
    if let Some(id) = &batch.default_source {
        context.set_default_source(id, |_| {});
    }

    if batch.touches_sink() {
        match resolve_default_sink(mainloop, context) {
            Ok(sink) => {
                let mut introspect = context.introspect();
                if batch.sink_level.is_some() || batch.sink_delta != 0.0 {
                    let level = (batch.sink_level.unwrap_or(sink.level) + batch.sink_delta)
                        .clamp(0.0, VOLUME_CEILING);
                    introspect.set_sink_volume_by_index(
                        sink.index,
                        &from_level(level, sink.channels),
                        None,
                    );
                }
                if batch.sink_mute_toggle {
                    introspect.set_sink_mute_by_index(sink.index, !sink.muted, None);
                }
            }
            Err(e) => log::warn!("audio: no default sink to apply to: {e}"),
        }
    }

    if batch.touches_source() {
        match resolve_default_source(mainloop, context) {
            Ok(source) => {
                let mut introspect = context.introspect();
                if let Some(level) = batch.source_level {
                    introspect.set_source_volume_by_index(
                        source.index,
                        &from_level(level, source.channels),
                        None,
                    );
                }
                if batch.source_mute_toggle {
                    introspect.set_source_mute_by_index(source.index, !source.muted, None);
                }
            }
            Err(e) => log::warn!("audio: no default source to apply to: {e}"),
        }
    }

    let mut introspect = context.introspect();
    for &(index, level) in &batch.stream_levels {
        let Some(stream) = last.streams.iter().find(|s| s.index == index) else {
            continue; // gone since the snapshot; the next one will agree
        };
        introspect.set_sink_input_volume(index, &from_level(level, stream.channels), None);
    }
    for &(index, mute) in &batch.stream_mutes {
        introspect.set_sink_input_mute(index, mute, None);
    }
    for (card, profile) in &batch.card_profiles {
        introspect.set_card_profile_by_index(*card, profile, None);
    }
}

/// Which sink and source the server currently calls default.
pub(super) fn default_names(
    mainloop: &mut Mainloop,
    context: &Context,
) -> Result<(String, String), String> {
    let introspect = context.introspect();
    let names = Rc::new(RefCell::new((String::new(), String::new())));
    let done = Rc::new(Cell::new(false));
    let (out, flag) = (names.clone(), done.clone());
    let op = introspect.get_server_info(move |info| {
        *out.borrow_mut() = (
            info.default_sink_name
                .as_deref()
                .unwrap_or_default()
                .to_string(),
            info.default_source_name
                .as_deref()
                .unwrap_or_default()
                .to_string(),
        );
        flag.set(true);
    });
    wait(mainloop, &op, &done)?;
    let names = names.borrow().clone();
    Ok(names)
}

/// The default sink, read at the moment of use rather than taken from the
/// last snapshot.
///
/// The default can move without the panel hearing about it in time:
/// WirePlumber promotes a sink that has just appeared, and a key press in
/// that window would otherwise drive the laptop speakers while the sound
/// plays on the headphones. Two queries against a local socket, about a
/// millisecond with a blocking mainloop. It was four queries and 200 ms
/// before, which is what this module's history is mostly about.
fn resolve_default_sink(mainloop: &mut Mainloop, context: &Context) -> Result<Target, String> {
    let (name, _) = default_names(mainloop, context)?;
    if name.is_empty() {
        return Err("the server names no default sink".into());
    }
    let found = Rc::new(RefCell::new(None));
    let done = Rc::new(Cell::new(false));
    let (out, flag) = (found.clone(), done.clone());
    let introspect = context.introspect();
    let op = introspect.get_sink_info_by_name(&name, move |result| match result {
        ListResult::Item(info) => {
            *out.borrow_mut() = Some(Target {
                index: info.index,
                channels: info.volume.len(),
                level: to_level(&info.volume),
                muted: info.mute,
            });
        }
        ListResult::End | ListResult::Error => flag.set(true),
    });
    wait(mainloop, &op, &done)?;
    let target = found.borrow_mut().take();
    target.ok_or_else(|| format!("no sink named {name}"))
}

/// The default source. See [`resolve_default_sink`].
fn resolve_default_source(mainloop: &mut Mainloop, context: &Context) -> Result<Target, String> {
    let (_, name) = default_names(mainloop, context)?;
    if name.is_empty() {
        return Err("the server names no default source".into());
    }
    let found = Rc::new(RefCell::new(None));
    let done = Rc::new(Cell::new(false));
    let (out, flag) = (found.clone(), done.clone());
    let introspect = context.introspect();
    let op = introspect.get_source_info_by_name(&name, move |result| match result {
        ListResult::Item(info) => {
            *out.borrow_mut() = Some(Target {
                index: info.index,
                channels: info.volume.len(),
                level: to_level(&info.volume),
                muted: info.mute,
            });
        }
        ListResult::End | ListResult::Error => flag.set(true),
    });
    wait(mainloop, &op, &done)?;
    let target = found.borrow_mut().take();
    target.ok_or_else(|| format!("no source named {name}"))
}

/// One level as the server's per-channel volumes.
///
/// The channel count comes from the device being written to rather than
/// being assumed stereo. Both a mono USB speaker and a 5.1 HDMI sink are
/// reachable from this machine, and a two-channel volume is not the volume
/// that was asked for on either.
pub(crate) fn from_level(level: f64, channels: u8) -> ChannelVolumes {
    let channels = channels.clamp(1, ChannelVolumes::CHANNELS_MAX);
    let mut volumes = ChannelVolumes::default();
    volumes.set_len(channels);
    let raw = (level.clamp(0.0, VOLUME_CEILING) * f64::from(Volume::NORMAL.0)).round() as u32;
    volumes.set(channels, Volume(raw));
    volumes
}
