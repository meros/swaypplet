//! Where files live: the XDG base directories, the home directory and the
//! runtime directory, read from the environment in one place.
//!
//! Each function has one policy. A variable that is set but empty counts as
//! unset, as the XDG spec asks. A directory under the home falls back to
//! `$HOME/<default>`, and is `None` when there is no home either, so the
//! caller decides what a process without one does (most never meet it: a
//! sway session always has both).
//!
//! The directories are the bases, without `posture` under them, because
//! not every caller's file is under that name (`posture-autofix`, the
//! elephant socket, mpvpaper's socket).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// `$HOME`.
pub fn home() -> Option<PathBuf> {
    home_in(&env)
}

/// `$XDG_CONFIG_HOME`, else `~/.config`.
pub fn config_dir() -> Option<PathBuf> {
    xdg_in(&env, "XDG_CONFIG_HOME", ".config")
}

/// `$XDG_STATE_HOME`, else `~/.local/state`.
pub fn state_dir() -> Option<PathBuf> {
    xdg_in(&env, "XDG_STATE_HOME", ".local/state")
}

/// `$XDG_STATE_HOME/posture/<leaf>`; under `/tmp` without a home.
pub fn app_state_dir(leaf: &str) -> PathBuf {
    state_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp/.local/state"))
        .join("posture")
        .join(leaf)
}

/// `$XDG_CACHE_HOME`, else `~/.cache`.
pub fn cache_dir() -> Option<PathBuf> {
    xdg_in(&env, "XDG_CACHE_HOME", ".cache")
}

/// `$XDG_RUNTIME_DIR`. No fallback: a directory that stands in for it has
/// none of its guarantees (mode 0700, emptied at logout), so each caller
/// says what it uses instead, if anything.
pub fn runtime_dir() -> Option<PathBuf> {
    var(&env, "XDG_RUNTIME_DIR").map(PathBuf::from)
}

/// `~/rest` with the home directory put in; any other path as it is, and
/// `~/rest` too when there is no home to put in.
pub fn expand_home(path: &str) -> PathBuf {
    expand_home_in(&env, path)
}

/// A file in the runtime directory (or `/tmp` without one) named for the
/// compositor this process runs under: `<name>-<display>.<ext>`, where
/// `<display>` is the last component of `$WAYLAND_DISPLAY`, or `unset`
/// without one. Per compositor, because the runtime directory is shared
/// across them: a nested session (the render harness) or the greeter must
/// not take the live panel's file. The last component, because
/// `WAYLAND_DISPLAY` may be an absolute path, and its slashes would put the
/// file in a directory that does not exist.
pub fn per_display_file(name: &str, ext: &str, unset: &str) -> PathBuf {
    per_display_file_in(&env, name, ext, unset)
}

/// The name this program had until December 2026.
const FORMER_NAME: &str = "swaypplet";

/// Marks a directory that has got its files from the former name's.
const ADOPTED: &str = ".from-swaypplet";

/// Bring over what the program saved under its former name: the settings,
/// the launcher's history, the workspace labels and the caches. Call it
/// first in `main`, before anything reads or writes one of them.
///
/// A copy, not a move: a rollback to a build from before the rename finds
/// its files where it left them. A directory that already has the new name
/// gets what it lacks, and nothing in it is written over. A note in it
/// ([`ADOPTED`]) says the work is done, so a file the user deletes later
/// stays deleted. Not in a harness's session
/// (`PSTR_SESSION`, dev/private-session.sh): a build that is only being
/// looked at would leave the user a copy that is old by the time they switch.
pub fn adopt_former_name() {
    if std::env::var_os("PSTR_SESSION").is_some() {
        return;
    }
    for base in [config_dir(), state_dir(), cache_dir()]
        .into_iter()
        .flatten()
    {
        match adopt_in(&base) {
            Ok(true) => log::info!("{}: brought over from {FORMER_NAME}", base.display()),
            Ok(false) => {}
            Err(e) => log::error!("{}: {FORMER_NAME} not brought over: {e}", base.display()),
        }
    }
}

/// `base/swaypplet` copied to `base/posture`. Several of our processes start
/// at the same moment in a session and none may read half of it: a directory
/// that is not there yet appears whole, and in one that is there each file
/// does. True when this call brought something over.
fn adopt_in(base: &Path) -> std::io::Result<bool> {
    let (old, new) = (base.join(FORMER_NAME), base.join("posture"));
    if !old.is_dir() || new.join(ADOPTED).exists() {
        return Ok(false);
    }
    let partial = base.join(format!(".posture-{}", std::process::id()));
    let done = copy_tree(&old, &partial)
        .and_then(|()| std::fs::write(partial.join(ADOPTED), ""))
        // `rename` replaces an empty directory and refuses one that holds
        // something: then only what is missing goes in, the note last.
        .and_then(|()| match std::fs::rename(&partial, &new) {
            Ok(()) => Ok(true),
            Err(_) if new.is_dir() => {
                let brought = fill_in(&partial, &new)?;
                std::fs::write(new.join(ADOPTED), "")?;
                Ok(brought)
            }
            Err(e) => Err(e),
        });
    let _ = std::fs::remove_dir_all(&partial);
    done
}

/// Link every file of `from` that `to` does not have into it. A link and not
/// a rename: it fails on a name that is taken, so a file another process
/// saved in the meantime stays.
fn fill_in(from: &Path, to: &Path) -> std::io::Result<bool> {
    let mut brought = false;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_name() == ADOPTED {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            std::fs::create_dir_all(&target)?;
            brought |= fill_in(&entry.path(), &target)?;
        } else {
            match std::fs::hard_link(entry.path(), &target) {
                Ok(()) => brought = true,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(brought)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The clone of this repository that nx builds from: `~/git/personal/posture`,
/// or the folder's former name when it has not been renamed.
pub fn clone_dir(home: &Path) -> PathBuf {
    let personal = home.join("git/personal");
    let (new, old) = (personal.join("posture"), personal.join(FORMER_NAME));
    if !new.exists() && old.exists() {
        old
    } else {
        new
    }
}

fn env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// The variable, when set and not empty.
fn var(lookup: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Option<OsString> {
    lookup(name).filter(|v| !v.is_empty())
}

fn home_in(lookup: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    var(lookup, "HOME").map(PathBuf::from)
}

fn xdg_in(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    name: &str,
    under_home: &str,
) -> Option<PathBuf> {
    var(lookup, name)
        .map(PathBuf::from)
        .or_else(|| Some(home_in(lookup)?.join(under_home)))
}

fn expand_home_in(lookup: &dyn Fn(&str) -> Option<OsString>, path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = home_in(lookup)
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

fn per_display_file_in(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    name: &str,
    ext: &str,
    unset: &str,
) -> PathBuf {
    let dir = var(lookup, "XDG_RUNTIME_DIR").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let display = var(lookup, "WAYLAND_DISPLAY")
        .and_then(|d| {
            Path::new(&d)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| unset.to_string());
    dir.join(format!("{name}-{display}.{ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn an_xdg_variable_wins_over_the_home() {
        let lookup = with(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "/s")]);
        assert_eq!(
            xdg_in(&lookup, "XDG_STATE_HOME", ".local/state"),
            Some(PathBuf::from("/s"))
        );
    }

    #[test]
    fn an_unset_or_empty_xdg_variable_falls_back_to_the_home() {
        for lookup in [
            with(&[("HOME", "/home/u")]),
            with(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "")]),
        ] {
            assert_eq!(
                xdg_in(&lookup, "XDG_CONFIG_HOME", ".config"),
                Some(PathBuf::from("/home/u/.config"))
            );
        }
    }

    #[test]
    fn no_home_and_no_variable_is_no_directory() {
        assert_eq!(xdg_in(&with(&[]), "XDG_CACHE_HOME", ".cache"), None);
        assert_eq!(
            xdg_in(&with(&[("HOME", "")]), "XDG_CACHE_HOME", ".cache"),
            None
        );
        assert_eq!(home_in(&with(&[("HOME", "")])), None);
    }

    #[test]
    fn a_tilde_path_gets_the_home() {
        let lookup = with(&[("HOME", "/home/u")]);
        assert_eq!(
            expand_home_in(&lookup, "~/Pictures/a.jpg"),
            PathBuf::from("/home/u/Pictures/a.jpg")
        );
        assert_eq!(
            expand_home_in(&lookup, "/abs/a.jpg"),
            PathBuf::from("/abs/a.jpg")
        );
        assert_eq!(expand_home_in(&lookup, "~user/a"), PathBuf::from("~user/a"));
        assert_eq!(expand_home_in(&with(&[]), "~/a"), PathBuf::from("~/a"));
    }

    #[test]
    fn a_per_display_file_is_named_by_the_display_leaf() {
        let plain = with(&[
            ("XDG_RUNTIME_DIR", "/run/user/1"),
            ("WAYLAND_DISPLAY", "wayland-1"),
        ]);
        assert_eq!(
            per_display_file_in(&plain, "posture/theme", "json", "wayland-0"),
            PathBuf::from("/run/user/1/posture/theme-wayland-1.json")
        );
        // An absolute display names a socket elsewhere; only its leaf is
        // the name, so the file stays in the runtime directory.
        let absolute = with(&[
            ("XDG_RUNTIME_DIR", "/run/user/1"),
            ("WAYLAND_DISPLAY", "/tmp/nested/wayland-9"),
        ]);
        assert_eq!(
            per_display_file_in(&absolute, "posture-dmenu", "sock", "default"),
            PathBuf::from("/run/user/1/posture-dmenu-wayland-9.sock")
        );
        assert_eq!(
            per_display_file_in(&with(&[]), "posture-dmenu", "sock", "default"),
            PathBuf::from("/tmp/posture-dmenu-default.sock")
        );
    }

    #[test]
    fn the_former_names_files_come_over_once_and_stay_behind() {
        let base = std::env::temp_dir().join(format!("posture-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (old, new) = (base.join("swaypplet"), base.join("posture"));
        std::fs::create_dir_all(old.join("panics")).unwrap();
        std::fs::write(old.join("settings.json"), "mine").unwrap();
        std::fs::write(old.join("panics/one"), "note").unwrap();
        // An empty directory of the new name does not stand in the way.
        std::fs::create_dir(&new).unwrap();

        assert!(adopt_in(&base).unwrap());
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap();
        assert_eq!(read(new.join("settings.json")), "mine");
        assert_eq!(read(new.join("panics/one")), "note");
        assert_eq!(read(old.join("settings.json")), "mine");

        // What is saved under the new name is never written over.
        std::fs::write(new.join("settings.json"), "newer").unwrap();
        assert!(!adopt_in(&base).unwrap());
        assert_eq!(read(new.join("settings.json")), "newer");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 2);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_directory_that_is_already_there_gets_what_it_lacks_once() {
        let base = std::env::temp_dir().join(format!("posture-adopt-fill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (old, new) = (base.join("swaypplet"), base.join("posture"));
        std::fs::create_dir_all(old.join("panics")).unwrap();
        std::fs::create_dir_all(new.join("panics")).unwrap();
        std::fs::write(old.join("settings.json"), "mine").unwrap();
        std::fs::write(old.join("labels.json"), "old").unwrap();
        std::fs::write(old.join("panics/one"), "note").unwrap();
        std::fs::write(new.join("labels.json"), "newer").unwrap();

        assert!(adopt_in(&base).unwrap());
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap();
        assert_eq!(read(new.join("settings.json")), "mine");
        assert_eq!(read(new.join("panics/one")), "note");
        assert_eq!(read(new.join("labels.json")), "newer");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 2);

        // Deleted by the user after that: it does not come back.
        std::fs::remove_file(new.join("settings.json")).unwrap();
        assert!(!adopt_in(&base).unwrap());
        assert!(!new.join("settings.json").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn nothing_to_bring_over_makes_nothing() {
        let base = std::env::temp_dir().join(format!("posture-adopt-none-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        assert!(!adopt_in(&base).unwrap());
        assert!(!base.join("posture").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_clone_is_found_under_either_name() {
        let home = std::env::temp_dir().join(format!("posture-clone-{}", std::process::id()));
        let personal = home.join("git/personal");
        std::fs::create_dir_all(personal.join("swaypplet")).unwrap();
        assert_eq!(clone_dir(&home), personal.join("swaypplet"));
        std::fs::create_dir(personal.join("posture")).unwrap();
        assert_eq!(clone_dir(&home), personal.join("posture"));
        std::fs::remove_dir_all(&home).unwrap();
    }
}
