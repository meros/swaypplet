//! The PAM service the lock screen checks a password with, and whether this
//! machine has it.
//!
//! PAM does not say when a service file is missing: it uses the `other`
//! stack, which denies everybody. A lock without the file is a lock no
//! password opens, so `posture lock` refuses to start one
//! (`lock_proto::EXIT_NO_PAM`), and the idle manager says it when the session
//! starts, before anybody relies on a lock.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use zbus::zvariant::Value;

/// PAM service name. NixOS registers it via
/// `security.pam.services.posture-lock`; other distributions put a file of
/// this name in /etc/pam.d.
pub const SERVICE: &str = "posture-lock";

/// Where Linux-PAM looks for a service's file, in its order. A library built
/// with a vendor directory reads that one too; it is left out, because a file
/// only there does not work with every libpam.
const DIRS: [&str; 2] = ["/etc/pam.d", "/usr/lib/pam.d"];

/// What Linux-PAM reads instead when there is none of those directories.
const CONF: &str = "/etc/pam.conf";

/// Whether PAM has the lock's service, by its own rules.
pub fn present() -> bool {
    present_in(&DIRS.map(PathBuf::from), Path::new(CONF))
}

fn present_in(dirs: &[PathBuf], conf: &Path) -> bool {
    if dirs.iter().any(|d| d.is_dir()) {
        // Opened, not only looked for: a file this user cannot read, or a
        // link to nothing, is no service to PAM either.
        return dirs.iter().any(|d| {
            File::open(d.join(SERVICE))
                .and_then(|f| f.metadata())
                .is_ok_and(|m| m.is_file())
        });
    }
    std::fs::read_to_string(conf).is_ok_and(|text| {
        text.lines()
            .filter_map(|l| l.split_whitespace().next())
            .any(|word| word.eq_ignore_ascii_case(SERVICE))
    })
}

/// What is wrong and what to do, for a terminal, a log or a notification.
pub fn missing_text() -> String {
    format!(
        "The PAM service {SERVICE} is missing, so no password could unlock the screen. \
         Add {}/{SERVICE}, then check it with: posture lock --check",
        DIRS[0]
    )
}

/// Say on the desktop that the screen does not lock. It stays until it is
/// dismissed, and a later one takes its place. `false` when no notification
/// service took it within `wait`; the caller has logged the text either way.
pub fn notify_missing(wait: Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(send());
    });
    match rx.recv_timeout(wait) {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            log::warn!("lock: no notification about the missing PAM service: {e}");
            false
        }
        Err(_) => {
            log::warn!("lock: no notification about the missing PAM service within {wait:?}");
            false
        }
    }
}

fn send() -> zbus::Result<()> {
    let hints: HashMap<&str, Value> = HashMap::from([
        ("urgency", Value::U8(2)),
        ("x-canonical-private-synchronous", "posture-lock-pam".into()),
    ]);
    zbus::blocking::Connection::session()?.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(
            "Posture",
            0u32,
            "dialog-warning",
            "The screen does not lock",
            missing_text(),
            Vec::<&str>::new(),
            hints,
            0i32,
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of this test's own, gone when it ends.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("pstr-pam-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn dir(&self, name: &str) -> PathBuf {
            let dir = self.0.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_file_in_either_directory_counts() {
        let tmp = Tmp::new("there");
        let (etc, usr) = (tmp.dir("etc"), tmp.dir("usr"));
        let conf = tmp.0.join("pam.conf");
        let dirs = [etc.clone(), usr.clone()];
        assert!(!present_in(&dirs, &conf));
        std::fs::write(usr.join(SERVICE), "auth required pam_unix.so\n").unwrap();
        assert!(present_in(&dirs, &conf));
        std::fs::remove_file(usr.join(SERVICE)).unwrap();
        std::fs::write(etc.join(SERVICE), "auth required pam_unix.so\n").unwrap();
        assert!(present_in(&dirs, &conf));
    }

    #[test]
    fn what_pam_cannot_open_is_missing() {
        let tmp = Tmp::new("missing");
        let etc = tmp.dir("etc");
        let conf = tmp.0.join("pam.conf");
        let dirs = [etc.clone(), tmp.0.join("none")];
        // Another service's file, and the fallback that denies.
        std::fs::write(etc.join("login"), "").unwrap();
        std::fs::write(etc.join("other"), "").unwrap();
        assert!(!present_in(&dirs, &conf));
        // PAM does not read pam.conf next to a directory.
        std::fs::write(&conf, format!("{SERVICE} auth required pam_unix.so\n")).unwrap();
        assert!(!present_in(&dirs, &conf));
        // A link to nothing, and a directory of that name.
        std::os::unix::fs::symlink(tmp.0.join("gone"), etc.join(SERVICE)).unwrap();
        assert!(!present_in(&dirs, &conf));
        std::fs::remove_file(etc.join(SERVICE)).unwrap();
        std::fs::create_dir(etc.join(SERVICE)).unwrap();
        assert!(!present_in(&dirs, &conf));
    }

    #[test]
    fn a_machine_with_only_pam_conf_is_read_from_there() {
        let tmp = Tmp::new("conf");
        let conf = tmp.0.join("pam.conf");
        let dirs = [tmp.0.join("none")];
        assert!(!present_in(&dirs, &conf));
        std::fs::write(&conf, "# posture-lock\nlogin auth required pam_unix.so\n").unwrap();
        assert!(!present_in(&dirs, &conf));
        std::fs::write(&conf, "posture-lock auth required pam_unix.so\n").unwrap();
        assert!(present_in(&dirs, &conf));
    }
}
