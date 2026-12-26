//! Keyboard, touchpad and mouse, and the steps of the volume and brightness keys.

use serde::{Deserialize, Serialize};

use super::{VOLUME_CEILING, yes};

/// The volume and brightness keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keys {
    /// Percent per press.
    #[serde(default = "Keys::default_step")]
    pub volume_step: u8,
    #[serde(default = "Keys::default_step")]
    pub brightness_step: u8,
    /// Let the volume keys go past 100 %, to the 150 % the sound server
    /// allows. Off, both the keys and the panel's slider stop at 100.
    #[serde(default = "yes")]
    pub volume_boost: bool,
}

impl Keys {
    fn default_step() -> u8 {
        5
    }

    /// The ceiling as a fraction, which is what the audio path speaks.
    pub fn volume_ceiling(&self) -> f64 {
        if self.volume_boost {
            VOLUME_CEILING
        } else {
            1.0
        }
    }

    pub(super) fn sanitized(self) -> Keys {
        Keys {
            volume_step: self.volume_step.clamp(1, 25),
            brightness_step: self.brightness_step.clamp(1, 25),
            ..self
        }
    }
}

impl Default for Keys {
    fn default() -> Self {
        Keys {
            volume_step: 5,
            brightness_step: 5,
            volume_boost: true,
        }
    }
}

/// libinput's acceleration curve, spelled as sway's `accel_profile` takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccelProfile {
    Adaptive,
    Flat,
}

/// How a touchpad without buttons makes a right or middle click, spelled as
/// sway's `click_method` takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickMethod {
    None,
    ButtonAreas,
    Clickfinger,
}

/// How a touchpad scrolls, spelled as sway's `scroll_method` takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollMethod {
    None,
    TwoFinger,
    Edge,
    OnButtonDown,
}

/// Keyboard, touchpad and mouse, sent to sway by device type
/// (`posture_devices::input`). Every field is optional, and `None` leaves the sway
/// config's own `input` block in force for that one knob: the section holds
/// only what was changed here, so it never fights the config over the rest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Input {
    /// Keyboard layouts in switch order, in xkb's spelling: `se`,
    /// `us(dvorak)` for a variant.
    #[serde(default)]
    pub layouts: Option<Vec<String>>,
    /// The `grp:` xkb option that switches layout, `grp:win_space_toggle`;
    /// empty for none.
    #[serde(default)]
    pub layout_switch: Option<String>,
    /// The xkb option for Caps Lock, `caps:escape`, `ctrl:nocaps`; empty for
    /// Caps Lock as itself.
    #[serde(default)]
    pub caps: Option<String>,
    /// Milliseconds a key is held before it repeats.
    #[serde(default)]
    pub repeat_delay_ms: Option<u32>,
    /// Repeats per second.
    #[serde(default)]
    pub repeat_rate: Option<u32>,
    #[serde(default)]
    pub touchpad_tap: Option<bool>,
    #[serde(default)]
    pub touchpad_natural_scroll: Option<bool>,
    /// libinput's pointer speed, −1 to 1.
    #[serde(default)]
    pub touchpad_speed: Option<f64>,
    #[serde(default)]
    pub touchpad_accel_profile: Option<AccelProfile>,
    /// Disable while typing.
    #[serde(default)]
    pub touchpad_dwt: Option<bool>,
    #[serde(default)]
    pub touchpad_click_method: Option<ClickMethod>,
    #[serde(default)]
    pub touchpad_scroll_method: Option<ScrollMethod>,
    #[serde(default)]
    pub mouse_speed: Option<f64>,
    #[serde(default)]
    pub mouse_accel_profile: Option<AccelProfile>,
    #[serde(default)]
    pub mouse_natural_scroll: Option<bool>,
}

impl Input {
    pub const REPEAT_DELAY_MS: (u32, u32) = (100, 1000);
    pub const REPEAT_RATE: (u32, u32) = (1, 100);

    /// An xkb name as sway will be handed it inside double quotes: letters,
    /// digits and the punctuation xkb names use, nothing that could end the
    /// quote or the command.
    pub fn is_xkb_name(s: &str) -> bool {
        s.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '(' | ')' | ':' | '+' | '.')
        })
    }

    pub(super) fn sanitized(self) -> Input {
        let speed = |s: Option<f64>| s.filter(|v| v.is_finite()).map(|v| v.clamp(-1.0, 1.0));
        let name = |s: Option<String>| s.filter(|v| Self::is_xkb_name(v));
        Input {
            layouts: self
                .layouts
                .map(|l| {
                    l.into_iter()
                        .filter(|n| !n.is_empty() && Self::is_xkb_name(n))
                        .collect::<Vec<_>>()
                })
                .filter(|l| !l.is_empty()),
            layout_switch: name(self.layout_switch),
            caps: name(self.caps),
            repeat_delay_ms: self
                .repeat_delay_ms
                .map(|v| v.clamp(Self::REPEAT_DELAY_MS.0, Self::REPEAT_DELAY_MS.1)),
            repeat_rate: self
                .repeat_rate
                .map(|v| v.clamp(Self::REPEAT_RATE.0, Self::REPEAT_RATE.1)),
            touchpad_speed: speed(self.touchpad_speed),
            mouse_speed: speed(self.mouse_speed),
            ..self
        }
    }
}
