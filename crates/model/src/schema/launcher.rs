//! Which kinds of result a search lists.

use serde::{Deserialize, Serialize};

use super::yes;

/// What the launcher's results include, and whether it learns.
///
/// One switch per kind of result rather than per elephant provider: the
/// windows switch covers both the running-window rows the launcher finds
/// itself and elephant's `windows`, the calculator switch both the `=` rows
/// and elephant's `calc`. `launcher::sources` maps these to providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launcher {
    /// Installed applications.
    #[serde(default = "yes")]
    pub apps: bool,
    /// Open windows: "Go to" rows above an app's result, and Tab on one.
    #[serde(default = "yes")]
    pub windows: bool,
    /// `=` and arithmetic typed bare.
    #[serde(default = "yes")]
    pub calculator: bool,
    /// `>` runs a command in your shell; commands on `PATH` as results.
    #[serde(default = "yes")]
    pub commands: bool,
    /// The clipboard history.
    #[serde(default = "yes")]
    pub clipboard: bool,
    /// The panel's pages and the settings tabs, by name.
    #[serde(default = "yes")]
    pub settings: bool,
    /// Desktop actions and menus that apps publish.
    #[serde(default = "yes")]
    pub menus: bool,
    /// A web search for what was typed.
    #[serde(default = "yes")]
    pub web_search: bool,
    /// Files, by name, as elephant indexes them.
    #[serde(default)]
    pub files: bool,
    /// Browser bookmarks.
    #[serde(default)]
    pub bookmarks: bool,
    /// Emoji and symbols by name.
    #[serde(default)]
    pub symbols: bool,
    /// Rank by what you launch, and show it first with the query empty.
    #[serde(default = "yes")]
    pub frecency: bool,
}

impl Default for Launcher {
    fn default() -> Self {
        Launcher {
            apps: true,
            windows: true,
            calculator: true,
            commands: true,
            clipboard: true,
            settings: true,
            menus: true,
            web_search: true,
            files: false,
            bookmarks: false,
            symbols: false,
            frecency: true,
        }
    }
}
