//! What is being captured: a screen cast, or the camera. Read from
//! PipeWire's node graph, through `pw-dump --monitor`.
//!
//! # Why the graph, and why `pw-dump`
//!
//! Neither condition has a signal of its own (history/shell-ideas-2026-08.md,
//! item 4): v4l2 has no in-use broadcast, and the ScreenCast portal can start
//! a cast but not list the live ones. Both are plain in PipeWire's graph. A
//! screen cast is a `Video/Source` node that is no device: the wlr portal
//! makes one per session (`xdpw-stream`) and removes it when the session
//! ends. The camera is a `Video/Source` node from a device API (`libcamera`,
//! `v4l2`) whose state is `running`.
//!
//! libpipewire itself cannot be linked here (`swaypplet_audio` explains the
//! bindgen collision), and the PulseAudio protocol that the audio service
//! uses carries no video. `pw-dump --monitor` is PipeWire's own client
//! printing the graph as JSON and then each change as it happens, so this is
//! still pushed rather than polled: one child process blocked in its own
//! loop, one thread here blocked on its pipe, and nothing wakes while the
//! graph is still.
//!
//! What it cannot see: a capture that never enters PipeWire, such as OBS
//! reading the screen directly over `wlr-screencopy`. The portal is the path
//! every browser and call app takes.
//!
//! # Only while unlocked
//!
//! "Still" is the graph's, not the machine's: `pw-dump` prints every client
//! that connects and every node that changes state, anyone's, and the
//! thread wakes for each one to find nothing about video in it (five times a
//! second on a locked laptop, more while audio clients come and go). Nobody
//! sees the marks while the session is locked, so the child and the thread
//! end with the lock ([`swaypplet_base_core::locked`]) and start again with the
//! unlock, whose first dump is the whole graph: the state is right again
//! with the first batch. While locked the last state stays as it was.
//!
//! `SWAYPPLET_PW_DUMP` names another program to run instead, for the
//! harness: a script that prints a portal stream and later its removal
//! drives the whole path without a real cast.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::BufReader;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use swaypplet_base_core::service::{Changes, Observed, Subscription, reconnect};
use swaypplet_base_core::wayland::lock;

/// The two things the graph says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureState {
    /// A screen-cast stream exists.
    pub screen: bool,
    /// A camera is streaming.
    pub camera: bool,
}

pub struct CaptureService {
    state: Rc<Observed<CaptureState>>,
    /// The running monitor's gate: `None` while locked.
    gate: RefCell<Option<Gate>>,
    /// Starts and stops the monitor with the lock.
    _locked: RefCell<Option<Subscription>>,
}

impl CaptureService {
    pub fn start() -> Rc<Self> {
        let service = Rc::new(Self {
            state: Rc::new(Observed::new(CaptureState::default())),
            gate: RefCell::new(None),
            _locked: RefCell::new(None),
        });
        swaypplet_base_core::locked::follow();
        let weak = Rc::downgrade(&service);
        *service._locked.borrow_mut() = Some(swaypplet_base_core::locked::subscribe(move || {
            if let Some(service) = weak.upgrade() {
                service.follow_lock();
            }
        }));
        service.follow_lock();
        service
    }

    /// Run the monitor exactly while the session is unlocked.
    fn follow_lock(&self) {
        let locked = swaypplet_base_core::locked::is_locked();
        let mut gate = self.gate.borrow_mut();
        match (locked, gate.is_some()) {
            (true, true) => {
                if let Some(gate) = gate.take() {
                    gate.close();
                }
                log::debug!("capture: locked, monitor stopped");
            }
            (false, false) => *gate = Some(self.monitor()),
            _ => {}
        }
    }

    /// Start a monitor thread; its states land in `self.state` until its
    /// gate closes.
    fn monitor(&self) -> Gate {
        let gate = Gate::default();
        let (tx, rx) = async_channel::unbounded::<CaptureState>();
        let for_thread = gate.clone();
        swaypplet_base_core::spawn::spawn_thread("capture", move || run(&tx, &for_thread));
        self.state.follow_with(rx, |current, state| {
            if current.set_if_changed(state) {
                log::info!("capture: {state:?}");
            }
        });
        gate
    }

    /// The observers of this service's state.
    pub fn changes(&self) -> &Changes {
        self.state.changes()
    }

    pub fn snapshot(&self) -> CaptureState {
        self.state.with(|s| *s)
    }
}

// ── The thread ──────────────────────────────────────────────────────────

/// The way the GTK side ends a monitor: closing kills the child, whose
/// pipe then ends, and the thread finds the gate closed and exits instead
/// of starting another.
#[derive(Clone, Default)]
struct Gate(Arc<Mutex<GateState>>);

#[derive(Default)]
struct GateState {
    closed: bool,
    /// The running child, while there is one. Cleared before it is reaped,
    /// so a kill never reaches a pid that has been handed out again.
    child: Option<u32>,
}

impl Gate {
    fn close(&self) {
        let mut state = lock(&self.0);
        state.closed = true;
        if let Some(pid) = state.child.take() {
            kill(pid);
        }
    }

    fn is_closed(&self) -> bool {
        lock(&self.0).closed
    }

    /// Record the running child, or kill it at once when the gate closed
    /// while it started. `false` when it was killed.
    fn hold(&self, pid: u32) -> bool {
        let mut state = lock(&self.0);
        if state.closed {
            kill(pid);
            return false;
        }
        state.child = Some(pid);
        true
    }

    fn release(&self) {
        lock(&self.0).child = None;
    }
}

fn kill(pid: u32) {
    // SAFETY: a plain syscall on a pid this process spawned and has not
    // reaped yet (the gate drops it before the wait).
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
}

fn run(tx: &async_channel::Sender<CaptureState>, gate: &Gate) {
    let program = std::env::var("SWAYPPLET_PW_DUMP").unwrap_or_else(|_| "pw-dump".into());
    reconnect(
        "capture",
        || session(&program, tx, gate),
        |failure| {
            if gate.is_closed() {
                return false;
            }
            match failure {
                Fatal(e) => {
                    log::warn!("capture: {e}; screen sharing and the camera go unseen");
                    false
                }
                // Whatever was live went with the process that saw it.
                Retry(_) => tx.send_blocking(CaptureState::default()).is_ok(),
            }
        },
    );
}

enum Failure {
    /// Not worth another try: the program is not there.
    Fatal(String),
    /// The child ended or said something unreadable: start it again.
    Retry(String),
}
use Failure::{Fatal, Retry};

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Fatal(e) | Retry(e)) = self;
        f.write_str(e)
    }
}

/// One child's lifetime. `Ok(())` means the GTK side is gone or closed
/// the gate.
fn session(
    program: &str,
    tx: &async_channel::Sender<CaptureState>,
    gate: &Gate,
) -> Result<(), Failure> {
    if gate.is_closed() {
        return Ok(());
    }
    let mut child = Command::new(program)
        .args(["--monitor", "--no-colors"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Fatal(format!("{program} not found")),
            _ => Retry(format!("{program}: {e}")),
        })?;
    if !gate.hold(child.id()) {
        let _ = child.wait();
        return Ok(());
    }
    let stdout = child.stdout.take().ok_or(Retry("no stdout".into()))?;
    let mut graph = Graph::default();
    let mut last = None;
    let batches =
        serde_json::Deserializer::from_reader(BufReader::new(stdout)).into_iter::<Vec<Value>>();
    let result = (|| {
        for batch in batches {
            let batch = batch.map_err(|e| Retry(format!("{program}: {e}")))?;
            graph.apply(&batch);
            let state = graph.state();
            // A closed gate's last batch is the kill's, not the graph's.
            if gate.is_closed() {
                return Ok(());
            }
            if last != Some(state) {
                last = Some(state);
                if tx.send_blocking(state).is_err() {
                    return Ok(());
                }
            }
        }
        Err(Retry(format!("{program} exited")))
    })();
    gate.release();
    let _ = child.kill();
    let _ = child.wait();
    result
}

// ── The graph (unit-tested below) ───────────────────────────────────────

/// What one video node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Screen,
    Camera,
}

#[derive(Debug, Clone)]
struct Node {
    kind: Kind,
    running: bool,
}

/// The video nodes, by PipeWire object id.
#[derive(Debug, Default)]
struct Graph {
    nodes: HashMap<u64, Node>,
}

impl Graph {
    /// One batch of `pw-dump` output: the whole graph at first, then each
    /// change. A removed object is `{"id": N, "info": null}`. An update may
    /// carry only what changed, so a node that already has a kind keeps it
    /// when its props are absent.
    fn apply(&mut self, batch: &[Value]) {
        for object in batch {
            let Some(id) = object.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let info = object.get("info");
            if info.is_none_or(Value::is_null) {
                self.nodes.remove(&id);
                continue;
            }
            if object.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Node") {
                continue;
            }
            let info = info.unwrap_or(&Value::Null);
            let state = info.get("state").and_then(Value::as_str);
            let kind = info.get("props").map(kind_of);
            match kind {
                Some(None) => {
                    self.nodes.remove(&id);
                }
                Some(Some(kind)) => {
                    let running = match state {
                        Some(state) => state == "running",
                        None => self.nodes.get(&id).is_some_and(|n| n.running),
                    };
                    self.nodes.insert(id, Node { kind, running });
                }
                None => {
                    if let (Some(node), Some(state)) = (self.nodes.get_mut(&id), state) {
                        node.running = state == "running";
                    }
                }
            }
        }
    }

    fn state(&self) -> CaptureState {
        CaptureState {
            screen: self.nodes.values().any(|n| n.kind == Kind::Screen),
            camera: self
                .nodes
                .values()
                .any(|n| n.kind == Kind::Camera && n.running),
        }
    }
}

/// A node's kind from its props, or `None` for anything that is not video.
fn kind_of(props: &Value) -> Option<Kind> {
    let get = |k: &str| props.get(k).and_then(Value::as_str);
    if get("media.class") != Some("Video/Source") {
        return None;
    }
    let device = get("device.api").is_some() || get("api.v4l2.path").is_some();
    if device || get("media.role") == Some("Camera") {
        Some(Kind::Camera)
    } else {
        Some(Kind::Screen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: u64, state: &str, props: Value) -> Value {
        json!({ "id": id, "type": "PipeWire:Interface:Node",
                "info": { "state": state, "props": props } })
    }

    fn camera(id: u64, state: &str) -> Value {
        node(
            id,
            state,
            json!({ "media.class": "Video/Source", "device.api": "libcamera",
                    "media.role": "Camera", "node.name": "libcamera_input.LNK0" }),
        )
    }

    fn portal(id: u64, state: &str) -> Value {
        node(
            id,
            state,
            json!({ "media.class": "Video/Source", "node.name": "xdpw-stream" }),
        )
    }

    /// A stand-in for `pw-dump --monitor`: a portal stream, then silence,
    /// as a still graph would be.
    fn still_monitor(dir: &std::path::Path) -> String {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("pw-dump");
        let batch = r#"[{"id":90,"type":"PipeWire:Interface:Node","info":{"state":"running","props":{"media.class":"Video/Source"}}}]"#;
        std::fs::write(&path, format!("#!/bin/sh\necho '{batch}'\nexec sleep 30\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn closing_the_gate_ends_the_child_and_the_thread() {
        let dir = std::env::temp_dir().join(format!("swpp-capture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = still_monitor(&dir);
        let (tx, rx) = async_channel::unbounded();
        let gate = Gate::default();
        let for_thread = gate.clone();
        let thread = std::thread::spawn(move || {
            reconnect(
                "capture-test",
                || session(&program, &tx, &for_thread),
                |_| !for_thread.is_closed(),
            )
        });
        let first = rx.recv_blocking().unwrap();
        assert!(first.screen);
        let pid = lock(&gate.0).child.expect("the child is held");
        let started = std::time::Instant::now();
        gate.close();
        thread.join().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        // Reaped, not merely signalled.
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        // Nothing more came from a monitor that was told to stop.
        assert!(rx.try_recv().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_gate_closed_before_the_start_kills_the_child_it_gets() {
        let gate = Gate::default();
        gate.close();
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        assert!(!gate.hold(child.id()));
        assert!(!child.wait().unwrap().success());
    }

    #[test]
    fn an_idle_camera_is_not_capture() {
        let mut g = Graph::default();
        g.apply(&[
            camera(53, "suspended"),
            node(60, "running", json!({ "media.class": "Audio/Sink" })),
        ]);
        assert_eq!(g.state(), CaptureState::default());
    }

    #[test]
    fn a_running_camera_is_and_stops_being() {
        let mut g = Graph::default();
        g.apply(&[camera(53, "suspended")]);
        // An update that carries only the state keeps the node's kind.
        g.apply(&[json!({ "id": 53, "type": "PipeWire:Interface:Node",
                          "info": { "state": "running" } })]);
        assert!(g.state().camera);
        g.apply(&[json!({ "id": 53, "type": "PipeWire:Interface:Node",
                          "info": { "state": "idle" } })]);
        assert!(!g.state().camera);
    }

    #[test]
    fn a_portal_stream_is_a_shared_screen_until_it_is_removed() {
        let mut g = Graph::default();
        g.apply(&[camera(53, "suspended"), portal(90, "paused")]);
        assert_eq!(
            g.state(),
            CaptureState {
                screen: true,
                camera: false
            }
        );
        g.apply(&[json!({ "id": 90, "info": null })]);
        assert!(!g.state().screen);
    }

    #[test]
    fn a_node_whose_props_stop_being_video_drops_out() {
        let mut g = Graph::default();
        g.apply(&[portal(90, "running")]);
        g.apply(&[node(
            90,
            "running",
            json!({ "media.class": "Stream/Output/Audio" }),
        )]);
        assert!(!g.state().screen);
    }
}
