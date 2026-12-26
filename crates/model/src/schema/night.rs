//! Day and night: when they are, and the night light.

use serde::{Deserialize, Serialize};

use super::yes;

/// When the night light is on (`posture_ambient::gamma`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NightSchedule {
    /// Warm at night, across the dusk and the dawn [`Daylight`] draws: the
    /// sun at its location with its offsets, or its fixed times. The same
    /// day and night the automatic mode follows.
    #[default]
    Sun,
    /// Warm all day.
    Always,
}

/// The night light: a colour temperature the compositor applies to every
/// output, in place of gammastep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NightLight {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub schedule: NightSchedule,
    /// The night's colour temperature in kelvin, 1700–6500. The day is
    /// 6500 K, which is no change at all.
    #[serde(default = "NightLight::default_night_k")]
    pub night_k: u32,
}

impl NightLight {
    pub const MIN_K: u32 = 1700;
    pub const DAY_K: u32 = 6500;

    fn default_night_k() -> u32 {
        3500
    }

    pub(super) fn sanitized(self) -> NightLight {
        NightLight {
            night_k: self.night_k.clamp(Self::MIN_K, Self::DAY_K),
            ..self
        }
    }
}

impl Default for NightLight {
    fn default() -> Self {
        NightLight {
            enabled: true,
            schedule: NightSchedule::Sun,
            night_k: Self::default_night_k(),
        }
    }
}

/// When day and night are, for the two things that follow them: the
/// automatic mode and the night light (`posture_ui::theme::sun`). One section, so the
/// theme darkens and the screen warms at the same moment.
///
/// The sun decides, at the place picked on the Look pane's map: sunrise and
/// sunset are instants in UTC that follow from a latitude and a longitude,
/// whatever the local clock's time zone says. Until a place is picked there
/// is no sun to follow. The switches move that: a location of your own,
/// sunrise and sunset shifted earlier or later, or fixed clock times instead
/// of the sun.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Daylight {
    /// Day and night at the clock times below instead of by the sun. Off,
    /// every `day_*`/`night_*` field is inert.
    #[serde(default)]
    pub fixed_times: bool,
    /// When the day starts, local time: the mode turns light and the night
    /// light has cooled back to day.
    #[serde(default = "Daylight::default_day_from_h")]
    pub day_from_h: u8,
    #[serde(default)]
    pub day_from_m: u8,
    /// When the night starts: the mode turns dark and the night light is
    /// most of the way warm.
    #[serde(default = "Daylight::default_night_from_h")]
    pub night_from_h: u8,
    #[serde(default)]
    pub night_from_m: u8,
    /// Where the sun is computed for, picked on the map: degrees, north
    /// positive, −90–90. `null` until a place is picked.
    #[serde(default)]
    pub latitude: Option<f64>,
    /// Degrees, east positive, −180–180.
    #[serde(default)]
    pub longitude: Option<f64>,
    /// Minutes to move sunrise by: negative is earlier, positive later.
    /// −180–180; 0 is the sun as it is.
    #[serde(default)]
    pub sunrise_offset_m: i16,
    /// Minutes to move sunset by, the same way.
    #[serde(default)]
    pub sunset_offset_m: i16,
}

impl Daylight {
    pub const MAX_OFFSET_M: i16 = 180;

    fn default_day_from_h() -> u8 {
        7
    }
    fn default_night_from_h() -> u8 {
        21
    }

    /// Clamped rather than rejected, like `Idle`'s window: a typo in the
    /// file costs a wrong time, never the section.
    pub(super) fn sanitized(self) -> Daylight {
        let finite =
            |v: Option<f64>, max: f64| v.filter(|v| v.is_finite()).map(|v| v.clamp(-max, max));
        Daylight {
            day_from_h: self.day_from_h.min(23),
            day_from_m: self.day_from_m.min(59),
            night_from_h: self.night_from_h.min(23),
            night_from_m: self.night_from_m.min(59),
            latitude: finite(self.latitude, 90.0),
            longitude: finite(self.longitude, 180.0),
            sunrise_offset_m: self
                .sunrise_offset_m
                .clamp(-Self::MAX_OFFSET_M, Self::MAX_OFFSET_M),
            sunset_offset_m: self
                .sunset_offset_m
                .clamp(-Self::MAX_OFFSET_M, Self::MAX_OFFSET_M),
            ..self
        }
    }

    /// The day's start as minutes since midnight.
    pub fn day_from(&self) -> u16 {
        u16::from(self.day_from_h) * 60 + u16::from(self.day_from_m)
    }

    /// The picked place, when both halves of it are there.
    pub fn place(&self) -> Option<(f64, f64)> {
        Some((self.latitude?, self.longitude?))
    }

    /// The night's start as minutes since midnight.
    pub fn night_from(&self) -> u16 {
        u16::from(self.night_from_h) * 60 + u16::from(self.night_from_m)
    }
}

impl Default for Daylight {
    fn default() -> Self {
        Daylight {
            fixed_times: false,
            day_from_h: Self::default_day_from_h(),
            day_from_m: 0,
            night_from_h: Self::default_night_from_h(),
            night_from_m: 0,
            latitude: None,
            longitude: None,
            sunrise_offset_m: 0,
            sunset_offset_m: 0,
        }
    }
}
