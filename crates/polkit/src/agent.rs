//! D-Bus implementation of `org.freedesktop.PolicyKit1.AuthenticationAgent`.
//!
//! Mirrors the threading model of `services/notifications/dbus.rs`: a dedicated
//! background thread runs a current-thread tokio runtime hosting the zbus
//! object server. RPC calls are forwarded to the GTK main thread over an
//! `async_channel`; the main thread fulfils each request and
//! signals completion through a `tokio::sync::oneshot::Sender` carried in
//! the event payload.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use posture_base_core::logind;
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
                    posture_base_core::user::name_of(uid).unwrap_or_else(|| format!("uid {uid}"));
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
/// `/dev/posture/PolkitAgent`, and call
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

    posture_base_core::spawn::spawn_tokio("polkit-agent", async move {
        match run(sender).await {
            Err(e) => log::error!("polkit agent stopped: {e}; exiting so it is restarted"),
            Ok(()) => log::error!("polkit agent stopped watching; exiting so it is restarted"),
        }
        std::process::exit(1);
    });

    rx
}

const AGENT_OBJECT_PATH: &str = "/dev/posture/PolkitAgent";
const POLKIT_BUS_NAME: &str = "org.freedesktop.PolicyKit1";

/// How long to keep retrying a refused registration before giving up.
const REGISTER_PATIENCE: Duration = Duration::from_secs(8);

/// How often to try again while another agent has the session's place.
const TAKEN_RETRY: Duration = Duration::from_secs(30);

/// Whether polkitd refused because the session has an agent already. It sends
/// one error for every refusal, so its text is all there is.
fn is_taken(e: &zbus::Error) -> bool {
    e.to_string().contains("agent already exists")
}

async fn run(sender: async_channel::Sender<AgentEvent>) -> zbus::Result<()> {
    let conn = zbus::Connection::system().await?;
    let agent = Agent { sender };

    conn.object_server().at(AGENT_OBJECT_PATH, agent).await?;

    // Subscribe before the first registration, so a polkitd restart or a
    // new login while we are still starting up cannot slip through the gap
    // between registering and watching.
    follow(SystemBus::subscribe(conn).await?).await
}

/// What can make a registration stale. polkit announces neither to the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// polkitd restarted (a `nixos-rebuild switch` that touches it) and
    /// dropped every agent: the fingerprint prompt still appears, but every
    /// authentication ends in "No session for cookie".
    PolkitRestarted,
    /// A session came or went. When the user logged in again (the greeter
    /// after the lock, a new compositor), the display session polkitd routes
    /// this user's requests to is a new one with no agent: pkexec falls back
    /// to its text agent and fails without a terminal.
    Sessions,
}

/// What [`follow`] needs from the outside: polkitd, logind and the clock.
/// [`SystemBus`] is the real one; the tests script their own.
trait Bus {
    /// The next change, or `None` once a watch has ended.
    async fn next_change(&mut self) -> Option<Change>;
    /// The session polkitd sees this process in, right now.
    async fn current_session(&mut self) -> zbus::Result<String>;
    async fn register(&mut self, session_id: &str) -> zbus::Result<()>;
    async fn unregister(&mut self, session_id: &str) -> zbus::Result<()>;
    fn now(&self) -> Instant;
    async fn sleep(&mut self, wait: Duration);
    /// Tell the user that another program asks for the password here.
    fn say_taken(&mut self);
}

struct SystemBus {
    conn: zbus::Connection,
    owner_changes: zbus::fdo::NameOwnerChangedStream<'static>,
    sessions_new: logind::SessionNewStream<'static>,
    sessions_removed: logind::SessionRemovedStream<'static>,
}

impl SystemBus {
    async fn subscribe(conn: zbus::Connection) -> zbus::Result<Self> {
        let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
        let owner_changes = dbus
            .receive_name_owner_changed_with_args(&[(0, POLKIT_BUS_NAME)])
            .await?;
        let manager = logind::ManagerProxy::new(&conn).await?;
        let sessions_new = manager.receive_session_new().await?;
        let sessions_removed = manager.receive_session_removed().await?;
        Ok(Self {
            conn,
            owner_changes,
            sessions_new,
            sessions_removed,
        })
    }
}

impl Bus for SystemBus {
    async fn next_change(&mut self) -> Option<Change> {
        loop {
            tokio::select! {
                change = self.owner_changes.next() => match change?.args() {
                    // No new owner means polkitd just went away; the
                    // re-registration belongs to the signal that announces
                    // its replacement.
                    Ok(args) if args.new_owner().is_none() => {}
                    Ok(_) => return Some(Change::PolkitRestarted),
                    Err(e) => log::warn!("polkit agent: malformed NameOwnerChanged: {e}"),
                },
                new = self.sessions_new.next() => return new.map(|_| Change::Sessions),
                gone = self.sessions_removed.next() => return gone.map(|_| Change::Sessions),
            }
        }
    }

    async fn current_session(&mut self) -> zbus::Result<String> {
        session::current_session_id(&self.conn).await
    }

    async fn register(&mut self, session_id: &str) -> zbus::Result<()> {
        register(&self.conn, session_id).await
    }

    async fn unregister(&mut self, session_id: &str) -> zbus::Result<()> {
        unregister(&self.conn, session_id).await
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    async fn sleep(&mut self, wait: Duration) {
        tokio::time::sleep(wait).await;
    }

    fn say_taken(&mut self) {
        let text = "Another password dialog (a polkit agent) runs in this session, so \
                    Posture's is off. Stop one of them. If it is the other one, Posture's \
                    takes over within half a minute.";
        log::error!("polkit agent: {text}");
        std::thread::spawn(move || {
            posture_base_core::warning::show(
                "posture-polkit-taken",
                "Two programs for the password dialog",
                text,
                Duration::from_secs(5),
            )
        });
    }
}

/// Register, then keep the registration on the user's display session.
/// Returns only when the agent can no longer serve: an error when a
/// registration failed for good, `Ok` when a watch ended. Either way
/// [`start`] ends the process.
async fn follow(mut bus: impl Bus) -> zbus::Result<()> {
    let mut registered = register_current(&mut bus, None).await?;

    while let Some(change) = bus.next_change().await {
        if change == Change::PolkitRestarted {
            log::info!("polkit agent: {POLKIT_BUS_NAME} restarted, re-registering");
            registered = register_current(&mut bus, None).await?;
            continue;
        }

        // A session came or went: only a changed display session matters.
        // Between the old session's end and the next login (the greeter is
        // up) the user may have no display session at all; nothing can be
        // registered for then, and the login's SessionNew brings us back.
        match bus.current_session().await {
            Ok(id) if id == registered => {}
            Ok(id) => {
                log::info!(
                    "polkit agent: display session moved {registered} -> {id}, re-registering"
                );
                registered = register_current(&mut bus, Some(&registered)).await?;
            }
            Err(e) => {
                log::info!("polkit agent: no display session right now ({e}); waiting for one");
            }
        }
    }
    Ok(())
}

/// Register for the session polkitd sees this process in, resolving it
/// again on every attempt, and return that session's id. `previous`, the
/// session registered before, is released first.
///
/// Retried: after a re-exec (lib.rs, `reexec`) polkitd may not have noticed
/// the old image's connection close yet, and refuses a second agent for the
/// session until it does; during a login hand-off the display session can
/// still be moving. An error here ends the process (see [`start`]), except
/// that a session with another agent is no failure to restart for: say it
/// once and wait for the place.
async fn register_current(bus: &mut impl Bus, previous: Option<&str>) -> zbus::Result<String> {
    if let Some(old) = previous {
        // Best effort: polkitd may refuse it now that the caller is no
        // longer in that session, and drops the entry with the session
        // anyway.
        if let Err(e) = bus.unregister(old).await {
            log::debug!("polkit agent: unregistering from session {old}: {e}");
        }
    }
    let deadline = bus.now() + REGISTER_PATIENCE;
    let mut wait = Duration::from_millis(50);
    let mut said = false;
    loop {
        let attempt = match bus.current_session().await {
            Ok(id) => bus.register(&id).await.map(|()| id),
            Err(e) => Err(e),
        };
        match attempt {
            Ok(id) => {
                log::info!("polkit agent registered for session {id} at {AGENT_OBJECT_PATH}");
                return Ok(id);
            }
            Err(e) if bus.now() < deadline => {
                log::info!("polkit agent: registration refused ({e}); retrying in {wait:?}");
                bus.sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(1));
            }
            Err(e) if is_taken(&e) => {
                if !std::mem::replace(&mut said, true) {
                    bus.say_taken();
                }
                bus.sleep(TAKEN_RETRY).await;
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::*;

    /// What the agent did to polkitd, in order.
    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        Register(String),
        Unregister(String),
    }

    fn reg(id: &str) -> Call {
        Call::Register(id.into())
    }

    fn unreg(id: &str) -> Call {
        Call::Unregister(id.into())
    }

    /// The world after an event: what woke the agent, and the display
    /// session logind reports from then on (`None`: the greeter is up).
    type Step = (Change, Option<&'static str>);

    /// polkitd and logind as the agent sees them. polkitd accepts only the
    /// display session, as the real one does, unless told to refuse. The
    /// clock moves only when the agent sleeps.
    struct Fake {
        display: Option<&'static str>,
        steps: VecDeque<Step>,
        /// Registrations refused before polkitd starts accepting.
        refuse: usize,
        /// Display sessions to move to, one per sleep.
        moves_while_waiting: VecDeque<&'static str>,
        refuse_unregister: bool,
        /// What a refusal says.
        why: &'static str,
        said: Rc<RefCell<usize>>,
        clock: Instant,
        calls: Rc<RefCell<Vec<Call>>>,
        slept: Rc<RefCell<Vec<Duration>>>,
    }

    impl Fake {
        fn new(display: Option<&'static str>, steps: &[Step]) -> Self {
            Self {
                display,
                steps: steps.iter().copied().collect(),
                refuse: 0,
                moves_while_waiting: VecDeque::new(),
                refuse_unregister: false,
                why: "refused",
                said: Rc::default(),
                clock: Instant::now(),
                calls: Rc::default(),
                slept: Rc::default(),
            }
        }

        /// Run the agent until it gives up or the steps run out.
        fn run(self) -> (zbus::Result<()>, Vec<Call>, Vec<Duration>) {
            let (calls, slept) = (self.calls.clone(), self.slept.clone());
            let result = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a runtime")
                .block_on(follow(self));
            (result, calls.take(), slept.take())
        }
    }

    fn refused(why: &str) -> zbus::Error {
        zbus::Error::Failure(why.into())
    }

    impl Bus for Fake {
        async fn next_change(&mut self) -> Option<Change> {
            let (change, display) = self.steps.pop_front()?;
            self.display = display;
            Some(change)
        }

        async fn current_session(&mut self) -> zbus::Result<String> {
            self.display
                .map(str::to_string)
                .ok_or_else(|| refused("no display session"))
        }

        async fn register(&mut self, session_id: &str) -> zbus::Result<()> {
            self.calls.borrow_mut().push(reg(session_id));
            if self.refuse > 0 {
                self.refuse -= 1;
                return Err(refused(self.why));
            }
            if self.display != Some(session_id) {
                return Err(refused("Passed session and the caller's differ"));
            }
            Ok(())
        }

        async fn unregister(&mut self, session_id: &str) -> zbus::Result<()> {
            self.calls.borrow_mut().push(unreg(session_id));
            if self.refuse_unregister {
                return Err(refused("not in that session"));
            }
            Ok(())
        }

        fn now(&self) -> Instant {
            self.clock
        }

        async fn sleep(&mut self, wait: Duration) {
            self.clock += wait;
            self.slept.borrow_mut().push(wait);
            if let Some(id) = self.moves_while_waiting.pop_front() {
                self.display = Some(id);
            }
        }

        fn say_taken(&mut self) {
            *self.said.borrow_mut() += 1;
        }
    }

    #[test]
    fn registers_for_the_display_session_and_ends_with_the_watch() {
        let (result, calls, slept) = Fake::new(Some("26"), &[]).run();
        assert!(result.is_ok());
        assert_eq!(calls, [reg("26")]);
        assert!(slept.is_empty());
    }

    #[test]
    fn a_new_login_moves_the_registration() {
        let (result, calls, _) = Fake::new(Some("26"), &[(Change::Sessions, Some("32"))]).run();
        assert!(result.is_ok());
        assert_eq!(calls, [reg("26"), unreg("26"), reg("32")]);
    }

    #[test]
    fn a_refused_unregister_does_not_stop_the_move() {
        let mut bus = Fake::new(Some("26"), &[(Change::Sessions, Some("32"))]);
        bus.refuse_unregister = true;
        let (result, calls, _) = bus.run();
        assert!(result.is_ok());
        assert_eq!(calls, [reg("26"), unreg("26"), reg("32")]);
    }

    #[test]
    fn another_session_coming_or_going_changes_nothing() {
        let steps = [(Change::Sessions, Some("26")); 3];
        let (result, calls, _) = Fake::new(Some("26"), &steps).run();
        assert!(result.is_ok());
        assert_eq!(calls, [reg("26")]);
    }

    /// A logout is not a failure: the agent waits out the greeter without
    /// retrying, and serves the login that follows.
    #[test]
    fn waits_for_the_next_login_while_there_is_no_display_session() {
        let steps = [(Change::Sessions, None), (Change::Sessions, Some("32"))];
        let (result, calls, slept) = Fake::new(Some("26"), &steps).run();
        assert!(result.is_ok());
        assert_eq!(calls, [reg("26"), unreg("26"), reg("32")]);
        assert!(slept.is_empty());
    }

    #[test]
    fn a_polkitd_restart_registers_the_same_session_again() {
        let steps = [(Change::PolkitRestarted, Some("26"))];
        let (result, calls, _) = Fake::new(Some("26"), &steps).run();
        assert!(result.is_ok());
        assert_eq!(calls, [reg("26"), reg("26")]);
    }

    /// The session is resolved on each attempt, so one that moves during a
    /// login hand-off is picked up by the next retry.
    #[test]
    fn a_retry_resolves_the_session_again() {
        let mut bus = Fake::new(Some("26"), &[]);
        bus.refuse = 1;
        bus.moves_while_waiting = VecDeque::from(["32"]);
        let (result, calls, slept) = bus.run();
        assert!(result.is_ok());
        assert_eq!(calls, [reg("26"), reg("32")]);
        assert_eq!(slept, [Duration::from_millis(50)]);
    }

    /// The error is what makes `start` exit non-zero, so that systemd
    /// restarts the agent rather than keeping one that serves nobody.
    #[test]
    fn gives_up_with_an_error_when_registration_keeps_failing() {
        let mut bus = Fake::new(Some("26"), &[]);
        bus.refuse = usize::MAX;
        let (result, calls, slept) = bus.run();
        assert!(result.is_err());
        assert_eq!(calls.len(), slept.len() + 1);
        let waited: Duration = slept.iter().sum();
        assert!(waited >= REGISTER_PATIENCE, "gave up after {waited:?}");
        assert!(waited < REGISTER_PATIENCE + Duration::from_secs(1));
    }

    /// Another agent has the session: that is said once, and the place is
    /// taken when it comes free.
    #[test]
    fn waits_for_the_place_of_another_agent() {
        let mut bus = Fake::new(Some("26"), &[]);
        bus.why = "An authentication agent already exists for the given subject";
        bus.refuse = 20;
        let said = bus.said.clone();
        let (result, calls, slept) = bus.run();
        assert!(result.is_ok());
        assert_eq!(calls.len(), 21);
        assert_eq!(*said.borrow(), 1);
        assert_eq!(slept.last(), Some(&TAKEN_RETRY));
    }

    #[test]
    fn gives_up_with_an_error_when_no_session_ever_resolves() {
        let (result, calls, slept) = Fake::new(None, &[]).run();
        assert!(result.is_err());
        assert!(calls.is_empty());
        assert!(slept.iter().sum::<Duration>() >= REGISTER_PATIENCE);
    }
}
