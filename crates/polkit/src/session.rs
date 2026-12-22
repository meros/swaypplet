//! The logind session the polkit agent registers for.
//!
//! polkitd accepts a `unix-session` Subject from an agent only when it is the
//! session polkitd itself attributes to the caller ("Passed session and the
//! session the caller is in differs"). For a process inside a session that is
//! its own session; for one outside any (this agent runs as a user unit under
//! user@.service) polkitd falls back to the user's *display* session. logind's
//! `GetSession("auto")` answers by the same rule, so ask it, and ask again
//! every time: the display session changes whenever the user logs in again
//! (a greeter hand-off after the lock, a compositor restart), and
//! `$XDG_SESSION_ID`, imported into the user manager once, does not follow.

use std::collections::HashMap;

use swaypplet_base_core::logind;
use zbus::zvariant::{OwnedValue, Value};

/// The session polkitd will see this process in, right now.
pub async fn current_session_id(system_bus: &zbus::Connection) -> zbus::Result<String> {
    let manager = logind::ManagerProxy::new(system_bus).await?;
    let path = manager.get_session("auto").await?;
    logind::session_at(system_bus, path).await?.id().await
}

/// Build the polkit Subject details map for a `unix-session` subject.
pub fn subject_details(session_id: &str) -> zbus::Result<HashMap<String, OwnedValue>> {
    let mut details = HashMap::new();
    let value = Value::from(session_id.to_string());
    details.insert("session-id".to_string(), OwnedValue::try_from(value)?);
    Ok(details)
}
