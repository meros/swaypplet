//! The bar: its segments and its clock.

use serde::{Deserialize, Serialize};

use super::yes;

/// What the bar does that is a matter of taste rather than of state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bar {
    /// `14:05` rather than `2:05 PM`.
    #[serde(default = "yes")]
    pub clock_24h: bool,
    /// Put the date beside the time. Clicking the clock still flips to the
    /// ISO date on its own.
    #[serde(default)]
    pub clock_date: bool,
    /// Volume and brightness render in the bar's decision slot instead of
    /// as the center-screen card. Which one reads better depends on the
    /// material, which is why this is a setting and not a build flag.
    #[serde(default)]
    pub osd_in_bar: bool,
    /// The other segments of the right cluster. Hidden, not removed: the
    /// widget is still built and its service still runs.
    #[serde(default = "yes")]
    pub media: bool,
    #[serde(default = "yes")]
    pub tray: bool,
    /// Slack, Teams, Discord and Telegram while they run or have messages
    /// waiting, with the unread count (`bar/messages.rs`).
    #[serde(default = "yes")]
    pub messages: bool,
    #[serde(default = "yes")]
    pub battery: bool,
    #[serde(default = "yes")]
    pub presence: bool,
    /// The nightly backup's one-glyph verdict, beside the clock.
    #[serde(default = "yes")]
    pub backup: bool,
    /// The host's Fyr daemon (`fyr.service`) as a start/stop glyph beside
    /// the backup mark (`bar/fyr.rs`). Hidden on a host that has no such
    /// unit. `t3code` is the key the T3 Code mark had before it.
    #[serde(default = "yes", alias = "t3code")]
    pub fyr: bool,
    /// A pre-built NixOS update waiting, building or failed, as a glyph
    /// beside the Fyr mark; a click switches to it (`bar/nx_update.rs`).
    /// Hidden while nothing is waiting.
    #[serde(default = "yes")]
    pub nx_update: bool,
    /// The Look mode's glyph beside the clock: Auto, Dark or Light, and a
    /// click moves to the next (`bar/look_mode.rs`).
    #[serde(default = "yes")]
    pub look_mode: bool,
}

impl Default for Bar {
    fn default() -> Self {
        Bar {
            clock_24h: true,
            clock_date: false,
            osd_in_bar: false,
            media: true,
            tray: true,
            messages: true,
            battery: true,
            presence: true,
            backup: true,
            fyr: true,
            nx_update: true,
            look_mode: true,
        }
    }
}
