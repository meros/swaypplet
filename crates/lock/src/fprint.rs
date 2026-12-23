//! Fingerprint verification for the lock screen, concurrent with password
//! entry. A thin adapter over the shared [`swaypplet_fp::verify_engine`].
//!
//! Talks to fprintd directly on the system bus instead of going through PAM:
//! the PAM stack stays password-only (a pam_fprintd module in the stack would
//! double-claim the device), and typed zbus deserialization rules out the
//! null-field crashes the old patched swaylock-effects C path guarded against.
//!
//! Worker model: a std::thread runs a current-thread tokio runtime and pushes
//! [`swaypplet_fp::EngineEvent`]s over an async channel, which the GTK side
//! awaits, the way it awaits the face worker's. The engine verifies
//! the lock's *own* user (empty username = the caller) at a constant target and
//! unlocks on the first match; the worker never gives up while the session is
//! locked — fprintd restarts (e.g. across suspend/resume) surface as
//! claim/verify errors, and the engine's reclaim loop picks the reader back up.

use swaypplet_base_core::logind::{SessionGate, watch_session_active, watch_sleep};
use swaypplet_fp::{EngineEvent, Flow, verify_engine};

/// Spawn the fingerprint worker. Returns the event channel; the thread is
/// detached and exits after a match (the engine's sink returns `Stop`) or when
/// the process dies (fprintd auto-releases the claim when our bus connection
/// drops). `asleep` says the machine is on its way to sleep already.
pub fn start(asleep: bool) -> async_channel::Receiver<EngineEvent> {
    let (tx, rx) = async_channel::unbounded();
    swaypplet_base_core::spawn::spawn_tokio("fprint", run(tx, asleep));
    rx
}

async fn run(tx: async_channel::Sender<EngineEvent>, asleep: bool) {
    let conn = match zbus::Connection::system().await {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.try_send(EngineEvent::Unavailable(format!("system bus: {e}")));
            return;
        }
    };

    // Gate the claim on our own session being active: with fast user
    // switching, a backgrounded locker holding the reader would starve the
    // greeter (or the active user's locker). Release while inactive, reclaim
    // on return.
    let (active_tx, active_rx) = tokio::sync::watch::channel(true);
    tokio::spawn(watch_session_active(
        conn.clone(),
        SessionGate::Own(std::process::id()),
        active_tx,
    ));
    // Gate the claim on the system being awake too: a claim held across
    // suspend wedges the synaptics device open inside fprintd. Release before
    // sleep, reclaim on resume (the engine holds a delay-inhibitor while
    // claimed so our release lands first).
    //
    // Seed from the lock reason: a sleep-triggered locker is born *inside*
    // the PrepareForSleep window, before `watch_sleep`'s first report can
    // land, and must not claim the reader on the way into suspend. The
    // watcher's own read of logind's current state overwrites this within
    // a round trip either way.
    // Not the environment directly: a pre-warmed locker is spawned before
    // anyone knows why the next lock will happen, so the reason arrives on
    // stdin instead (crate::reason).
    let born_sleeping = asleep || crate::reason() == "sleep";
    let (sleep_tx, sleep_rx) = tokio::sync::watch::channel(born_sleeping);
    tokio::spawn(watch_sleep(conn.clone(), sleep_tx));

    // Constant target: the lock always verifies its own user (empty = the
    // caller). Hold the sender for the engine's lifetime so the target channel
    // never closes (a closed target tells the engine to stop).
    let (_target_tx, target_rx) = tokio::sync::watch::channel(Some(String::new()));

    // Forward every engine event to the GTK side; a match unlocks, so the sink
    // returns `Stop` and the engine tears down after releasing the reader. A
    // dead channel means the process is exiting — also stop. Unbounded, so
    // `try_send` only fails on a closed channel.
    let sink = move |ev: EngineEvent| {
        let unlock = matches!(ev, EngineEvent::Match(_));
        if tx.try_send(ev).is_err() || unlock {
            Flow::Stop
        } else {
            Flow::Continue
        }
    };

    verify_engine(conn, target_rx, active_rx, sleep_rx, sink).await;
}
