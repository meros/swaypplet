//! What a device is and what it is called, from what the server says about it.

use libpulse_binding as pulse;
use pulse::proplist::Proplist;

use super::DeviceKind;

/// Classify a device from what the server says about it.
pub fn classify(
    form_factor: Option<&str>,
    bus: Option<&str>,
    port: Option<&str>,
    input: bool,
) -> DeviceKind {
    let port = port.unwrap_or_default().to_ascii_lowercase();
    let ff = form_factor.unwrap_or_default();
    if port.contains("hdmi") || port.contains("displayport") || ff == "tv" {
        return DeviceKind::Hdmi;
    }
    if ff == "webcam" {
        return DeviceKind::Webcam;
    }
    if ff == "headset" || ff == "hands-free" || port.contains("headset") {
        return DeviceKind::Headset;
    }
    if ff == "headphone" || port.contains("headphone") {
        return DeviceKind::Headphones;
    }
    if bus == Some("bluetooth") {
        return DeviceKind::Bluetooth;
    }
    if input {
        return DeviceKind::Microphone;
    }
    if bus == Some("usb") {
        return DeviceKind::Usb;
    }
    DeviceKind::Speakers
}

/// The line under a device's name: where it is ("Bluetooth", "USB",
/// "Built-in") and which port, when the port says more than the name.
pub fn detail(bus: Option<&str>, port_description: Option<&str>, name: &str) -> String {
    let place = match bus {
        Some("bluetooth") => "Bluetooth",
        Some("usb") => "USB",
        Some("pci") | Some("isa") => "Built-in",
        Some("network") => "Network",
        _ => "",
    };
    let port = port_description
        .filter(|p| !p.is_empty() && !name.to_lowercase().contains(&p.to_lowercase()));
    match (place, port) {
        ("", None) => String::new(),
        ("", Some(p)) => p.to_string(),
        (place, None) => place.to_string(),
        (place, Some(p)) => format!("{place} · {p}"),
    }
}

/// The most human name a stream has.
///
/// `application.name` is what the application calls itself ("Spotify");
/// `media.name` is what it is playing, which changes every track and makes
/// a settings row jump. Name first, media only when there is nothing else.
pub(crate) fn stream_name(proplist: &Proplist, fallback: Option<&str>) -> String {
    proplist
        .get_str("application.name")
        .or_else(|| proplist.get_str("application.process.binary"))
        .or_else(|| fallback.map(str::to_string))
        .unwrap_or_else(|| "Unknown".into())
}

/// What the server says about a node, for [`device_name`].
pub struct NodeNames<'a> {
    /// `description`: "Creative Pebble X Analog Stereo".
    pub description: &'a str,
    /// `node.nick`: "HDMI 1", "Creative Pebble X", or the useless "Pro 2".
    pub nick: Option<&'a str>,
    /// The card's `device.description`: "Core Ultra 200V Series Processors
    /// HD Audio", or for Bluetooth the BlueZ alias.
    pub card: Option<&'a str>,
    pub bluetooth: bool,
}

/// The automatic name for an output or input.
///
/// - Bluetooth: the card's description, which WirePlumber takes from the
///   BlueZ alias, so a device renamed in the Bluetooth page reads the same.
/// - A description that is the SoC's audio controller plus a port number
///   ("Core Ultra 200V Series Processors HD Audio Pro 5") says nothing; the
///   node's nick ("HDMI 1") does, unless the nick is the same port number
///   ("Pro 2"), in which case the description stays.
/// - Otherwise the description without its profile ("Analog Stereo",
///   "Digital Stereo (IEC958)", …) and without a known controller prefix.
pub fn device_name(n: &NodeNames) -> String {
    if n.bluetooth
        && let Some(card) = n.card.map(str::trim).filter(|c| !c.is_empty())
    {
        return card.to_string();
    }
    let description = strip_profile(n.description);
    let nick = n
        .nick
        .map(str::trim)
        .filter(|nick| !nick.is_empty() && !is_pro_port(nick));
    let controller = n
        .card
        .map(str::trim)
        .filter(|c| is_controller(c) && description.starts_with(c));
    if controller.is_some()
        && let Some(nick) = nick
    {
        return nick.to_string();
    }
    clean_device_name(description)
}

/// "Pro", "Pro 2", "Pro 31": ALSA's UCM-less port names, a number and
/// nothing a person can use.
fn is_pro_port(nick: &str) -> bool {
    nick.strip_prefix("Pro")
        .is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit()))
}

/// A card described as its audio controller rather than as a product.
fn is_controller(card: &str) -> bool {
    const MARKS: [&str; 6] = [
        "HD Audio",
        "High Definition Audio",
        "Audio Controller",
        "Smart Sound",
        "cAVS",
        "HDMI/DP Audio",
    ];
    MARKS.iter().any(|m| card.contains(m))
}

/// The description without the profile PulseAudio appends to it.
fn strip_profile(description: &str) -> &str {
    const PROFILES: [&str; 11] = [
        " Analog Stereo",
        " Analog Mono",
        " Analog Surround 2.1",
        " Analog Surround 4.0",
        " Analog Surround 5.1",
        " Analog Surround 7.1",
        " Digital Stereo (IEC958)",
        " Digital Stereo (HDMI)",
        " Digital Surround 5.1 (IEC958)",
        " Multichannel",
        " Mono",
    ];
    let d = description.trim();
    PROFILES
        .iter()
        .find_map(|p| d.strip_suffix(p))
        .filter(|rest| !rest.trim().is_empty())
        .unwrap_or(d)
        .trim()
}

/// Strip the audio controller's model name off a device description.
///
/// Moved here from the old `wpctl` parser unchanged: the names come from
/// ALSA either way, and "Lunar Lake-M HD Audio Controller Speaker" is the
/// hardware's name for itself rather than anything a person picking an
/// output needs to read.
pub fn clean_device_name(name: &str) -> String {
    const PREFIXES: &[&str] = &[
        "Alder Lake PCH-P High Definition Audio ",
        "Alder Lake-S PCH High Definition Audio ",
        "Alderlake-S HD Audio ",
        "Broadwell-U Audio Controller ",
        "Cannon Lake PCH cAVS ",
        "Comet Lake PCH cAVS ",
        "Ice Lake-LP Smart Sound Technology Audio Controller ",
        "Jasper Lake HD Audio ",
        "Lunar Lake-M HD Audio Controller ",
        "Meteor Lake-P HD Audio Controller ",
        "Raptor Lake-P/U/H cAVS ",
        "Skylake Audio Controller ",
        "Tiger Lake-LP Smart Sound Technology Audio Controller ",
        "Tiger Lake-H HD Audio Controller ",
        "Wildcat Point-LP High Definition Audio Controller ",
        "Intel High Definition Audio ",
        "Intel HD Audio ",
        "AMD Rembrandt Radeon High Definition Audio ",
        "AMD Renoir Radeon High Definition Audio ",
        "AMD Navi 21/23 HDMI/DP Audio ",
        "AMD Navi 31 HDMI/DP Audio ",
        "Raven/Raven2/Fenghuang HDMI/DP Audio ",
        "Starship/Matisse HD Audio Controller ",
        "AMD High Definition Audio ",
        "AMD HD Audio ",
        "NVIDIA High Definition Audio ",
        "NVIDIA HD Audio ",
    ];

    for prefix in PREFIXES {
        if let Some(rest) = name.strip_prefix(prefix) {
            let cleaned = rest.trim();
            if !cleaned.is_empty() {
                return cleaned.to_string();
            }
        }
    }

    name.trim().to_string()
}
