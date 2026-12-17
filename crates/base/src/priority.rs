//! A higher CPU priority for the threads that stand between a key and a
//! frame: the GTK main thread and the thread that reads sway's binding
//! events (`sway::ipc::watch_panel_bindings`).
//!
//! On an idle machine a thread at nice 0 wakes at once. With every core
//! busy (a build, a test suite) it waits its turn behind the hogs, and the
//! Helm's open, its typing and the bar all wait with it. rtkit, the
//! session's priority broker that PipeWire uses for its audio threads,
//! lowers a thread's nice level on request without any privilege of our
//! own. It sets `SCHED_RESET_ON_FORK` with it, so a process spawned from
//! that thread (an app the launcher starts) starts at nice 0 again.
//!
//! The nice level, not a realtime class: a realtime GTK thread that spins
//! on a bad frame would starve the machine, and rtkit would kill it.
//! `SWAYPPLET_NO_PRIORITY=1` leaves every thread at nice 0, for an A/B.

/// The nice level asked for. PipeWire's own threads ask for -11; rtkit's
/// default floor is -15.
const NICE: i32 = -10;

/// Ask rtkit to give the calling thread [`NICE`]. Blocking, a few ms on the
/// system bus: call it from the thread itself only when that thread may
/// wait, else use [`raise_thread_soon`].
pub fn raise_this_thread(name: &str) {
    raise(name, this_tid());
}

/// The kernel's id for the calling thread, to hand to [`raise_thread_soon`].
pub fn this_tid() -> u64 {
    // SAFETY: gettid has no preconditions.
    unsafe { libc::gettid() as u64 }
}

/// Ask rtkit to raise thread `tid` of this process, from a worker, so the
/// caller (the GTK main thread) does not wait on the bus.
pub fn raise_thread_soon(name: &'static str, tid: u64) {
    crate::spawn::spawn_thread("rtkit", move || raise(name, tid));
}

fn raise(name: &str, tid: u64) {
    if std::env::var_os("SWAYPPLET_NO_PRIORITY").is_some() {
        return;
    }
    match ask_rtkit(tid) {
        Ok(()) => log::info!("{name}: thread {tid} raised to nice {NICE} by rtkit"),
        // No rtkit (a container, a test session): the thread keeps nice 0,
        // which is how it always ran.
        Err(e) => log::info!("{name}: thread {tid} stays at nice 0: {e}"),
    }
}

fn ask_rtkit(tid: u64) -> Result<(), String> {
    let conn = crate::dbus::system()?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.RealtimeKit1",
        "/org/freedesktop/RealtimeKit1",
        "org.freedesktop.RealtimeKit1",
    )
    .map_err(|e| format!("rtkit: {e}"))?;
    // rtkit's own floor; asking below it fails the whole call.
    let floor = proxy.get_property::<i32>("MinNiceLevel").unwrap_or(NICE);
    proxy
        .call_method("MakeThreadHighPriority", &(tid, NICE.max(floor)))
        .map(|_| ())
        .map_err(|e| format!("rtkit: {e}"))
}
