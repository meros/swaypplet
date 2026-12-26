//! One read of the server: its devices, cards and streams as an [`AudioState`].

use std::cell::RefCell;
use std::rc::Rc;

use libpulse_binding as pulse;
use pulse::callbacks::ListResult;
use pulse::context::Context;
use pulse::mainloop::standard::Mainloop;
use pulse::volume::{ChannelVolumes, Volume};

use super::apply::default_names;
use super::names::{NodeNames, classify, detail, device_name, stream_name};
use super::thread::{METER_NAME, wait};
use super::{AudioState, Card, Device, Profile, Stream, VolumeState};

/// What the server says about one sink or source, as plain data for
/// [`device`].
#[derive(Debug, Default)]
pub(super) struct NodeInfo {
    /// `name`: what selecting a default takes.
    pub(super) id: String,
    pub(super) description: Option<String>,
    pub(super) index: u32,
    pub(super) channels: u8,
    pub(super) level: f64,
    pub(super) muted: bool,
    pub(super) form_factor: Option<String>,
    pub(super) bus: Option<String>,
    /// `node.nick`.
    pub(super) nick: Option<String>,
    /// The card's `device.description`.
    pub(super) card_description: Option<String>,
    pub(super) port_name: Option<String>,
    pub(super) port_description: Option<String>,
    /// False when the active port reports nothing plugged in.
    pub(super) port_available: bool,
    pub(super) card: Option<u32>,
}

/// A [`NodeInfo`] out of a `SinkInfo` or a `SourceInfo`, which carry the
/// same fields under the same names without sharing a type.
macro_rules! node_info {
    ($info:expr) => {{
        let info = $info;
        let port = info.active_port.as_deref();
        NodeInfo {
            id: info.name.as_deref().unwrap_or_default().to_string(),
            description: info.description.as_deref().map(str::to_string),
            index: info.index,
            channels: info.volume.len(),
            level: to_level(&info.volume),
            muted: info.mute,
            form_factor: info.proplist.get_str("device.form_factor"),
            bus: info.proplist.get_str("device.bus"),
            nick: info.proplist.get_str("node.nick"),
            card_description: info.proplist.get_str("device.description"),
            port_name: port.and_then(|p| p.name.as_deref()).map(str::to_string),
            port_description: port
                .and_then(|p| p.description.as_deref())
                .map(str::to_string),
            port_available: port.is_none_or(|p| p.available != pulse::def::PortAvailable::No),
            card: info.card,
        }
    }};
}
/// Everything, in four queries.
pub(super) fn read(mainloop: &mut Mainloop, context: &Context) -> Result<AudioState, String> {
    let introspect = context.introspect();

    // The server tells us which sink and source are default; the device
    // lists then mark themselves rather than the panel guessing from names.
    let (default_sink, default_source) = default_names(mainloop, context)?;

    let sinks = Rc::new(RefCell::new(Vec::new()));
    {
        let sinks = sinks.clone();
        let done = Rc::new(std::cell::Cell::new(false));
        let flag = done.clone();
        let default = default_sink.clone();
        let op = introspect.get_sink_info_list(move |result| match result {
            ListResult::Item(info) => {
                sinks
                    .borrow_mut()
                    .push(device(&node_info!(info), &default, false));
            }
            ListResult::End | ListResult::Error => flag.set(true),
        });
        wait(mainloop, &op, &done)?;
    }

    let sources = Rc::new(RefCell::new(Vec::new()));
    {
        let sources = sources.clone();
        let done = Rc::new(std::cell::Cell::new(false));
        let flag = done.clone();
        let default = default_source.clone();
        let op = introspect.get_source_info_list(move |result| match result {
            ListResult::Item(info) => {
                // Monitors are the output looped back; they are not
                // microphones and listing them makes the source picker a
                // mirror of the sink picker.
                if info.monitor_of_sink.is_some() {
                    return;
                }
                sources
                    .borrow_mut()
                    .push(device(&node_info!(info), &default, true));
            }
            ListResult::End | ListResult::Error => flag.set(true),
        });
        wait(mainloop, &op, &done)?;
    }

    let streams = Rc::new(RefCell::new(Vec::new()));
    {
        let streams = streams.clone();
        let done = Rc::new(std::cell::Cell::new(false));
        let flag = done.clone();
        let op = introspect.get_sink_input_info_list(move |result| match result {
            ListResult::Item(info) => streams.borrow_mut().push(Stream {
                index: info.index,
                channels: info.volume.len(),
                name: stream_name(&info.proplist, info.name.as_deref()),
                volume: VolumeState {
                    volume: to_level(&info.volume),
                    muted: info.mute,
                },
                recording: false,
                icon: info.proplist.get_str("application.icon_name"),
            }),
            ListResult::End | ListResult::Error => flag.set(true),
        });
        wait(mainloop, &op, &done)?;
    }

    let recorders = Rc::new(RefCell::new(Vec::new()));
    {
        let recorders = recorders.clone();
        let done = Rc::new(std::cell::Cell::new(false));
        let flag = done.clone();
        let op = introspect.get_source_output_info_list(move |result| match result {
            ListResult::Item(info) => {
                // The server's own monitoring streams are not an application
                // listening to the room, and a meter that watched itself
                // would light the indicator permanently.
                let is_monitor = info
                    .proplist
                    .get_str("media.class")
                    .is_some_and(|c| c.contains("Monitor"));
                // Nor is the input meter's own stream (`Command::Meter`).
                if is_monitor || info.name.as_deref() == Some(METER_NAME) {
                    return;
                }
                recorders.borrow_mut().push(Stream {
                    index: info.index,
                    channels: info.volume.len(),
                    name: stream_name(&info.proplist, info.name.as_deref()),
                    volume: VolumeState {
                        volume: to_level(&info.volume),
                        muted: info.mute,
                    },
                    recording: true,
                    icon: info.proplist.get_str("application.icon_name"),
                });
            }
            ListResult::End | ListResult::Error => flag.set(true),
        });
        wait(mainloop, &op, &done)?;
    }

    // Bluetooth cards and their profiles, for the switch between
    // high-quality playback and the headset profile with its microphone.
    let cards = Rc::new(RefCell::new(Vec::new()));
    {
        let cards = cards.clone();
        let done = Rc::new(std::cell::Cell::new(false));
        let flag = done.clone();
        let op = introspect.get_card_info_list(move |result| match result {
            ListResult::Item(info) => {
                if info.proplist.get_str("device.bus").as_deref() != Some("bluetooth") {
                    return;
                }
                cards.borrow_mut().push(Card {
                    index: info.index,
                    profiles: info
                        .profiles
                        .iter()
                        .filter(|p| p.name.as_deref() != Some("off"))
                        .map(|p| Profile {
                            name: p.name.as_deref().unwrap_or_default().to_string(),
                            description: p.description.as_deref().unwrap_or_default().to_string(),
                            available: p.available,
                        })
                        .collect(),
                    active: info
                        .active_profile
                        .as_ref()
                        .and_then(|p| p.name.as_deref())
                        .map(str::to_string),
                });
            }
            ListResult::End | ListResult::Error => flag.set(true),
        });
        wait(mainloop, &op, &done)?;
    }

    let sinks = sinks.borrow().clone();
    let sources = sources.borrow().clone();

    Ok(AudioState {
        sink: sinks
            .iter()
            .find(|d| d.is_default)
            .map(|d| d.volume.clone()),
        source: sources
            .iter()
            .find(|d| d.is_default)
            .map(|d| d.volume.clone()),
        sinks,
        sources,
        streams: streams.borrow().clone(),
        recorders: recorders.borrow().clone(),
        cards: cards.borrow().clone(),
        connected: true,
    })
}

/// The [`Device`] a sink (`input: false`) or source is. `default` is the
/// server's default of that kind.
pub(super) fn device(n: &NodeInfo, default: &str, input: bool) -> Device {
    let description = n.description.clone().unwrap_or_else(|| n.id.clone());
    let bluetooth = n.bus.as_deref() == Some("bluetooth");
    let name = device_name(&NodeNames {
        description: &description,
        nick: n.nick.as_deref(),
        card: n.card_description.as_deref(),
        bluetooth,
    });
    Device {
        is_default: n.id == default,
        index: n.index,
        channels: n.channels,
        kind: classify(
            n.form_factor.as_deref(),
            n.bus.as_deref(),
            n.port_name.as_deref(),
            input,
        ),
        detail: detail(n.bus.as_deref(), n.port_description.as_deref(), &name),
        card: n.card,
        available: n.port_available,
        name,
        description,
        bluetooth,
        id: n.id.clone(),
        volume: VolumeState {
            volume: n.level,
            muted: n.muted,
        },
    }
}

/// The server's per-channel volumes as one 0.0–1.5 number.
///
/// Maximum rather than average: a balance set off-centre should not read as
/// quieter than it is, and the slider writes every channel anyway.
pub(crate) fn to_level(volumes: &ChannelVolumes) -> f64 {
    let max = volumes.max().0;
    f64::from(max) / f64::from(Volume::NORMAL.0)
}
