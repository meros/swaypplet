//! Notification popups, quiet hours, and what a screenshot becomes.

use serde::{Deserialize, Serialize};

use super::yes;

/// How long a popup with no timeout of its own stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Linger {
    Short,
    #[default]
    Normal,
    Long,
}

impl Linger {
    pub const ALL: [Linger; 3] = [Linger::Short, Linger::Normal, Linger::Long];

    pub fn label(self) -> &'static str {
        match self {
            Linger::Short => "Short — 3 s",
            Linger::Normal => "Normal — 5 s",
            Linger::Long => "Long — 9 s",
        }
    }

    /// Base milliseconds, and milliseconds per character of text on top.
    pub fn ms(self) -> (u64, u64) {
        match self {
            Linger::Short => (3000, 25),
            Linger::Normal => (5000, 40),
            Linger::Long => (9000, 60),
        }
    }
}

/// Which corner the popup stack grows from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    #[default]
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}

impl Corner {
    pub const ALL: [Corner; 4] = [
        Corner::TopRight,
        Corner::TopLeft,
        Corner::BottomRight,
        Corner::BottomLeft,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Corner::TopRight => "Top right",
            Corner::TopLeft => "Top left",
            Corner::BottomRight => "Bottom right",
            Corner::BottomLeft => "Bottom left",
        }
    }

    pub fn is_bottom(self) -> bool {
        matches!(self, Corner::BottomRight | Corner::BottomLeft)
    }

    pub fn is_left(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::BottomLeft)
    }
}

/// Notifications: the popup stack, and the hours and contexts it keeps
/// quiet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alerts {
    #[serde(default)]
    pub linger: Linger,
    #[serde(default)]
    pub corner: Corner,
    /// Cards shown at full size before older ones collapse behind them.
    #[serde(default = "Alerts::default_stack")]
    pub stack: u8,
    /// Arm Do Not Disturb between `quiet_from_h` and `quiet_to_h`, and
    /// disarm it after. A manual toggle inside the window is left alone.
    #[serde(default)]
    pub quiet: bool,
    /// Whole hours, 0–23. A window that ends before it starts crosses
    /// midnight.
    #[serde(default = "Alerts::default_quiet_from")]
    pub quiet_from_h: u8,
    #[serde(default = "Alerts::default_quiet_to")]
    pub quiet_to_h: u8,
    /// Hold popups while the context says so: the master switch over the
    /// four triggers below (`services/notifications/context.rs`).
    #[serde(default = "yes")]
    pub context_quiet: bool,
    /// A screen is being shared: a screen-cast stream exists in PipeWire.
    #[serde(default = "yes")]
    pub quiet_when_sharing: bool,
    /// Two outputs show the same part of the layout.
    #[serde(default = "yes")]
    pub quiet_when_mirrored: bool,
    /// A window is fullscreen on the focused output.
    #[serde(default = "yes")]
    pub quiet_when_fullscreen: bool,
    /// The camera runs, or a call app records the microphone. Off by
    /// default: a guess from the stream's name, where the others are facts.
    #[serde(default)]
    pub quiet_in_calls: bool,
}

impl Alerts {
    fn default_stack() -> u8 {
        3
    }
    fn default_quiet_from() -> u8 {
        22
    }
    fn default_quiet_to() -> u8 {
        7
    }

    pub(super) fn sanitized(self) -> Alerts {
        Alerts {
            stack: self.stack.clamp(1, 5),
            quiet_from_h: self.quiet_from_h.min(23),
            quiet_to_h: self.quiet_to_h.min(23),
            ..self
        }
    }

    /// Whether `hour` (0–23) is inside the quiet window. The window is
    /// half-open, `[from, to)`, and wraps past midnight when `to <= from`;
    /// `from == to` is the whole day, since a switch that is on and does
    /// nothing is worse than one that does what it says.
    pub fn in_quiet_hours(&self, hour: u8) -> bool {
        let (from, to) = (self.quiet_from_h, self.quiet_to_h);
        if from < to {
            (from..to).contains(&hour)
        } else {
            hour >= from || hour < to
        }
    }
}

impl Default for Alerts {
    fn default() -> Self {
        Alerts {
            linger: Linger::Normal,
            corner: Corner::TopRight,
            stack: 3,
            quiet: false,
            quiet_from_h: 22,
            quiet_to_h: 7,
            context_quiet: true,
            quiet_when_sharing: true,
            quiet_when_mirrored: true,
            quiet_when_fullscreen: true,
            quiet_in_calls: false,
        }
    }
}

/// What a screenshot becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum After {
    #[default]
    Both,
    Save,
    Copy,
}

impl After {
    pub const ALL: [After; 3] = [After::Both, After::Save, After::Copy];

    pub fn label(self) -> &'static str {
        match self {
            After::Both => "Save and copy",
            After::Save => "Save only",
            After::Copy => "Copy only",
        }
    }

    pub fn saves(self) -> bool {
        !matches!(self, After::Copy)
    }

    pub fn copies(self) -> bool {
        !matches!(self, After::Save)
    }
}

/// Screenshots and recordings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Capture {
    /// Where shots land. Empty is `~/Pictures/Screenshots`.
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub after: After,
    /// Open the annotation editor on every shot, instead of from the card.
    #[serde(default)]
    pub annotate: bool,
}
