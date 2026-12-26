//! Every layer-shell namespace posture asks for, in one table.
//!
//! A namespace is not a label. The compositor keys a surface's material on
//! it (`layer_effects "<namespace>"` in the sway config), the settings pane pushes live edits at it
//! (`settings::glass::System::surfaces`, read from `/etc/posture/glass.json`,
//! which has to name the same surfaces), and `anim::set_layer_blur` counts
//! surfaces per namespace. A string spelled slightly differently in one
//! `LayerShellConfig` is a surface with no glass and no error anywhere, so
//! the spelling lives here and nowhere else (design lint `layer-namespace`).

/// A layer-shell namespace (see the module docs for why this is a type).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Namespace {
    /// The control centre (Helm), `posture_app::panel_surface`.
    Panel,
    /// One per output, `bar/`.
    Bar,
    /// The dmenu picker and the sharing chooser. Named after the launcher
    /// window they shared it with, which the Helm's search replaced.
    Launcher,
    /// The volume/brightness/lock-key card, one per output.
    Osd,
    /// One surface per popup card.
    Notification,
    /// A pinned workspace or region, `jump/pin.rs`.
    Pin,
    /// The sheet a pin is moved on, one per output (`jump/spot.rs`).
    /// Deliberately without glass, like the region selector's: it dims the
    /// screen and must not frost it.
    PinSpot,
    /// Screenshot → window: the grid of live windows.
    WindowPicker,
    /// The polkit / sudo card.
    Polkit,
    /// The report card: a description and a screenshot on their way to an
    /// issue (`quality/report.rs`).
    Report,
    /// The look-at-the-camera pill over the polkit card.
    FaceCue,
    /// The held-Super keybinding sheet, one per output.
    Keybinds,
    /// The toast that names a workspace when you arrive, one per output (`label/`).
    Label,
    /// The Super+Tab stage.
    Jump,
    /// The frozen screen the region selector draws on. Deliberately without
    /// glass: it must show the screen, not frost it.
    Screenshot,
    /// The greeter's card, one per output, on the greeter's own compositor.
    Greeter,
    /// The one-pixel surface the locker maps and destroys to warm GTK up.
    LockWarm,
    /// Not a layer-shell namespace on a real session: the compositor applies
    /// this block to session-lock surfaces. `preview:lock` borrows it for a
    /// layer surface so the harness can draw the lock card's glass.
    SessionLock,
    /// A namespace no surface uses, for asking sway what `layer_effects`
    /// options it parses (`anim::motion_support`).
    MotionProbe,
    /// The black sheet over the animated wallpaper, one per output, that
    /// fades it to black on battery (`posture_ambient::wallpaper_curtain`).
    /// Deliberately without glass: it is plain black, and a `layer_effects`
    /// block on it would frost the desktop it is fading out.
    WallpaperCurtain,
    /// The click-through atmospheric backdrop veil (`Layer::Top`) that sits
    /// directly beneath Helm's `Layer::Overlay` Liquid Glass slabs
    /// (`posture_panel::veil`). Deliberately without glass: it separates
    /// foreground glass from busy desktop windows without frosting or scaling
    /// the desktop while typing.
    HelmVeil,
}

impl Namespace {
    pub const ALL: [Namespace; 21] = [
        Namespace::Panel,
        Namespace::Bar,
        Namespace::Launcher,
        Namespace::Osd,
        Namespace::Notification,
        Namespace::Pin,
        Namespace::PinSpot,
        Namespace::WindowPicker,
        Namespace::Polkit,
        Namespace::Report,
        Namespace::FaceCue,
        Namespace::Keybinds,
        Namespace::Label,
        Namespace::Jump,
        Namespace::Screenshot,
        Namespace::Greeter,
        Namespace::LockWarm,
        Namespace::SessionLock,
        Namespace::MotionProbe,
        Namespace::WallpaperCurtain,
        Namespace::HelmVeil,
    ];

    /// The string the compositor sees.
    pub const fn as_str(self) -> &'static str {
        match self {
            Namespace::Panel => "posture",
            Namespace::Bar => "posture-bar",
            Namespace::Launcher => "posture-launcher",
            Namespace::Osd => "posture-osd",
            Namespace::Notification => "posture-notification",
            Namespace::Pin => "posture-pin",
            Namespace::PinSpot => "posture-pin-spot",
            Namespace::WindowPicker => "posture-window-picker",
            Namespace::Polkit => "posture-polkit",
            Namespace::Report => "posture-report",
            Namespace::FaceCue => "posture-face-cue",
            Namespace::Keybinds => "posture-keybinds",
            Namespace::Label => "posture-label",
            Namespace::Jump => "posture-jump",
            Namespace::Screenshot => "posture-screenshot",
            Namespace::Greeter => "posture-greeter",
            Namespace::LockWarm => "posture-lock-warm",
            Namespace::SessionLock => "session-lock",
            Namespace::MotionProbe => "posture-motion-probe",
            Namespace::WallpaperCurtain => "posture-curtain",
            Namespace::HelmVeil => "posture-helm-veil",
        }
    }

    /// The namespace the compositor calls `s`, if it is one of ours.
    pub fn parse(s: &str) -> Option<Namespace> {
        Namespace::ALL.into_iter().find(|n| n.as_str() == s)
    }

    /// Whether the surface can never show a picture of a window. Its menus
    /// are not meant: the bar's own have live ones (`posture_bar::peek`).
    ///
    /// Posture asks for live pictures of windows, so a compositor that keeps
    /// private windows out of screen sharing cannot tell which of its
    /// surfaces has one, and leaves them all out. These it may keep in.
    pub const fn without_windows(self) -> bool {
        match self {
            Namespace::Bar
            | Namespace::Osd
            | Namespace::Label
            | Namespace::Polkit
            | Namespace::FaceCue
            | Namespace::Keybinds
            | Namespace::WallpaperCurtain
            | Namespace::HelmVeil => true,
            Namespace::Panel
            | Namespace::Launcher
            | Namespace::Notification
            | Namespace::Pin
            | Namespace::PinSpot
            | Namespace::WindowPicker
            | Namespace::Report
            | Namespace::Jump
            | Namespace::Screenshot
            | Namespace::Greeter
            | Namespace::LockWarm
            | Namespace::SessionLock
            | Namespace::MotionProbe => false,
        }
    }

    /// The commands that say so. A compositor without private windows
    /// refuses them, which changes nothing.
    pub fn without_windows_commands() -> Vec<String> {
        let all = Namespace::ALL.into_iter().filter(|n| n.without_windows());
        all.map(|n| format!("poise_private_layer {n} off"))
            .collect()
    }

    /// The glass geometry class the session's sway config gives this
    /// namespace (`thin`, `panel`, `lock`), or `None` for one it leaves
    /// without material.
    ///
    /// The session's table is written with its sway config, and reaches this
    /// process as `/etc/posture/glass.json`'s `surfaces` map. This is the copy the
    /// code keeps of it, so a surface added here without a row there, or a
    /// row there naming a namespace nothing here asks for, is caught
    /// (`settings::glass::System::drift`, warned on load and tested). The
    /// greeter is `None` because its material is configured on the
    /// greeter's own compositor, not the session's.
    pub const fn glass(self) -> Option<&'static str> {
        match self {
            Namespace::Bar | Namespace::Osd | Namespace::FaceCue | Namespace::Label => Some("thin"),
            Namespace::Panel
            | Namespace::Launcher
            | Namespace::Notification
            | Namespace::Pin
            | Namespace::WindowPicker
            | Namespace::Polkit
            | Namespace::Report
            | Namespace::Keybinds => Some("panel"),
            Namespace::SessionLock => Some("lock"),
            Namespace::Jump
            | Namespace::PinSpot
            | Namespace::Screenshot
            | Namespace::Greeter
            | Namespace::LockWarm
            | Namespace::MotionProbe
            | Namespace::WallpaperCurtain
            | Namespace::HelmVeil => None,
        }
    }
}

impl std::fmt::Display for Namespace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_namespace_is_listed_once_and_spelled_once() {
        let mut names: Vec<&str> = Namespace::ALL.iter().map(|n| n.as_str()).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len(), "two namespaces share a spelling");
        for n in Namespace::ALL {
            assert_eq!(Namespace::parse(n.as_str()), Some(n));
        }
        assert_eq!(Namespace::parse("posture-switcher"), None);
    }

    #[test]
    fn only_surfaces_without_pictures_of_windows_stay_in_a_share() {
        let said = Namespace::without_windows_commands();
        assert!(said.contains(&"poise_private_layer posture-bar off".to_string()));
        for shows in [Namespace::Jump, Namespace::Pin, Namespace::Launcher] {
            assert!(!said.iter().any(|c| c.contains(&format!("{shows} "))));
        }
    }
}
