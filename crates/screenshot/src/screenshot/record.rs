//! Screen recording: the region the selector was switched to Record on,
//! filmed by `wf-recorder`.
//!
//! The selector is the way in (`super::select::shot`, Tab or the switch at
//! its top), so a recording is aimed exactly like a screenshot: drag a
//! rectangle, or Enter for the whole output. The ways out are as short: the
//! screenshot shortcut again (`super::take` stops a running recording rather
//! than opening a selector the video would film), or the red glyph in the
//! bar. Either one ends here, in `stop`.
//!
//! wf-recorder is waited on from a worker thread, not the main loop: closing
//! an MP4 takes it a moment, and the moment it exits — asked to or not — is
//! when the card is posted. A recorder that died on its own says so with the
//! last thing it printed, instead of leaving the bar claiming a recording.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use swaypplet_base_core::service::Observed;
use swaypplet_notifyd::store::{StoreRef, store_add};
use swaypplet_notifyd::{Notification, Urgency};

use super::select::Selection;

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
    /// A recording is running (or being started): what the bar's glyph shows.
    pub static RECORDING_OBSERVED: Observed<bool> = Observed::new(false);
}

struct Active {
    /// `None` between the selector closing and wf-recorder starting.
    pid: Option<i32>,
    started: Instant,
    /// Set by `stop`: an exit after it is the end of a recording, not a crash.
    stopping: Cell<bool>,
}

/// Where video recordings land.
fn video_directory() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    Path::new(&home).join("Videos/Recordings")
}

fn stamp() -> String {
    glib::DateTime::now_local()
        .and_then(|t| t.format("%Y%m%d-%H%M%S"))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// Check if a screen recording is currently active.
pub fn is_recording() -> bool {
    RECORDING_OBSERVED.with(|r| r.with(|active| *active))
}

/// How long the current recording has run, if one is.
pub fn elapsed() -> Option<Duration> {
    ACTIVE.with(|a| a.borrow().as_ref().map(|a| a.started.elapsed()))
}

/// `1:05`, or `1:02:05` past the hour: the bar's tooltip and the card.
pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", (s / 60) % 60, s % 60),
    }
}

/// Where to point wf-recorder: the dragged region in the compositor's global
/// logical layout (`-g "x,y wxh"`), or the whole output by name (`-o`).
fn target(selection: &Selection, origin: Option<(i32, i32)>) -> Vec<String> {
    match (selection.area, origin) {
        (Some((x, y, w, h)), Some((ox, oy))) => {
            let x = ox + x.round() as i32;
            let y = oy + y.round() as i32;
            // Even sizes: H.264 at 4:2:0 refuses an odd width or height.
            let w = ((w.round() as i32) & !1).max(2);
            let h = ((h.round() as i32) & !1).max(2);
            vec!["-g".into(), format!("{x},{y} {w}x{h}")]
        }
        _ => vec!["-o".into(), selection.output.clone()],
    }
}

/// The top-left corner of the output called `connector`, in the layout.
fn output_origin(connector: &str) -> Option<(i32, i32)> {
    let display = gtk4::gdk::Display::default()?;
    display
        .monitors()
        .iter::<gtk4::gdk::Monitor>()
        .filter_map(Result::ok)
        .find(|m| m.connector().is_some_and(|c| c == connector))
        .map(|m| {
            let g = m.geometry();
            (g.x(), g.y())
        })
}

/// Start recording what `selection` covers.
pub fn start(store: &StoreRef, selection: &Selection) {
    if ACTIVE.with(|a| a.borrow().is_some()) {
        return;
    }

    let dir = video_directory();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        failed(store, &format!("Could not create {}: {e}", dir.display()));
        return;
    }
    let path = dir.join(format!("recording-{}.mp4", stamp()));
    let target = target(selection, output_origin(&selection.output));

    // On the bar at once: the owner just asked, and the glyph is the proof.
    ACTIVE.with(|a| {
        *a.borrow_mut() = Some(Active {
            pid: None,
            started: Instant::now(),
            stopping: Cell::new(false),
        })
    });
    RECORDING_OBSERVED.with(|r| r.set_if_changed(true));

    let store = store.clone();
    // The selector has been hidden, not yet taken off the screen: one frame
    // for the compositor, or the recording opens on the dimmed selector.
    glib::timeout_add_local_once(Duration::from_millis(150), move || {
        spawn(&store, path, target);
    });
}

fn spawn(store: &StoreRef, path: PathBuf, target: Vec<String>) {
    // Stopped before it started: nothing to film.
    if ACTIVE.with(|a| a.borrow().as_ref().is_none_or(|a| a.stopping.get())) {
        finished();
        return;
    }

    let mut cmd = Command::new("wf-recorder");
    cmd.args(&target)
        .arg("-f")
        .arg(&path)
        // wf-recorder asks before overwriting; nothing will answer it.
        .arg("-y")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            finished();
            failed(store, &format!("Could not start wf-recorder: {e}"));
            return;
        }
    };
    let pid = child.id() as i32;
    ACTIVE.with(|a| {
        if let Some(a) = a.borrow_mut().as_mut() {
            a.pid = Some(pid);
            a.started = Instant::now();
        }
    });
    log::info!(
        "record: wf-recorder {} -> {}",
        target.join(" "),
        path.display()
    );

    let store = store.clone();
    swaypplet_base_core::spawn::spawn_work(
        move || {
            let mut err = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut err);
            }
            let status = child.wait();
            (status.map(|s| s.success()).unwrap_or(false), err)
        },
        move |(_ok, err)| {
            let asked = ACTIVE.with(|a| a.borrow().as_ref().is_some_and(|a| a.stopping.get()));
            let length = elapsed().unwrap_or_default();
            finished();
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if size > 0 {
                saved(&store, path, length, asked);
            } else {
                let _ = std::fs::remove_file(&path);
                let last = err.lines().rev().find(|l| !l.trim().is_empty());
                failed(
                    &store,
                    last.unwrap_or("wf-recorder stopped without a video"),
                );
            }
        },
    );
}

/// Stop the running recording. The card comes when wf-recorder has written
/// the file and exited, which `spawn`'s worker notices.
pub fn stop() {
    ACTIVE.with(|a| {
        let Some(active) = a
            .borrow()
            .as_ref()
            .map(|a| (a.pid, a.stopping.replace(true)))
        else {
            return;
        };
        // SIGINT, not SIGKILL: wf-recorder closes the MP4 on it, and a file
        // killed without its index does not play. Not started yet: `spawn`
        // sees `stopping` and does not start.
        if let (Some(pid), false) = active {
            unsafe {
                libc::kill(pid, libc::SIGINT);
            }
        }
    });
}

/// The recording is over, however it ended.
fn finished() {
    ACTIVE.with(|a| a.borrow_mut().take());
    RECORDING_OBSERVED.with(|r| r.set_if_changed(false));
}

fn saved(store: &StoreRef, path: PathBuf, length: Duration, asked: bool) {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let summary = if asked {
        format!("Recording saved · {}", clock(length))
    } else {
        format!("Recording ended · {}", clock(length))
    };
    let id = store_add(
        store,
        Notification {
            app_name: "Screen Recorder".into(),
            summary,
            body: format!("{file_name} in Videos/Recordings"),
            actions: vec![
                ("open".to_string(), "Play".to_string()),
                ("delete".to_string(), "Delete".to_string()),
            ],
            urgency: Urgency::Normal,
            expire_timeout: 8000,
            resident: true,
            ..Default::default()
        },
    );
    super::CARDS.with(|c| c.borrow_mut().remember(id, path));
}

fn failed(store: &StoreRef, why: &str) {
    log::warn!("record: {why}");
    store_add(
        store,
        Notification {
            app_name: "Screen Recorder".into(),
            summary: "Recording failed".into(),
            body: why.to_string(),
            urgency: Urgency::Critical,
            expire_timeout: 8000,
            ..Default::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenshot::capture::Image;
    use crate::screenshot::select::Mode;

    fn selection(area: Option<(f64, f64, f64, f64)>) -> Selection {
        Selection {
            output: "DP-1".into(),
            image: Image {
                width: 0,
                height: 0,
                pixels: Vec::new(),
            },
            area,
            mode: Mode::Record,
        }
    }

    #[test]
    fn a_region_is_placed_in_the_global_layout() {
        let s = selection(Some((10.4, 20.0, 300.0, 200.0)));
        assert_eq!(target(&s, Some((2560, 0))), vec!["-g", "2570,20 300x200"]);
    }

    #[test]
    fn a_region_is_rounded_to_even_sides_for_the_encoder() {
        let s = selection(Some((0.0, 0.0, 301.0, 199.0)));
        assert_eq!(target(&s, Some((0, 0))), vec!["-g", "0,0 300x198"]);
    }

    #[test]
    fn the_whole_output_is_recorded_by_name() {
        assert_eq!(target(&selection(None), Some((0, 0))), vec!["-o", "DP-1"]);
        // No layout position known: the output, not a guessed rectangle.
        let s = selection(Some((0.0, 0.0, 10.0, 10.0)));
        assert_eq!(target(&s, None), vec!["-o", "DP-1"]);
    }

    #[test]
    fn the_clock_reads_minutes_then_hours() {
        assert_eq!(clock(Duration::from_secs(5)), "0:05");
        assert_eq!(clock(Duration::from_secs(65)), "1:05");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
    }
}
