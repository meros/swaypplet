//! Follow files by inotify (GIO's file monitor), not by polling.
//!
//! The settings, the wallpaper's cache line and the other files one process
//! writes and another reads used to be `stat`ed once a second in every
//! process that cared. That is a wake-up a second each, forever, for files
//! that change a few times a day. A monitor wakes the process only when the
//! file moved.
//!
//! The parent directory is watched, not the file: every writer here saves
//! by writing a temporary file and renaming it over the old one, which a
//! monitor on the old file's inode does not see, and the file may not exist
//! yet when the watch starts. Events for other names in the directory are
//! dropped.
//!
//! Bursts (a save is a create, a write and a rename) collapse into one call
//! after [`SETTLE`], so a reader never reloads a half-written file twice.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;

/// How long after the last event of a burst the callback runs.
pub const SETTLE: Duration = Duration::from_millis(60);

/// Handles that keep the monitors alive; dropping them stops the watch.
pub struct Monitors(#[allow(dead_code)] Vec<gio::FileMonitor>);

/// Call `on_change` on this thread's main context after any of `files`
/// changed, was created, replaced or removed. The returned handle must be
/// kept for as long as the watch should last.
pub fn files(files: &[PathBuf], on_change: impl Fn() + 'static) -> Monitors {
    files_within(files, SETTLE, on_change)
}

/// [`files`] with its own settle time, for a file that is only ever touched
/// (a signal, with no half-written content to wait out).
pub fn files_within(
    files: &[PathBuf],
    settle: Duration,
    on_change: impl Fn() + 'static,
) -> Monitors {
    let on_change: Rc<dyn Fn()> = Rc::new(on_change);
    let pending: Rc<crate::spawn::Timeout> = Rc::default();
    let mut monitors = Vec::new();
    for path in files {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            continue;
        };
        let name = name.to_owned();
        let Ok(monitor) = gio::File::for_path(dir)
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        else {
            log::warn!("watch: cannot monitor {}", dir.display());
            continue;
        };
        let on_change = on_change.clone();
        let pending = pending.clone();
        monitor.connect_changed(move |_, file, other, _| {
            let named = |f: &gio::File| f.basename().is_some_and(|b| b.as_os_str() == name);
            if !named(file) && !other.is_some_and(named) {
                return;
            }
            let on_change = on_change.clone();
            pending.arm(settle, move || on_change());
        });
        monitors.push(monitor);
    }
    Monitors(monitors)
}

/// [`files`] for a process with no GLib main loop of its own: a thread
/// blocks on a raw inotify descriptor, and `on_change` is called on that
/// thread.
///
/// Deliberately not GIO. A `GFileMonitor` drags in GLib's worker thread, its
/// thread pool, the GIO module scan (gvfs, which opens a D-Bus connection
/// and a `gdbus` thread) and their heap, all in a process (`posture idle`)
/// that otherwise never touches GLib. The rules are the same as [`files`]:
/// the parent directory is watched, events for other names are dropped, and
/// a burst settles for [`SETTLE`] before the one call.
///
/// Unlike there, a parent directory that is missing is made first: GIO looks
/// for it now and then, inotify cannot watch what is not there, and on a new
/// account the settings' directory comes with the first change.
pub fn files_on_thread(paths: Vec<PathBuf>, on_change: impl Fn() + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("file-watch".into())
        .spawn(move || {
            if let Err(e) = inotify_loop(&paths, SETTLE, &on_change) {
                log::warn!("watch: {paths:?}: {e}");
            }
        });
    if let Err(e) = spawned {
        log::warn!("watch: thread: {e}");
    }
}

/// The directory each watch descriptor names, and the file names in it that
/// matter.
struct Watched {
    wd: i32,
    names: Vec<std::ffi::OsString>,
}

fn inotify_loop(paths: &[PathBuf], settle: Duration, on_change: &dyn Fn()) -> std::io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    // SAFETY: plain syscall with no pointer arguments.
    let raw = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `raw` is a fresh descriptor this function alone owns.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };

    let mask = libc::IN_CLOSE_WRITE
        | libc::IN_MOVED_TO
        | libc::IN_MOVED_FROM
        | libc::IN_CREATE
        | libc::IN_DELETE;
    let mut watched: Vec<Watched> = Vec::new();
    for path in paths {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            continue;
        };
        if let Err(e) = std::fs::create_dir_all(dir) {
            log::warn!("watch: cannot make {}: {e}", dir.display());
        }
        let Ok(c_dir) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
            continue;
        };
        // SAFETY: `c_dir` is a valid NUL-terminated string for the call.
        let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c_dir.as_ptr(), mask) };
        if wd < 0 {
            log::warn!(
                "watch: cannot monitor {}: {}",
                dir.display(),
                std::io::Error::last_os_error()
            );
            continue;
        }
        // inotify hands back the same descriptor for a directory added twice.
        match watched.iter_mut().find(|w| w.wd == wd) {
            Some(w) => w.names.push(name.to_owned()),
            None => watched.push(Watched {
                wd,
                names: vec![name.to_owned()],
            }),
        }
    }
    if watched.is_empty() {
        return Err(std::io::Error::other("nothing to watch"));
    }

    let header = std::mem::size_of::<libc::inotify_event>();
    let mut buf = vec![0u8; 4096];
    let mut pending = false;
    loop {
        // Block until something happens; once a relevant event is pending,
        // wait at most `settle` for the burst to go quiet.
        let timeout = if pending {
            i32::try_from(settle.as_millis()).unwrap_or(i32::MAX)
        } else {
            -1
        };
        let mut pfd = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid pollfd for the duration of the call.
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if ready == 0 {
            pending = false;
            on_change();
            continue;
        }
        // SAFETY: `buf` is writable for `buf.len()` bytes.
        let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        let n = n as usize;
        let mut off = 0;
        while off + header <= n {
            // SAFETY: the kernel wrote a whole `inotify_event` at `off`
            // (checked against `n` above); `read_unaligned` copes with the
            // buffer's alignment.
            let ev: libc::inotify_event =
                unsafe { std::ptr::read_unaligned(buf[off..].as_ptr().cast()) };
            let name_len = ev.len as usize;
            let name_end = (off + header + name_len).min(n);
            let raw_name = &buf[off + header..name_end];
            let name = raw_name.split(|b| *b == 0).next().unwrap_or(&[]);
            let name = std::ffi::OsStr::from_bytes(name);
            if watched
                .iter()
                .any(|w| w.wd == ev.wd && w.names.iter().any(|n| n == name))
            {
                pending = true;
            }
            off += header + name_len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_replace_by_rename_is_one_call_and_other_names_are_none() {
        let dir = std::env::temp_dir().join(format!("pstr-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("settings.json");
        let (tx, rx) = mpsc::channel();
        files_on_thread(vec![target.clone()], move || {
            let _ = tx.send(());
        });
        std::thread::sleep(Duration::from_millis(100));

        std::fs::write(dir.join("other.json"), b"x").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());

        let tmp = dir.join(".settings.json.tmp");
        std::fs::write(&tmp, b"{}").unwrap();
        std::fs::rename(&tmp, &target).unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new account has no `~/.config/posture` when the session starts.
    #[test]
    fn a_file_in_a_directory_that_is_not_there_yet_is_seen() {
        let root = std::env::temp_dir().join(format!("pstr-watch-new-{}", std::process::id()));
        let target = root.join("posture").join("settings.json");
        let (tx, rx) = mpsc::channel();
        files_on_thread(vec![target.clone()], move || {
            let _ = tx.send(());
        });
        std::thread::sleep(Duration::from_millis(100));
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, b"{}").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }
}
