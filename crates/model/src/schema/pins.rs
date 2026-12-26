//! Pinned workspaces: size and corner.

use serde::{Deserialize, Serialize};

use super::Corner;

/// How big a pin's picture is, and the bar's peek's with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PinSize {
    Small,
    /// 400 by 250, the size pins had before this was a setting.
    #[default]
    Medium,
    Large,
}

impl PinSize {
    pub const ALL: [PinSize; 3] = [PinSize::Small, PinSize::Medium, PinSize::Large];

    pub fn label(self) -> &'static str {
        match self {
            PinSize::Small => "Small — 320 × 200",
            PinSize::Medium => "Medium — 400 × 250",
            PinSize::Large => "Large — 520 × 325",
        }
    }

    /// The picture's box, in GTK's pixels. 16:10 at every size, so a
    /// workspace is fitted into the same shape and only the scale moves.
    pub fn picture(self) -> (i32, i32) {
        match self {
            PinSize::Small => (320, 200),
            PinSize::Medium => (400, 250),
            PinSize::Large => (520, 325),
        }
    }
}

/// Pins and previews: the floating pins (`jump/pin.rs`) and the bar's peek
/// (`bar/peek.rs`), which are one view (`jump/view.rs`).
///
/// No frame rate: what is on screen plays at full speed. A file from before
/// 2026-12-26 may still hold `fps`, which [`migrate`] drops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pins {
    #[serde(default)]
    pub size: PinSize,
    /// Where the pins stand. The bottom corners keep clear of the bar, which
    /// is at the bottom edge.
    #[serde(default = "Pins::default_corner")]
    pub corner: Corner,
}

impl Pins {
    fn default_corner() -> Corner {
        Corner::BottomRight
    }
}

impl Default for Pins {
    fn default() -> Self {
        Pins {
            size: PinSize::default(),
            corner: Self::default_corner(),
        }
    }
}
