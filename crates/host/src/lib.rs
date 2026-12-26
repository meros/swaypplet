//! The parts of the shell that belong to one kind of host: the nixos-config
//! and its deploy tool `nx`, and the Fyr daemon. Most machines have neither,
//! and there the shell must not mention them: no bar segment, no settings
//! row, no search hit.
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

/// What this machine has. Reading it costs a few `stat` calls and starts no
/// process, so it is fine on the main thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Host {
    /// It runs NixOS.
    pub nixos: bool,
    /// It is deployed with `nx` from a nixos-config.
    pub nx: bool,
    /// It has the Fyr daemon's unit.
    pub fyr: bool,
}

impl Host {
    /// A machine with none of it.
    pub const BARE: Host = Host {
        nixos: false,
        nx: false,
        fyr: false,
    };
    /// A machine with all of it.
    pub const FULL: Host = Host {
        nixos: true,
        nx: true,
        fyr: true,
    };

    /// This machine. NixOS and nx are read once per process, since a
    /// settings page and its search entries have to agree; the Fyr unit is
    /// looked up on every call.
    ///
    /// `POSTURE_HOST` replaces the reading, for a render or a test: a comma
    /// list of `nixos`, `nx` and `fyr`, or `none`.
    pub fn here() -> Host {
        static NAMED: OnceLock<Option<Host>> = OnceLock::new();
        static NIX: OnceLock<(bool, bool)> = OnceLock::new();
        if let Some(host) =
            NAMED.get_or_init(|| std::env::var("POSTURE_HOST").ok().map(|s| Host::named(&s)))
        {
            return *host;
        }
        let (nixos, nx) = *NIX.get_or_init(|| {
            let nixos = Path::new("/etc/NIXOS").exists();
            (nixos, nixos && nx::is_set_up())
        });
        Host {
            nixos,
            nx,
            fyr: system_unit_exists(fyr::UNIT),
        }
    }

    /// The host `list` names. nx implies NixOS.
    fn named(list: &str) -> Host {
        let has = |part: &str| list.split(',').any(|p| p.trim() == part);
        Host {
            nixos: has("nixos") || has("nx"),
            nx: has("nx"),
            fyr: has("fyr"),
        }
    }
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
        assert_eq!(Host::named("nx, fyr"), Host::FULL);
        assert_eq!(
            Host::named("nixos"),
            Host {
                nixos: true,
                ..Host::BARE
            }
        );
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
