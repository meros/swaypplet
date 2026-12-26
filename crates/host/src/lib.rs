//! The parts of the shell that belong to one kind of host: the nixos-config
//! and its deploy tool `nx`, the Fyr daemon, the camera service for faces,
//! the presence sensor, the sudo card and the backup jobs. Most machines have
//! none, and there the shell must not mention them: no bar segment, no
//! settings row, no search hit.
//!
//! [`Host`] says what this machine has. Everything that draws one of these
//! parts asks it first.
//!
//! | module | holds |
//! |---|---|
//! | `nx.rs` | running `nx`, and reading its log back |
//! | `nx_prebuilt.rs` | the pre-built update root's services report |
//! | `fyr.rs` | the state of `fyr.service` |

pub mod fyr;
pub mod nx;
pub mod nx_prebuilt;

use std::path::Path;
use std::sync::OnceLock;

use posture_base_core::face;
use posture_system::{backup, presence::Presence};

/// What this machine has. Reading it costs a few `stat` calls and the names
/// of the kernel's sensors, and starts no process, so it is fine on the main
/// thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Host {
    /// It runs NixOS.
    pub nixos: bool,
    /// It is deployed with `nx` from a nixos-config.
    pub nx: bool,
    /// It has the Fyr daemon's unit.
    pub fyr: bool,
    /// It has faced, the camera service that knows faces.
    pub face: bool,
    /// It has a sensor that sees whether somebody is there.
    pub presence: bool,
    /// Its `sudo` runs pam_race, which can ask on the elevation card.
    pub sudo_card: bool,
    /// Its backup jobs leave their results where the shell reads them.
    pub backup: bool,
}

impl Host {
    /// A machine with none of it.
    pub const BARE: Host = Host {
        nixos: false,
        nx: false,
        fyr: false,
        face: false,
        presence: false,
        sudo_card: false,
        backup: false,
    };
    /// A machine with all of it.
    pub const FULL: Host = Host {
        nixos: true,
        nx: true,
        fyr: true,
        face: true,
        presence: true,
        sudo_card: true,
        backup: true,
    };

    /// This machine. NixOS, nx and the sudo card are read once per process,
    /// since a settings page and its search entries have to agree; the rest
    /// can come late and is looked up on every call.
    ///
    /// `POSTURE_HOST` replaces the reading, for a render or a test: a comma
    /// list of `nixos`, `nx`, `fyr`, `face`, `presence`, `sudo-card` and
    /// `backup`, or `none`.
    pub fn here() -> Host {
        static NAMED: OnceLock<Option<Host>> = OnceLock::new();
        static FIXED: OnceLock<(bool, bool, bool)> = OnceLock::new();
        if let Some(host) =
            NAMED.get_or_init(|| std::env::var("POSTURE_HOST").ok().map(|s| Host::named(&s)))
        {
            return *host;
        }
        let (nixos, nx, sudo_card) = *FIXED.get_or_init(|| {
            let nixos = Path::new("/etc/NIXOS").exists();
            let sudo = std::fs::read_to_string("/etc/pam.d/sudo").unwrap_or_default();
            (nixos, nixos && nx::is_set_up(), runs_pam_race(&sudo))
        });
        Host {
            nixos,
            nx,
            fyr: system_unit_exists(fyr::UNIT),
            face: face::exists(),
            presence: Presence::exists(),
            sudo_card,
            backup: backup::exists(),
        }
    }

    /// The host `list` names. nx implies NixOS.
    fn named(list: &str) -> Host {
        let has = |part: &str| list.split(',').any(|p| p.trim() == part);
        Host {
            nixos: has("nixos") || has("nx"),
            nx: has("nx"),
            fyr: has("fyr"),
            face: has("face"),
            presence: has("presence"),
            sudo_card: has("sudo-card"),
            backup: has("backup"),
        }
    }
}

/// Whether the PAM service `text` runs pam_race.
fn runs_pam_race(text: &str) -> bool {
    text.lines()
        .any(|l| !l.trim_start().starts_with('#') && l.contains("pam_race.so"))
}

/// Where the system manager finds units (`systemctl show -p UnitPath`).
const UNIT_DIRS: &[&str] = &[
    "/etc/systemd/system",
    "/run/systemd/system",
    "/run/systemd/transient",
    "/run/systemd/generator",
    "/usr/local/lib/systemd/system",
    "/usr/lib/systemd/system",
    "/lib/systemd/system",
];

/// Whether the system manager has a unit file called `name`: what
/// `LoadState` says, without a `systemctl` process.
fn system_unit_exists(name: &str) -> bool {
    unit_in(UNIT_DIRS, name)
}

fn unit_in(dirs: &[impl AsRef<Path>], name: &str) -> bool {
    dirs.iter().any(|d| d.as_ref().join(name).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_host_has_what_the_list_says() {
        assert_eq!(Host::named("none"), Host::BARE);
        assert_eq!(Host::named(""), Host::BARE);
        assert_eq!(
            Host::named("nx, fyr, face, presence, sudo-card, backup"),
            Host::FULL
        );
        assert_eq!(
            Host::named("nixos"),
            Host {
                nixos: true,
                ..Host::BARE
            }
        );
    }

    #[test]
    fn pam_race_counts_only_where_it_runs() {
        let line = "auth sufficient /nix/store/x-pam-race/lib/security/pam_race.so face";
        assert!(runs_pam_race(&format!(
            "account required pam_unix.so\n{line}\n"
        )));
        assert!(!runs_pam_race(&format!(
            "# {line}\nauth required pam_unix.so\n"
        )));
        assert!(!runs_pam_race(""));
    }

    #[test]
    fn a_unit_is_found_by_its_file() {
        let dir = std::env::temp_dir().join(format!("posture-host-units-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!unit_in(&[&dir], fyr::UNIT));
        std::fs::write(dir.join(fyr::UNIT), "").unwrap();
        assert!(unit_in(&[Path::new("/nonexistent"), &dir], fyr::UNIT));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
