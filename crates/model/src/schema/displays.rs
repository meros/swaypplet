//! Display profiles: where the outputs stand, and their modes.

use serde::{Deserialize, Serialize};

use super::yes;

/// Which connected output a profile output claims (`posture_displays`).
/// Every field given must match, as a glob (`*`, `?`); a field left out
/// matches anything. An output that does not report a make, model or
/// serial matches it as `Unknown`, as kanshi does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OutputMatch {
    /// The connector, `eDP-1`, `DP-3`: stable for a built-in panel, not
    /// for a monitor that moves between ports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub make: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
}

/// An output's rotation and flip, spelled as sway's `output … transform`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OutputTransform {
    #[default]
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "90")]
    R90,
    #[serde(rename = "180")]
    R180,
    #[serde(rename = "270")]
    R270,
    #[serde(rename = "flipped")]
    Flipped,
    #[serde(rename = "flipped-90")]
    Flipped90,
    #[serde(rename = "flipped-180")]
    Flipped180,
    #[serde(rename = "flipped-270")]
    Flipped270,
}

impl OutputTransform {
    /// The word `output … transform` takes, the same as the serde name.
    pub fn sway(self) -> &'static str {
        match self {
            OutputTransform::Normal => "normal",
            OutputTransform::R90 => "90",
            OutputTransform::R180 => "180",
            OutputTransform::R270 => "270",
            OutputTransform::Flipped => "flipped",
            OutputTransform::Flipped90 => "flipped-90",
            OutputTransform::Flipped180 => "flipped-180",
            OutputTransform::Flipped270 => "flipped-270",
        }
    }
}

/// One output of a display profile. A field left out keeps what the output
/// has, so a profile can say only where a screen goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayOutput {
    #[serde(rename = "match")]
    pub criteria: OutputMatch,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Width, height and refresh in mHz: `[3840, 2160, 60000]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<[u32; 3]>,
    /// The top-left corner in the layout, logical pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[i32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<OutputTransform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_sync: Option<bool>,
}

/// A named layout for one set of connected outputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayProfile {
    pub name: String,
    #[serde(default)]
    pub outputs: Vec<DisplayOutput>,
}

/// Display profiles, kanshi's job in the panel (`posture_displays`): the
/// first profile, in this order, whose outputs claim every connected output
/// is applied when the outputs change, and the one applied stays while it
/// still matches. No profile matching leaves the outputs as they are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Displays {
    #[serde(default)]
    pub profiles: Vec<DisplayProfile>,
}

impl Displays {
    /// Drop what cannot be applied: a scale outside what sway accepts, an
    /// empty name, a profile with no outputs.
    pub(super) fn sanitized(self) -> Displays {
        Displays {
            profiles: self
                .profiles
                .into_iter()
                .filter(|p| !p.name.trim().is_empty() && !p.outputs.is_empty())
                .map(|mut p| {
                    let fix =
                        |s: Option<f64>| s.filter(|s| s.is_finite()).map(|s| s.clamp(0.25, 8.0));
                    for o in &mut p.outputs {
                        o.scale = fix(o.scale);
                    }
                    p
                })
                .collect(),
        }
    }
}
