//! Names, kinds, levels, batches, and a device read from the server's answer.

use super::apply::{Batch, from_level};
use super::names::{NodeNames, classify, clean_device_name, device_name};
use super::read::{NodeInfo, device, to_level};

use super::*;

fn named(description: &str, nick: Option<&str>, card: Option<&str>) -> String {
    device_name(&NodeNames {
        description,
        nick,
        card,
        bluetooth: false,
    })
}

const SOC: &str = "Core Ultra 200V Series Processors HD Audio";

#[test]
fn profile_suffixes_are_stripped() {
    assert_eq!(
        named(
            "Creative Pebble X Analog Stereo",
            Some("Creative Pebble X"),
            Some("Creative Pebble X")
        ),
        "Creative Pebble X"
    );
    assert_eq!(
        named(
            "ThinkPad USB-C Dock Audio Mono",
            None,
            Some("ThinkPad USB-C Dock Audio")
        ),
        "ThinkPad USB-C Dock Audio"
    );
    assert_eq!(
        named("OBSBOT Tiny 2 Digital Stereo (IEC958)", None, None),
        "OBSBOT Tiny 2"
    );
    // A name that is only a profile stays.
    assert_eq!(named("Analog Stereo", None, None), "Analog Stereo");
}

#[test]
fn a_soc_port_takes_its_nick_unless_the_nick_is_a_port_number() {
    assert_eq!(
        named(&format!("{SOC} Pro 5"), Some("HDMI 1"), Some(SOC)),
        "HDMI 1"
    );
    assert_eq!(
        named(&format!("{SOC} Pro 31"), Some("Pro 31"), Some(SOC)),
        format!("{SOC} Pro 31")
    );
    assert_eq!(
        named(&format!("{SOC} Pro"), Some("Pro"), Some(SOC)),
        format!("{SOC} Pro")
    );
    // A description WirePlumber already made readable wins over the nick.
    assert_eq!(
        named("Internal Speakers", Some("Pro 2"), Some(SOC)),
        "Internal Speakers"
    );
    // A product's own nick is not used over its description.
    assert_eq!(
        named(
            "Jabra Evolve 65 Mono",
            Some("Evolve"),
            Some("Jabra Evolve 65")
        ),
        "Jabra Evolve 65"
    );
}

#[test]
fn bluetooth_reads_the_alias() {
    let n = NodeNames {
        description: "WH-1000XM4",
        nick: Some("WH-1000XM4"),
        card: Some("Kitchen headphones"),
        bluetooth: true,
    };
    assert_eq!(device_name(&n), "Kitchen headphones");
}

#[test]
fn a_level_survives_the_round_trip_to_the_server_and_back() {
    for channels in [1, 2, 6] {
        for level in [0.0, 0.25, 0.5, 1.0, 1.5] {
            let back = to_level(&from_level(level, channels));
            assert!(
                (back - level).abs() < 0.001,
                "{level} on {channels}ch came back as {back}"
            );
        }
    }
}

#[test]
fn a_write_carries_the_device_s_own_channel_count() {
    // A mismatch is not a rounding error: the server takes the volume
    // as written, and a stereo pair aimed at a 5.1 sink leaves four
    // channels untouched.
    for channels in [1, 2, 6, 8] {
        assert_eq!(from_level(0.5, channels).len(), channels);
    }
    assert_eq!(from_level(0.5, 0).len(), 1, "a device has at least one");
}

#[test]
fn a_level_above_the_over_amplification_ceiling_is_clamped() {
    assert!((to_level(&from_level(9.0, 2)) - 1.5).abs() < 0.001);
}

#[test]
fn controller_names_are_stripped_from_device_descriptions() {
    assert_eq!(
        clean_device_name("Lunar Lake-M HD Audio Controller Speaker"),
        "Speaker"
    );
    assert_eq!(clean_device_name("  Jabra Evolve 65  "), "Jabra Evolve 65");
}

#[test]
fn a_name_that_is_only_a_prefix_keeps_the_original() {
    // Stripping would leave nothing, and an unnamed row is worse than a
    // long one.
    assert_eq!(clean_device_name("Intel HD Audio "), "Intel HD Audio");
}

#[test]
fn devices_are_classified_from_the_servers_own_properties() {
    use DeviceKind::*;
    assert_eq!(
        classify(Some("headphone"), Some("bluetooth"), None, false),
        Headphones
    );
    assert_eq!(
        classify(Some("headset"), Some("bluetooth"), None, true),
        Headset
    );
    assert_eq!(
        classify(None, Some("pci"), Some("[Out] HDMI1"), false),
        Hdmi
    );
    assert_eq!(
        classify(None, Some("pci"), Some("analog-output-headphones"), false),
        Headphones
    );
    assert_eq!(
        classify(None, Some("pci"), Some("[Out] Speaker"), false),
        Speakers
    );
    assert_eq!(classify(None, Some("usb"), None, false), Usb);
    assert_eq!(classify(None, Some("bluetooth"), None, false), Bluetooth);
    assert_eq!(classify(Some("webcam"), Some("usb"), None, true), Webcam);
    assert_eq!(
        classify(None, Some("pci"), Some("[In] Mic1"), true),
        Microphone
    );
}

#[test]
fn the_detail_line_says_where_and_which_port() {
    assert_eq!(detail(Some("bluetooth"), None, "WH-1000XM5"), "Bluetooth");
    assert_eq!(
        detail(Some("pci"), Some("Headphones"), "Speakers"),
        "Built-in · Headphones"
    );
    // A port the name already says is not repeated.
    assert_eq!(detail(Some("pci"), Some("Speaker"), "Speaker"), "Built-in");
    assert_eq!(detail(None, None, "X"), "");
}

#[test]
fn a_key_burst_folds_into_one_summed_step() {
    let b = Batch::fold([0.05, 0.05, -0.02].map(Command::AdjustSinkVolume));
    assert!((b.sink_delta - 0.08).abs() < 1e-9);
    assert_eq!(b.sink_level, None);
    assert!(b.touches_sink() && !b.touches_source());
}

#[test]
fn an_absolute_level_supersedes_the_steps_before_it_but_not_after() {
    let b = Batch::fold([
        Command::AdjustSinkVolume(0.1),
        Command::SetSinkVolume(0.4),
        Command::AdjustSinkVolume(0.05),
    ]);
    assert_eq!(b.sink_level, Some(0.4));
    assert!((b.sink_delta - 0.05).abs() < 1e-9);
}

#[test]
fn mute_toggles_cancel_in_pairs() {
    let b = Batch::fold([Command::ToggleSinkMute, Command::ToggleSinkMute]);
    assert!(!b.sink_mute_toggle);
    assert!(b.is_empty());
    let b = Batch::fold([
        Command::ToggleSourceMute,
        Command::ToggleSourceMute,
        Command::ToggleSourceMute,
    ]);
    assert!(b.source_mute_toggle && b.touches_source());
}

#[test]
fn the_last_write_wins_per_stream_card_and_default() {
    let b = Batch::fold([
        Command::SetStreamVolume {
            index: 1,
            level: 0.2,
        },
        Command::SetStreamVolume {
            index: 2,
            level: 0.3,
        },
        Command::SetStreamVolume {
            index: 1,
            level: 0.9,
        },
        Command::SetStreamMute {
            index: 2,
            mute: true,
        },
        Command::SetStreamMute {
            index: 2,
            mute: false,
        },
        Command::SetCardProfile {
            card: 5,
            profile: "a2dp".into(),
        },
        Command::SetCardProfile {
            card: 5,
            profile: "hfp".into(),
        },
        Command::SetDefaultSink("a".into()),
        Command::SetDefaultSink("b".into()),
        Command::Meter(true),
        Command::Meter(false),
    ]);
    assert_eq!(b.stream_levels, [(1, 0.9), (2, 0.3)]);
    assert_eq!(b.stream_mutes, [(2, false)]);
    assert_eq!(b.card_profiles, [(5, "hfp".to_string())]);
    assert_eq!(b.default_sink.as_deref(), Some("b"));
    assert_eq!(b.meter, Some(false));
    assert!(!b.is_empty());
}

#[test]
fn nothing_queued_is_an_empty_batch() {
    assert!(Batch::fold([]).is_empty());
    assert!(!Batch::fold([Command::Meter(true)]).is_empty());
}

fn sink_info(id: &str) -> NodeInfo {
    NodeInfo {
        id: id.into(),
        description: Some("Creative Pebble X Analog Stereo".into()),
        index: 7,
        channels: 2,
        level: 0.5,
        bus: Some("usb".into()),
        card_description: Some("Creative Pebble X".into()),
        port_name: Some("analog-output-speaker".into()),
        port_description: Some("Speakers".into()),
        port_available: true,
        card: Some(3),
        ..NodeInfo::default()
    }
}

#[test]
fn a_node_becomes_a_device_marked_default_by_name() {
    let d = device(&sink_info("alsa_output.usb"), "alsa_output.usb", false);
    assert!(d.is_default);
    assert_eq!(d.name, "Creative Pebble X");
    assert_eq!(d.description, "Creative Pebble X Analog Stereo");
    assert_eq!(d.kind, DeviceKind::Usb);
    assert_eq!(d.detail, "USB · Speakers");
    assert_eq!((d.index, d.channels, d.card), (7, 2, Some(3)));
    assert_eq!(d.volume.volume, 0.5);
    assert!(!d.bluetooth && d.available);
    assert!(!device(&sink_info("other"), "alsa_output.usb", false).is_default);
}

#[test]
fn a_node_without_a_description_is_named_by_its_id_and_an_input_is_a_microphone() {
    let n = NodeInfo {
        id: "alsa_input.pci".into(),
        bus: Some("pci".into()),
        ..NodeInfo::default()
    };
    let d = device(&n, "", true);
    assert_eq!(d.description, "alsa_input.pci");
    assert_eq!(d.kind, DeviceKind::Microphone);
    assert!(!d.available, "a port reported unplugged");
}

#[test]
fn the_microphone_indicator_follows_the_recorder_list() {
    let mut state = AudioState::default();
    assert!(!state.microphone_in_use());

    state.recorders.push(Stream {
        index: 1,
        channels: 1,
        name: "Google Chrome".into(),
        volume: VolumeState::default(),
        recording: true,
        icon: None,
    });
    assert!(state.microphone_in_use());
    assert_eq!(state.recorder_names(), vec!["Google Chrome"]);
}

#[test]
fn one_application_recording_twice_is_named_once() {
    let stream = |name: &str, index| Stream {
        index,
        channels: 1,
        name: name.into(),
        volume: VolumeState::default(),
        recording: true,
        icon: None,
    };
    let state = AudioState {
        recorders: vec![stream("Chrome", 1), stream("Chrome", 2), stream("Zoom", 3)],
        ..Default::default()
    };
    assert_eq!(state.recorder_names(), vec!["Chrome", "Zoom"]);
}
