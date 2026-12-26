use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use zbus::zvariant::Value;
use zbus::{interface, object_server::SignalEmitter};

use super::store::{self, NotificationStore};
use super::{CloseReason, ImageData, ImageSource, Notification, Urgency};

// ── Events sent from the D-Bus thread to the GTK main thread ─────────────

enum DbusEvent {
    /// The reply channel is a `tokio::sync::oneshot` so the D-Bus side can
    /// *await* the assigned ID instead of blocking its thread on it. See
    /// `notify()` for why blocking here wedges the whole session bus.
    /// Boxed: the notification carries inline image bytes, and an enum
    /// sized for its largest variant would make every `Close` that big too.
    Notify(Box<Notification>, tokio::sync::oneshot::Sender<u32>),
    Close(u32),
}

/// Outgoing signal requested by the GTK thread, forwarded to the D-Bus thread.
/// Uses a `tokio::sync::mpsc` channel because `UnboundedSender::send` is a
/// plain sync call, so the GTK thread can use it without touching the runtime.
enum SignalEvent {
    Closed(u32, u32),
    ActionInvoked(u32, String),
    ActivationToken(u32, String),
    Replied(u32, String),
}

/// The name on the session bus that whoever shows notifications owns.
const NAME: &str = "org.freedesktop.Notifications";

/// Another program shows the notifications: name it, in the log and in a
/// notification that it shows.
async fn say_taken(conn: &zbus::Connection) {
    let who = owner(conn).await.unwrap_or("Another program".into());
    let text = format!(
        "{who} shows the notifications here, so Posture does not: no groups, no quiet hours. \
         To change that, stop {who} and run: systemctl --user restart posture"
    );
    log::error!("notifications: {text}");
    let shown = tokio::task::spawn_blocking(move || {
        posture_base_core::warning::show(
            "posture-notifications-taken",
            "Two programs for notifications",
            &text,
            std::time::Duration::from_secs(5),
        )
    });
    let _ = shown.await;
}

/// The name of the process that owns [`NAME`].
async fn owner(conn: &zbus::Connection) -> Option<String> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    let pid = dbus
        .get_connection_unix_process_id(NAME.try_into().ok()?)
        .await
        .ok()?;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    // A Nix wrapper's program is called `.mako-wrapped`.
    let name = comm.trim().trim_start_matches('.');
    Some(name.split("-wrap").next().unwrap_or(name).to_string())
}

// ── Hint parsing ─────────────────────────────────────────────────────────

/// A string hint. Senders are inconsistent about whether a "string" arrives
/// as one or wrapped in a variant, so both are unwrapped.
fn hint_str(hints: &HashMap<String, Value<'_>>, key: &str) -> Option<String> {
    match unwrap_variant(hints.get(key)?) {
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    }
}

fn hint_bool(hints: &HashMap<String, Value<'_>>, key: &str) -> Option<bool> {
    match unwrap_variant(hints.get(key)?) {
        Value::Bool(b) => Some(*b),
        Value::U8(u) => Some(*u != 0),
        Value::I32(i) => Some(*i != 0),
        _ => None,
    }
}

/// One level of `Value::Value` indirection. `notify-send` and GLib both send
/// hints boxed this way; reading them raw is why several hints looked absent.
fn unwrap_variant<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
    match v {
        Value::Value(inner) => inner,
        other => other,
    }
}

/// A path or a themed icon name, told apart the way the spec does.
fn image_from_str(s: String) -> ImageSource {
    if let Some(rest) = s.strip_prefix("file://") {
        return ImageSource::Path(percent_decode(rest).into());
    }
    if s.starts_with('/') {
        return ImageSource::Path(s.into());
    }
    ImageSource::Named(s)
}

/// Minimal percent-decoding for `file://` URIs. Only the escapes a file name
/// actually produces; anything malformed is left as written rather than
/// guessed at.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The spec's `(iiibiiay)` image struct. Rejected rather than trusted when
/// the declared geometry does not match the byte count: the renderer hands
/// this straight to a pixbuf, which reads `rowstride * height` bytes and does
/// not check.
fn hint_image_data(hints: &HashMap<String, Value<'_>>, key: &str) -> Option<ImageSource> {
    let Value::Structure(st) = unwrap_variant(hints.get(key)?) else {
        return None;
    };
    let f = st.fields();
    if f.len() < 7 {
        return None;
    }
    let int = |v: &Value| match v {
        Value::I32(i) => Some(*i),
        Value::U32(u) => Some(*u as i32),
        _ => None,
    };
    let width = int(&f[0])?;
    let height = int(&f[1])?;
    let rowstride = int(&f[2])?;
    let has_alpha = matches!(&f[3], Value::Bool(b) if *b);
    let bits_per_sample = int(&f[4])?;
    let channels = int(&f[5])?;
    let Value::Array(arr) = &f[6] else {
        return None;
    };
    let data: Vec<u8> = arr
        .iter()
        .filter_map(|v| match v {
            Value::U8(b) => Some(*b),
            _ => None,
        })
        .collect();

    if width <= 0 || height <= 0 || rowstride <= 0 || bits_per_sample != 8 {
        return None;
    }
    if !(1..=4).contains(&channels) {
        return None;
    }
    // The last row need not be padded to rowstride, which is why this is a
    // lower bound rather than an equality.
    let needed = (rowstride as i64) * (height as i64 - 1) + (width as i64) * (channels as i64);
    if (data.len() as i64) < needed {
        return None;
    }

    Some(ImageSource::Data(ImageData {
        width,
        height,
        rowstride,
        has_alpha,
        bits_per_sample,
        data,
    }))
}

/// Whether the sender is a web browser relaying a page's notification.
///
/// The Web Notifications API has no urgency, only `requireInteraction`
/// ("keep this until the user acts"). Chromium on Linux sends that as
/// `urgency=2`, so Teams, Slack and Gmail in a browser arrive Critical for
/// every chat message. A browser's Critical is never a real alarm.
fn is_browser(app_name: &str, desktop_entry: Option<&str>) -> bool {
    const BROWSERS: &[&str] = &[
        "google-chrome",
        "chrome",
        "chromium",
        "brave",
        "microsoft-edge",
        "vivaldi",
        "opera",
        "firefox",
        "librewolf",
        "zen",
    ];
    let norm = |s: &str| s.trim().to_ascii_lowercase().replace(' ', "-");
    let app = norm(app_name);
    let entry = desktop_entry.map(norm).unwrap_or_default();
    BROWSERS.iter().any(|b| {
        app == *b
            || app.starts_with(&format!("{b}-"))
            || entry == *b
            || entry.starts_with(&format!("{b}-"))
            || entry.ends_with(&format!(".{b}"))
    })
}

// ── D-Bus interface struct (must be Send + Sync) ─────────────────────────

/// One `Notify` call as a [`Notification`], before the store gives it an id.
#[allow(clippy::too_many_arguments)]
fn notification_from(
    app_name: &str,
    replaces_id: u32,
    app_icon: &str,
    summary: &str,
    body: &str,
    actions: &[String],
    hints: &HashMap<String, Value<'_>>,
    expire_timeout: i32,
) -> Notification {
    let urgency = hints
        .get("urgency")
        .and_then(|v| match v {
            Value::U8(u) => Some(*u),
            _ => None,
        })
        .map(Urgency::from)
        .unwrap_or(Urgency::Normal);

    let transient = hints
        .get("transient")
        .and_then(|v| match v {
            Value::Bool(b) => Some(*b),
            Value::U8(u) => Some(*u != 0),
            Value::I32(i) => Some(*i != 0),
            _ => None,
        })
        .unwrap_or(false);

    let progress = hints.get("value").and_then(|v| match v {
        Value::I32(i) => Some(*i as u32),
        Value::U32(u) => Some(*u),
        _ => None,
    });

    // Claude stop-notification attribution: the user's
    // hook sends `--hint=int:claude-pid:<PID>`; notify-send ints are I32.
    let claude_pid = hints.get("claude-pid").and_then(|v| match v {
        Value::I32(i) => Some(*i),
        _ => None,
    });

    let category = hint_str(hints, "category");
    let desktop_entry = hint_str(hints, "desktop-entry");

    // A browser's Critical only means `requireInteraction` (see
    // `is_browser`): keep the "stay until dismissed" part, drop the
    // URGENT chip, the red glass and the Do Not Disturb breakthrough.
    let mut urgency = urgency;
    let mut expire_timeout = expire_timeout;
    if urgency == Urgency::Critical && is_browser(app_name, desktop_entry.as_deref()) {
        urgency = Urgency::Normal;
        if expire_timeout < 0 {
            expire_timeout = 0;
        }
    }
    // Both spellings are in the wild: the spec says the first, GLib and
    // several toolkits send the second.
    let sync_tag = hint_str(hints, "x-canonical-private-synchronous")
        .or_else(|| hint_str(hints, "x-dunst-stack-tag"));
    let resident = hint_bool(hints, "resident").unwrap_or(false);
    let action_icons = hint_bool(hints, "action-icons").unwrap_or(false);

    // Spec precedence for the picture: image-data outranks image-path,
    // and `icon_data` is the 1.1 spelling kept for older senders.
    let image = hint_image_data(hints, "image-data")
        .or_else(|| hint_image_data(hints, "image_data"))
        .or_else(|| hint_str(hints, "image-path").map(image_from_str))
        .or_else(|| hint_str(hints, "image_path").map(image_from_str))
        .or_else(|| hint_image_data(hints, "icon_data"));

    // The app's own identity, which is a different question from what the
    // notification is about. Falls back to the desktop entry, since a
    // sender that names one is telling us where to find its icon.
    let icon = (!app_icon.is_empty())
        .then(|| image_from_str(app_icon.to_string()))
        .or_else(|| desktop_entry.clone().map(ImageSource::Named));

    // Paired action strings: [id, label, id, label, ...]; a trailing id
    // without its label is dropped.
    let actions = actions
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[id, label]| (id.clone(), label.clone()))
        .collect();

    Notification {
        id: 0, // assigned by store on main thread
        app_name: app_name.to_string(),
        summary: summary.to_string(),
        body: body.to_string(),
        urgency,
        actions,
        expire_timeout,
        timestamp: std::time::SystemTime::now(),
        transient,
        progress,
        replaces_id,
        claude_pid,
        // Resolved by the store at add time (set_task_resolver).
        task: None,
        suppressed: false,
        held: false,
        icon,
        image,
        category,
        desktop_entry,
        sync_tag,
        resident,
        action_icons,
    }
}

/// D-Bus interface implementing `org.freedesktop.Notifications` (spec v1.2).
pub struct NotificationServer {
    /// To the GTK main thread. `async_channel`'s sender is `Sync`, which the
    /// interface needs, so no lock wraps it.
    events: async_channel::Sender<DbusEvent>,
}

#[interface(name = "org.freedesktop.Notifications")]
impl NotificationServer {
    async fn get_capabilities(&self) -> Vec<String> {
        // Senders branch on this list, so anything not named here is a
        // feature they will deliberately downgrade before we ever see it.
        vec![
            "body".into(),
            "body-markup".into(),
            "body-images".into(),
            "body-hyperlinks".into(),
            "icon-static".into(),
            "actions".into(),
            "action-icons".into(),
            // KDE's convention, and the one Element and Telegram speak: the
            // sender offers an `inline-reply` action whose label is the
            // placeholder, and gets the text back on `NotificationReplied`.
            "inline-reply".into(),
            "persistence".into(),
            // Non-standard, but the tag every OSD-style sender already uses
            // to replace its own notification in place.
            "x-canonical-private-synchronous".into(),
        ]
    }

    #[zbus(out_args("name", "vendor", "version", "spec_version"))]
    async fn get_server_information(&self) -> zbus::fdo::Result<(String, String, String, String)> {
        Ok((
            "posture".into(),
            "posture".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: Vec<String>,
        hints: HashMap<String, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::fdo::Result<u32> {
        let notif = notification_from(
            app_name,
            replaces_id,
            app_icon,
            summary,
            body,
            &actions,
            &hints,
            expire_timeout,
        );

        // Send to main thread and wait for the assigned ID. `try_send` on an
        // unbounded channel never blocks; it fails only once the GTK side is
        // gone, which the reply channel below reports.
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        let _ = self
            .events
            .try_send(DbusEvent::Notify(Box::new(notif), reply_tx));

        // Await — never block. This runs on the object-server dispatch task,
        // which shares its single-threaded runtime with zbus's socket reader.
        // A blocking wait here stops that reader, and because zbus applies
        // backpressure (`broadcast_direct` into a 64-message queue) the
        // connection then stops draining its socket entirely. dbus-broker
        // charges the resulting backlog to the *user's* byte quota, so one
        // stalled reader here starves every peer on the session bus —
        // xdg-desktop-portal included, which is what made GTK apps (our own
        // lock screen among them) block 25 s on the settings portal.
        match tokio::time::timeout(std::time::Duration::from_secs(5), reply_rx).await {
            Ok(Ok(id)) => Ok(id),
            Ok(Err(_)) => Err(zbus::fdo::Error::Failed(
                "Notification store went away".to_string(),
            )),
            Err(_) => Err(zbus::fdo::Error::Failed(
                "Timed out waiting for notification store".to_string(),
            )),
        }
    }

    async fn close_notification(&self, id: u32) -> zbus::fdo::Result<()> {
        let _ = self.events.try_send(DbusEvent::Close(id));
        Ok(())
    }

    #[zbus(signal)]
    async fn notification_closed(
        emitter: &SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;

    /// An xdg-activation token for the sender of the action about to be
    /// invoked, so it may raise the window the notification is about
    /// (Desktop Notifications spec 1.2). Sent just before `ActionInvoked`.
    #[zbus(signal)]
    async fn activation_token(
        emitter: &SignalEmitter<'_>,
        id: u32,
        activation_token: &str,
    ) -> zbus::Result<()>;

    /// Text the user typed into a card offering `inline-reply`.
    #[zbus(signal)]
    async fn notification_replied(
        emitter: &SignalEmitter<'_>,
        id: u32,
        text: &str,
    ) -> zbus::Result<()>;
}

/// Start the D-Bus notification server.
///
/// The zbus server runs on a background thread (tokio). Events are forwarded
/// to the GTK main thread via a channel, where the `NotificationStore` is
/// updated (keeping it safely `Rc<RefCell<>>`).
pub fn start_server(store: Rc<RefCell<NotificationStore>>) {
    let (tx, rx) = async_channel::unbounded::<DbusEvent>();
    let (signal_tx, mut signal_rx) = tokio::sync::mpsc::unbounded_channel::<SignalEvent>();

    let server = NotificationServer { events: tx };

    posture_base_core::spawn::spawn_tokio("notify-dbus", async move {
        // Headroom over zbus's 64-message default: this connection is the
        // session bus's notification daemon, so it sees bursts (a batch of
        // notify calls, name churn) that a busy GTK main thread can briefly
        // fail to keep pace with. A full queue does not merely slow us down
        // — it halts the socket reader, with the session-wide consequences
        // described in `notify()`. Deep queue + non-blocking `notify()` is
        // belt and braces; neither alone is worth relying on.
        let session = match zbus::connection::Builder::session() {
            Ok(b) => b.max_queued(1024).build().await,
            Err(e) => Err(e),
        };
        match session {
            Ok(conn) => {
                if let Err(e) = conn
                    .object_server()
                    .at("/org/freedesktop/Notifications", server)
                    .await
                {
                    log::error!("Failed to register notification interface: {e}");
                    return;
                }

                match conn.request_name(NAME).await {
                    Ok(_) => {
                        log::info!("Notification D-Bus server started");

                        let iface_ref = match conn
                            .object_server()
                            .interface::<_, NotificationServer>("/org/freedesktop/Notifications")
                            .await
                        {
                            Ok(r) => r,
                            Err(e) => {
                                log::error!("Failed to look up notification interface: {e}");
                                return;
                            }
                        };

                        // Emit signals the GTK thread asks for, for as long as it's alive.
                        while let Some(event) = signal_rx.recv().await {
                            let ctxt = iface_ref.signal_emitter();
                            let result = match event {
                                SignalEvent::Closed(id, reason) => {
                                    NotificationServer::notification_closed(ctxt, id, reason).await
                                }
                                SignalEvent::ActionInvoked(id, key) => {
                                    NotificationServer::action_invoked(ctxt, id, &key).await
                                }
                                SignalEvent::ActivationToken(id, token) => {
                                    NotificationServer::activation_token(ctxt, id, &token).await
                                }
                                SignalEvent::Replied(id, text) => {
                                    NotificationServer::notification_replied(ctxt, id, &text).await
                                }
                            };
                            if let Err(e) = result {
                                log::warn!("Failed to emit notification signal: {e}");
                            }
                        }
                    }
                    Err(zbus::Error::NameTaken) => say_taken(&conn).await,
                    Err(e) => {
                        log::error!("Failed to acquire {NAME}: {e}");
                    }
                }
            }
            Err(e) => {
                log::error!("Failed to connect to session bus: {e}");
            }
        }
    });

    // Forward store close/action events to the D-Bus thread as outgoing signals.
    {
        let tx = signal_tx.clone();
        store
            .borrow_mut()
            .connect_close(move |id, reason| {
                let _ = tx.send(SignalEvent::Closed(id, reason as u32));
            })
            .forever();
    }
    {
        let tx = signal_tx.clone();
        store
            .borrow_mut()
            .connect_action(move |id, key| {
                let _ = tx.send(SignalEvent::ActionInvoked(id, key.to_string()));
            })
            .forever();
    }
    {
        // The same channel as the action, and fired before it, so the
        // token reaches the bus first.
        let tx = signal_tx.clone();
        store
            .borrow_mut()
            .connect_activation_token(move |id, token| {
                let _ = tx.send(SignalEvent::ActivationToken(id, token.to_string()));
            })
            .forever();
    }
    {
        store
            .borrow_mut()
            .connect_reply(move |id, text| {
                let _ = signal_tx.send(SignalEvent::Replied(id, text.to_string()));
            })
            .forever();
    }

    // Apply each call on the GTK main thread as it arrives.
    glib::spawn_future_local(async move {
        while let Ok(event) = rx.recv().await {
            match event {
                DbusEvent::Notify(notif, reply_tx) => {
                    let id = store::store_add(&store, *notif);
                    let _ = reply_tx.send(id);
                }
                DbusEvent::Close(id) => {
                    store::store_close(&store, id, CloseReason::CloseCall);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_uri_becomes_a_path_and_a_bare_name_stays_a_name() {
        assert!(matches!(
            image_from_str("/tmp/shot.png".into()),
            ImageSource::Path(p) if p == std::path::Path::new("/tmp/shot.png")
        ));
        assert!(matches!(
            image_from_str("file:///tmp/a%20b.png".into()),
            ImageSource::Path(p) if p == std::path::Path::new("/tmp/a b.png")
        ));
        assert!(matches!(
            image_from_str("dialog-information".into()),
            ImageSource::Named(n) if n == "dialog-information"
        ));
    }

    fn parse<const N: usize>(
        app_icon: &str,
        actions: &[&str],
        hints: [(&str, Value<'static>); N],
    ) -> Notification {
        let actions: Vec<String> = actions.iter().map(|a| a.to_string()).collect();
        let hints: HashMap<String, Value> =
            hints.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        notification_from("app", 0, app_icon, "summary", "body", &actions, &hints, -1)
    }

    /// A 1×1 RGBA picture of `byte`, in the spec's `(iiibiiay)` struct.
    fn pixel(byte: u8) -> Value<'static> {
        Value::from((1i32, 1i32, 4i32, true, 8i32, 4i32, vec![byte; 4]))
    }

    fn data_byte(image: &Option<ImageSource>) -> Option<u8> {
        match image {
            Some(ImageSource::Data(d)) => d.data.first().copied(),
            _ => None,
        }
    }

    #[test]
    fn image_data_outranks_a_path_and_icon_data_comes_last() {
        let n = parse(
            "",
            &[],
            [
                ("icon_data", pixel(3)),
                ("image-path", Value::from("/tmp/a.png")),
                ("image_data", pixel(2)),
            ],
        );
        assert_eq!(data_byte(&n.image), Some(2));
        // The hyphenated spelling beats the underscored one.
        let n = parse(
            "",
            &[],
            [("image_data", pixel(2)), ("image-data", pixel(1))],
        );
        assert_eq!(data_byte(&n.image), Some(1));
        let n = parse(
            "",
            &[],
            [
                ("icon_data", pixel(3)),
                ("image_path", Value::from("x-icon")),
            ],
        );
        assert!(matches!(n.image, Some(ImageSource::Named(ref s)) if s == "x-icon"));
        let n = parse("", &[], [("icon_data", pixel(3))]);
        assert_eq!(data_byte(&n.image), Some(3));
        // A picture whose bytes do not cover its geometry is not trusted.
        let short = Value::from((2i32, 2i32, 8i32, true, 8i32, 4i32, vec![0u8; 4]));
        assert!(parse("", &[], [("image-data", short)]).image.is_none());
    }

    #[test]
    fn transient_is_read_in_each_spelling_senders_use() {
        assert!(parse("", &[], [("transient", Value::Bool(true))]).transient);
        assert!(parse("", &[], [("transient", Value::U8(1))]).transient);
        assert!(parse("", &[], [("transient", Value::I32(1))]).transient);
        assert!(!parse("", &[], [("transient", Value::I32(0))]).transient);
        assert!(!parse("", &[], []).transient);
    }

    #[test]
    fn actions_pair_up_and_a_trailing_id_is_dropped() {
        let n = parse("", &["default", "Open", "reply", "Reply", "orphan"], []);
        assert_eq!(
            n.actions,
            [
                ("default".to_string(), "Open".to_string()),
                ("reply".to_string(), "Reply".to_string())
            ]
        );
    }

    #[test]
    fn the_icon_falls_back_to_the_desktop_entry_and_hints_are_unboxed() {
        let n = parse(
            "",
            &[],
            [
                ("desktop-entry", Value::from("foot")),
                ("urgency", Value::U8(2)),
                (
                    "x-dunst-stack-tag",
                    Value::Value(Box::new(Value::from("volume"))),
                ),
            ],
        );
        assert!(matches!(n.icon, Some(ImageSource::Named(ref s)) if s == "foot"));
        assert_eq!(n.urgency, Urgency::Critical);
        assert_eq!(n.sync_tag.as_deref(), Some("volume"));
        let n = parse("/usr/share/icons/a.png", &[], []);
        assert!(matches!(n.icon, Some(ImageSource::Path(_))));
    }

    #[test]
    fn a_browser_s_critical_stays_on_screen_but_is_not_urgent() {
        let hints: HashMap<String, Value> = [
            ("desktop-entry".to_string(), Value::from("google-chrome")),
            ("urgency".to_string(), Value::U8(2)),
        ]
        .into_iter()
        .collect();
        let n = notification_from("Google Chrome", 0, "", "s", "b", &[], &hints, -1);
        assert_eq!(n.urgency, Urgency::Normal);
        assert_eq!(n.expire_timeout, 0);

        // An explicit timeout from the browser is kept as it is.
        let n = notification_from("Chromium", 0, "", "s", "b", &[], &hints, 5000);
        assert_eq!(n.urgency, Urgency::Normal);
        assert_eq!(n.expire_timeout, 5000);

        // Anyone else's Critical is still Critical.
        let hints: HashMap<String, Value> = [("urgency".to_string(), Value::U8(2))]
            .into_iter()
            .collect();
        let n = notification_from("Battery", 0, "", "s", "b", &[], &hints, -1);
        assert_eq!(n.urgency, Urgency::Critical);
    }

    #[test]
    fn browsers_are_known_by_name_or_desktop_entry() {
        assert!(is_browser("Google Chrome", None));
        assert!(is_browser("Chromium", None));
        assert!(is_browser("", Some("org.mozilla.firefox")));
        assert!(is_browser("", Some("chromium-browser")));
        assert!(is_browser("Brave Browser", None));
        assert!(!is_browser("Teams for Linux", Some("teams-for-linux")));
        assert!(!is_browser("notify-send", None));
    }

    #[test]
    fn percent_decoding_leaves_malformed_escapes_alone() {
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("a%20b"), "a b");
        // Not an escape, so not decoded — guessing here would corrupt a
        // filename that legitimately contains a percent sign.
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
