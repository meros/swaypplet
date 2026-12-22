//! D-Bus implementation of `org.freedesktop.PolicyKit1.AuthenticationAgent`.
//!
//! Mirrors the threading model of `services/notifications/dbus.rs`: a dedicated
//! background thread runs a current-thread tokio runtime hosting the zbus
//! object server. RPC calls are forwarded to the GTK main thread over an
//! `async_channel`; the main thread fulfils each request and
//! signals completion through a `tokio::sync::oneshot::Sender` carried in
//! the event payload.

use std::collections::HashMap;

use tokio::sync::oneshot;
use zbus::export::futures_util::StreamExt;
use zbus::interface;
use zbus::zvariant::OwnedValue;

use super::session;

/// One identity polkit is willing to accept for this auth request.
/// Right now we only handle `unix-user`; group identities are rare and the
/// upstream agents don't really handle them either.
#[derive(Debug, Clone)]
pub struct ResolvedIdentity {
    pub username: String,
    pub uid: u32,
}

/// A polkit auth request, normalised for the GTK main thread.
#[derive(Debug, Clone)]
pub struct AuthRequest {
    pub action_id: String,
    pub message: String,
    pub icon_name: String,
    pub details: HashMap<String, String>,
    pub cookie: String,
    pub identities: Vec<ResolvedIdentity>,
}

/// Outcome reported back from the GTK main thread once the user has
/// either authenticated, given up, or hit an unrecoverable error.
#[derive(Debug)]
pub enum AuthOutcome {
    /// Auth succeeded. polkit-agent-helper-1 has already called
    /// `AuthenticationAgentResponse2`; we just need to return Ok().
    Success,
    /// User cancelled. Return an error so polkit knows to deny.
    Cancelled,
    /// Something went wrong (helper missing, spawn failed, etc.).
    Error(String),
}

/// Events sent from the zbus thread → GTK main thread.
pub enum AgentEvent {
    Begin {
        request: AuthRequest,
        reply: oneshot::Sender<AuthOutcome>,
    },
    Cancel {
        cookie: String,
    },
}

/// The zbus interface object. Holds only a Send+Sync handle to the event
/// channel — all real work happens on the main thread.
pub struct Agent {
    sender: async_channel::Sender<AgentEvent>,
}

#[interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    /// polkit calls this when something needs authorisation. The call
    /// blocks (from polkit's POV) until we respond — that's how we report
    /// success/failure.
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> zbus::fdo::Result<()> {
        log::info!(
            "polkit BeginAuthentication: action={action_id} cookie={cookie} \
             identities={}",
            identities.len()
        );

        let resolved: Vec<ResolvedIdentity> = identities
            .iter()
            .filter_map(|(kind, ident_details)| {
                if kind != "unix-user" {
                    return None;
                }
                let uid_value = ident_details.get("uid")?;
                let uid = u32::try_from(&**uid_value).ok()?;
                let username =
                    swaypplet_base_core::user::name_of(uid).unwrap_or_else(|| format!("uid {uid}"));
                Some(ResolvedIdentity { username, uid })
            })
            .collect();

        if resolved.is_empty() {
            return Err(zbus::fdo::Error::Failed(
                "no usable unix-user identities in auth request".into(),
            ));
        }

        let (reply_tx, reply_rx) = oneshot::channel();
        let request = AuthRequest {
            action_id,
            message,
            icon_name,
            details,
            cookie,
            identities: resolved,
        };

        if self
            .sender
            .try_send(AgentEvent::Begin {
                request,
                reply: reply_tx,
            })
            .is_err()
        {
            return Err(zbus::fdo::Error::Failed(
                "polkit dialog dispatch channel closed".into(),
            ));
        }

        match reply_rx.await {
            Ok(AuthOutcome::Success) => Ok(()),
            Ok(AuthOutcome::Cancelled) => Err(zbus::fdo::Error::Failed(
                "authentication cancelled by user".into(),
            )),
            Ok(AuthOutcome::Error(msg)) => Err(zbus::fdo::Error::Failed(msg)),
            Err(_) => Err(zbus::fdo::Error::Failed(
                "polkit dialog dropped reply channel".into(),
            )),
        }
    }

    async fn cancel_authentication(&self, cookie: String) -> zbus::fdo::Result<()> {
        log::info!("polkit CancelAuthentication: cookie={cookie}");
        let _ = self.sender.try_send(AgentEvent::Cancel { cookie });
        Ok(())
    }
}

/// Spin up the zbus server, register the agent interface at
/// `/dev/swaypplet/PolkitAgent`, and call
/// `RegisterAuthenticationAgent` on the polkit Authority. Returns the
/// receiving half of the event channel, awaited on the GTK main thread.
///
/// The registration is the agent: a process whose agent task has ended
/// still looks alive to systemd while every `pkexec` falls back to a text
/// agent with no terminal and exits 127. So when the task ends, the process
/// ends too, non-zero, and the unit's `Restart=on-failure` starts a fresh
/// one that resolves the session again.
pub fn start() -> async_channel::Receiver<AgentEvent> {
    let (sender, rx) = async_channel::unbounded::<AgentEvent>();

    swaypplet_base_core::spawn::spawn_tokio("polkit-agent", async move {
        match run(sender).await {
            Err(e) => log::error!("polkit agent stopped: {e}; exiting so it is restarted"),
            Ok(()) => log::error!("polkit agent stopped watching; exiting so it is restarted"),
        }
        std::process::exit(1);
    });

    rx
}

const AGENT_OBJECT_PATH: &str = "/dev/swaypplet/PolkitAgent";
const POLKIT_BUS_NAME: &str = "org.freedesktop.PolicyKit1";

/// How long to keep retrying a refused registration before giving up.
const REGISTER_PATIENCE: std::time::Duration = std::time::Duration::from_secs(8);

async fn run(sender: async_channel::Sender<AgentEvent>) -> zbus::Result<()> {
    let conn = zbus::Connection::system().await?;
    let agent = Agent { sender };

    conn.object_server().at(AGENT_OBJECT_PATH, agent).await?;

    // Subscribe before the first registration, so a polkitd restart or a
    // new login while we are still starting up cannot slip through the gap
    // between registering and watching.
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    let mut owner_changes = dbus
        .receive_name_owner_changed_with_args(&[(0, POLKIT_BUS_NAME)])
        .await?;
    let logind = swaypplet_base_core::logind::ManagerProxy::new(&conn).await?;
    let mut sessions_new = logind.receive_session_new().await?;
    let mut sessions_removed = logind.receive_session_removed().await?;

    let mut registered = register_current(&conn, None).await?;

    loop {
        // Two things make a registration stale, and polkit announces
        // neither to the agent:
        //
        // - polkitd restarted (a `nixos-rebuild switch` that touches it) and
        //   dropped every agent: the fingerprint prompt still appears, but
        //   every authentication ends in "No session for cookie".
        // - the user logged in again (the greeter after the lock, a new
        //   compositor), so the display session polkitd routes this user's
        //   requests to is a new one with no agent: pkexec falls back to
        //   its text agent and fails without a terminal.
        let polkit_restarted = tokio::select! {
            change = owner_changes.next() => {
                let Some(signal) = change else { return Ok(()) };
                match signal.args() {
                    // No new owner means polkitd just went away; the
                    // re-registration belongs to the signal that announces
                    // its replacement.
                    Ok(args) if args.new_owner().is_none() => continue,
                    Ok(_) => true,
                    Err(e) => {
                        log::warn!("polkit agent: malformed NameOwnerChanged: {e}");
                        continue;
                    }
                }
            }
            new = sessions_new.next() => {
                if new.is_none() { return Ok(()) }
                false
            }
            gone = sessions_removed.next() => {
                if gone.is_none() { return Ok(()) }
                false
            }
        };

        if polkit_restarted {
            log::info!("polkit agent: {POLKIT_BUS_NAME} restarted, re-registering");
            registered = register_current(&conn, None).await?;
            continue;
        }

        // A session came or went: only a changed display session matters.
        // Between the old session's end and the next login (the greeter is
        // up) the user may have no display session at all; nothing can be
        // registered for then, and the login's SessionNew brings us back.
        match session::current_session_id(&conn).await {
            Ok(id) if id == registered => {}
            Ok(id) => {
                log::info!(
                    "polkit agent: display session moved {registered} -> {id}, re-registering"
                );
                registered = register_current(&conn, Some(&registered)).await?;
            }
            Err(e) => {
                log::info!("polkit agent: no display session right now ({e}); waiting for one");
            }
        }
    }
}

/// Register for the session polkitd sees this process in, resolving it
/// again on every attempt, and return that session's id. `previous`, the
/// session registered before, is released first.
///
/// Retried: after a re-exec (lib.rs, `reexec`) polkitd may not have noticed
/// the old image's connection close yet, and refuses a second agent for the
/// session until it does; during a login hand-off the display session can
/// still be moving. An error here ends the process (see [`start`]).
async fn register_current(conn: &zbus::Connection, previous: Option<&str>) -> zbus::Result<String> {
    if let Some(old) = previous {
        // Best effort: polkitd may refuse it now that the caller is no
        // longer in that session, and drops the entry with the session
        // anyway.
        if let Err(e) = unregister(conn, old).await {
            log::debug!("polkit agent: unregistering from session {old}: {e}");
        }
    }
    let deadline = tokio::time::Instant::now() + REGISTER_PATIENCE;
    let mut wait = std::time::Duration::from_millis(50);
    loop {
        let attempt = async {
            let id = session::current_session_id(conn).await?;
            register(conn, &id).await?;
            Ok::<_, zbus::Error>(id)
        };
        match attempt.await {
            Ok(id) => {
                log::info!("polkit agent registered for session {id} at {AGENT_OBJECT_PATH}");
                return Ok(id);
            }
            Err(e) if tokio::time::Instant::now() < deadline => {
                log::info!("polkit agent: registration refused ({e}); retrying in {wait:?}");
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(std::time::Duration::from_secs(1));
            }
            Err(e) => {
                log::error!("polkit RegisterAuthenticationAgent failed: {e}");
                return Err(e);
            }
        }
    }
}

fn authority(
    conn: &zbus::Connection,
) -> impl std::future::Future<Output = zbus::Result<zbus::Proxy<'static>>> + '_ {
    zbus::Proxy::new(
        conn,
        POLKIT_BUS_NAME,
        "/org/freedesktop/PolicyKit1/Authority",
        "org.freedesktop.PolicyKit1.Authority",
    )
}

async fn unregister(conn: &zbus::Connection, session_id: &str) -> zbus::Result<()> {
    let subject = (
        "unix-session".to_string(),
        session::subject_details(session_id)?,
    );
    authority(conn)
        .await?
        .call::<_, _, ()>(
            "UnregisterAuthenticationAgent",
            &(&subject, AGENT_OBJECT_PATH),
        )
        .await
}

/// Hand this agent to the polkit Authority as the one serving `session_id`.
async fn register(conn: &zbus::Connection, session_id: &str) -> zbus::Result<()> {
    let subject = (
        "unix-session".to_string(),
        session::subject_details(session_id)?,
    );
    let locale = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into());
    authority(conn)
        .await?
        .call::<_, _, ()>(
            "RegisterAuthenticationAgent",
            &(&subject, locale.as_str(), AGENT_OBJECT_PATH),
        )
        .await
}
