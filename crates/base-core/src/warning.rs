//! A notification for what the user has to put right on this computer, sent to
//! whatever shows notifications: Posture, or the program that has its place.

use std::collections::HashMap;
use std::time::Duration;

use zbus::zvariant::Value;

/// Show it, urgent, until it is dismissed. A later one with the same `key`
/// takes its place. Blocks for up to `wait`; `false` when no notification
/// service took it by then.
pub fn show(key: &'static str, summary: &'static str, body: &str, wait: Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let body = body.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(send(key, summary, &body));
    });
    match rx.recv_timeout(wait) {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            log::warn!("no notification \"{summary}\": {e}");
            false
        }
        Err(_) => {
            log::warn!("no notification \"{summary}\" within {wait:?}");
            false
        }
    }
}

fn send(key: &str, summary: &str, body: &str) -> zbus::Result<()> {
    let hints: HashMap<&str, Value> = HashMap::from([
        ("urgency", Value::U8(2)),
        ("x-canonical-private-synchronous", key.into()),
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
            summary,
            body,
            Vec::<&str>::new(),
            hints,
            0i32,
        ),
    )?;
    Ok(())
}
