// Volume / speaker
pub const SPEAKER_HIGH: &str = "󰕾";
pub const SPEAKER_MED: &str = "󰖀";
pub const SPEAKER_LOW: &str = "󰕿";
pub const SPEAKER_MUTED: &str = "󰖁";

// Microphone
pub const MIC: &str = "󰍬";
pub const MIC_MUTED: &str = "󰍭";

// Brightness
pub const BRIGHTNESS: &str = "󰃟";

// Notifications
pub const NOTIFICATION: &str = "󰂚";
pub const NOTIFICATION_CLEAR: &str = "󰂛";
pub const CLOSE: &str = "󰅖";

// Bar
/// The start button on NixOS: its snowflake.
pub const START_NIXOS: &str = "\u{f313}";
/// The start button elsewhere: a grid of apps.
pub const START: &str = "\u{f003b}";

// Display / monitor
pub const DISPLAY: &str = "󰍹";
/// A display profile: a saved layout of screens.
pub const DISPLAY_PROFILE: &str = "󰍺";
/// Move up one place in an ordered list.
pub const RAISE: &str = "󰁝";
/// Move down one place in an ordered list.
pub const LOWER: &str = "󰁅";

// Media controls
pub const MEDIA_PREV: &str = "󰒮";
pub const MEDIA_PLAY: &str = "󰐊";
pub const MEDIA_PAUSE: &str = "󰏤";
pub const MEDIA_NEXT: &str = "󰒭";

// Clipboard
pub const CLIPBOARD: &str = "󰅍";

// Runner / terminal
pub const TERMINAL: &str = "󰆍";

// Fingerprint (lock, greeter, polkit, user rows — keep in sync everywhere)
pub const FINGERPRINT: &str = "\u{f0237}";

// User switching
pub const SWITCH_USER: &str = "󰓤";

// Keyboard indicators
pub const CAPS_ON: &str = "A";
pub const CAPS_OFF: &str = "a";
pub const NUM_ON: &str = "1";
pub const NUM_OFF: &str = "#";

/// Pick the right volume/mic icon based on level and mute state.
pub fn volume_icon(volume: f64, muted: bool, is_mic: bool) -> &'static str {
    if is_mic {
        return if muted { MIC_MUTED } else { MIC };
    }
    if muted {
        SPEAKER_MUTED
    } else if volume < 0.34 {
        SPEAKER_LOW
    } else if volume < 0.67 {
        SPEAKER_MED
    } else {
        SPEAKER_HIGH
    }
}

// ── Devices (audio outputs and inputs, Bluetooth) ───────────────────────────
pub const SPEAKERS: &str = "󰓃";
pub const HEADPHONES: &str = "󰋋";
pub const HEADSET: &str = "󰋎";
pub const TV: &str = "󰔂";
pub const USB: &str = "󰕓";
pub const WEBCAM: &str = "󰄀";
pub const BLUETOOTH: &str = "󰂯";
pub const BLUETOOTH_OFF: &str = "󰂲";
pub const BLUETOOTH_CONNECTED: &str = "󰂱";
pub const KEYBOARD: &str = "󰌌";
pub const MOUSE: &str = "󰍽";
pub const PHONE: &str = "󰏲";
pub const WATCH: &str = "󰖉";
pub const GAMEPAD: &str = "󰊴";
pub const COMPUTER: &str = "󰟀";

/// A battery glyph for a percentage, in tenths.
pub fn battery(percent: u8) -> &'static str {
    const STEPS: [&str; 11] = ["󰂎", "󰁺", "󰁻", "󰁼", "󰁽", "󰁾", "󰁿", "󰂀", "󰂁", "󰂂", "󰁹"];
    STEPS[usize::from(percent.min(100)).div_ceil(10).min(10)]
}
