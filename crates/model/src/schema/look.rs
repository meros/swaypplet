//! The wallpaper and how the shell looks: mode, tint, contrast, motion.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::yes;

/// How sway scales the image onto the output. Spelled as `output … bg`
/// takes it, so [`Mode::as_str`] is the wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperMode {
    #[default]
    Fill,
    Fit,
    Stretch,
    Center,
    Tile,
}

impl WallpaperMode {
    pub const ALL: [WallpaperMode; 5] = [
        WallpaperMode::Fill,
        WallpaperMode::Fit,
        WallpaperMode::Stretch,
        WallpaperMode::Center,
        WallpaperMode::Tile,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WallpaperMode::Fill => "fill",
            WallpaperMode::Fit => "fit",
            WallpaperMode::Stretch => "stretch",
            WallpaperMode::Center => "center",
            WallpaperMode::Tile => "tile",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WallpaperMode::Fill => "Fill — crop to cover",
            WallpaperMode::Fit => "Fit — letterbox",
            WallpaperMode::Stretch => "Stretch",
            WallpaperMode::Center => "Center — no scaling",
            WallpaperMode::Tile => "Tile",
        }
    }

    pub fn parse(s: &str) -> Option<WallpaperMode> {
        WallpaperMode::ALL.into_iter().find(|m| m.as_str() == s)
    }
}

/// The wallpaper the user picked. No default: the default is whatever the
/// sway config says, which `wallpaper::system_default` reads back from the
/// compositor rather than guessing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wallpaper {
    pub path: PathBuf,
    #[serde(default)]
    pub mode: WallpaperMode,
}

/// How much the shell moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    #[default]
    Full,
    /// Half the duration: still a direction, half the wait.
    Reduced,
    /// One frame. The state flow still runs (`anim::duration`).
    Off,
}

impl Motion {
    pub const ALL: [Motion; 3] = [Motion::Full, Motion::Reduced, Motion::Off];

    pub fn label(self) -> &'static str {
        match self {
            Motion::Full => "Full",
            Motion::Reduced => "Reduced — half as long",
            Motion::Off => "Off — jump to the end",
        }
    }

    /// What a duration is multiplied by. Zero means "one frame" to
    /// `anim::duration`, which is why it is not literally zero here.
    pub fn scale(self) -> f64 {
        match self {
            Motion::Full => 1.0,
            Motion::Reduced => 0.5,
            Motion::Off => 0.0,
        }
    }
}

/// How much of the theme the wallpaper colours.
///
/// A token input (docs/design-system.md §2.2): each colour keeps its
/// lightness and only its hue moves, so the contrast the tokens are tested
/// at survives whatever is on the desktop. `crates/tokens/src/tint.rs` has the
/// rule, and the contrast tests in `crates/tokens/src/apca.rs` the proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tint {
    /// The shipped tokens. The default: a theme that follows the wallpaper
    /// is a taste, and a taste is opted into.
    #[default]
    Off,
    /// The accents follow the wallpaper; the greys stay gruvbox.
    Accents,
    /// The greys pick up a cast of the wallpaper's hue as well.
    Full,
}

impl Tint {
    pub const ALL: [Tint; 3] = [Tint::Off, Tint::Accents, Tint::Full];

    pub fn label(self) -> &'static str {
        match self {
            Tint::Off => "Off — the shipped colours",
            Tint::Accents => "Accents — hues from the wallpaper",
            Tint::Full => "Full — surfaces tinted too",
        }
    }
}

/// Light, dark, or whichever the sun says (docs/design-system.md §2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Dark by night and light by day, as [`Daylight`] draws them. Dark
    /// when no location is known.
    #[default]
    Auto,
    Dark,
    Light,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::Auto, ThemeMode::Dark, ThemeMode::Light];

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Auto => "Auto — by day and night",
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }
}

/// What the animated wallpaper does while the machine runs on battery
/// (`posture_ambient::wallpaper_battery`). A still image is unaffected by all but
/// `Black`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OnBattery {
    /// Nothing changes.
    #[default]
    Keep,
    /// The video slows to a stop and holds its frame.
    Pause,
    /// The video fades to black and stops, the background goes black and
    /// the shell goes dark.
    Black,
}

impl OnBattery {
    pub const ALL: [OnBattery; 3] = [OnBattery::Keep, OnBattery::Pause, OnBattery::Black];

    pub fn label(self) -> &'static str {
        match self {
            OnBattery::Keep => "Keep playing",
            OnBattery::Pause => "Slow to a stop",
            OnBattery::Black => "Black, dark mode",
        }
    }
}

/// The Look tab's second group. The wallpaper is the first and has its own
/// section, since it has no system layer in this file.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Look {
    /// The theme inputs (docs/design-system.md §2).
    #[serde(default)]
    pub mode: ThemeMode,
    #[serde(default)]
    pub accent: posture_tokens::Accent,
    #[serde(default)]
    pub neutral: posture_tokens::Neutral,
    #[serde(default)]
    pub contrast: posture_tokens::Contrast,
    #[serde(default)]
    pub motion: Motion,
    #[serde(default)]
    pub tint: Tint,
    /// Which of the wallpaper's colours the accent takes under a tint, by
    /// rank: 0 is the primary, the one the image is about. The Look pane
    /// offers the ones the last sample found (`posture_ui::theme::wallpaper::CHOICES`
    /// at most) and puts this back to 0 when a new wallpaper is picked; a
    /// rank the current wallpaper does not have means the primary.
    #[serde(default)]
    pub tint_colour: u8,
    /// A launched app grows out of its launcher row (sway's `handoff open`).
    /// Off by default: on a real desktop the window's first frames rarely
    /// match the icon it grows from, and it read as a glitch more than as a
    /// transition.
    #[serde(default)]
    pub launch_zoom: bool,
    /// Apps follow the shell's appearance: the panel publishes the mode, the
    /// accent, contrast and motion to the GNOME settings that the desktop
    /// portal serves (`posture_ui::theme::apps`). Off, it leaves them as they are.
    #[serde(default = "yes")]
    pub apps_follow: bool,
    /// What the animated wallpaper does while on battery
    /// (`posture_ambient::wallpaper_battery`). Here rather than in `wallpaper`,
    /// which is the pick and drops whole on a reset of that section.
    #[serde(default)]
    pub wallpaper_on_battery: OnBattery,
    /// How fast the animated wallpaper plays, as a multiple of the video's
    /// own speed: mpv's `speed`. The unit starts at it (`SPEED=` in its
    /// environment file, `settings::wallpaper`) and a change reaches a
    /// playing video over IPC (`posture_ambient::wallpaper_battery`).
    #[serde(default = "Look::default_video_speed")]
    pub video_speed: f64,
}

impl Look {
    /// The speeds the Look pane offers.
    pub const VIDEO_SPEEDS: [f64; 6] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0];
    /// What a hand-edited speed is clamped to: slower than a tenth reads as
    /// a still, faster than four as a glitch.
    pub const VIDEO_SPEED_RANGE: (f64, f64) = (0.1, 4.0);

    fn default_video_speed() -> f64 {
        1.0
    }

    /// A speed mpv can take and a person would mean; anything that is not
    /// a number is the video's own speed.
    pub fn sanitize_video_speed(speed: f64) -> f64 {
        let (min, max) = Self::VIDEO_SPEED_RANGE;
        if speed.is_finite() {
            speed.clamp(min, max)
        } else {
            Self::default_video_speed()
        }
    }

    pub(super) fn sanitized(self) -> Look {
        Look {
            video_speed: Self::sanitize_video_speed(self.video_speed),
            ..self
        }
    }
}

impl Default for Look {
    fn default() -> Self {
        Look {
            mode: ThemeMode::default(),
            accent: posture_tokens::Accent::default(),
            neutral: posture_tokens::Neutral::default(),
            contrast: posture_tokens::Contrast::default(),
            motion: Motion::default(),
            tint: Tint::default(),
            tint_colour: 0,
            launch_zoom: false,
            apps_follow: true,
            wallpaper_on_battery: OnBattery::default(),
            video_speed: Look::default_video_speed(),
        }
    }
}
