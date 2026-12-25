//! `posture lock` — ext-session-lock-v1 screen locker.
//!
//! Standalone process: plain `gtk4::init()` + a GLib main loop. Deliberately
//! no GApplication and no session D-Bus in the lock path, so locking works
//! even with a sick session bus. The compositor arbitrates concurrent lockers
//! at the protocol level (second locker gets `::failed`).
//!
//! Exit codes (the idle supervisor branches on these; both ends read them
//! from `posture_base_core::lock_proto`):
//!   0 — clean unlock: successful auth, or the compositor ended the lock
//!   2 — lock unavailable: protocol unsupported, or another client holds it
//!   3 — refused: the PAM service `posture-lock` is missing, so no password
//!       could unlock. Said on stderr and in a notification.
//!       `posture lock --check` answers 0 or 3 without locking anything.
//!   1 — anything else (crash-ish). While locked, a dead client keeps the
//!       session locked (compositor renders a fallback); the supervisor
//!       relaunches us.
//!
//! Auth: PAM password (worker thread, service `posture-lock`) concurrent
//! with fprintd fingerprint (`fprint.rs`) and, when the Idle & Lock tab
//! allows it, faced face verification (`face.rs`). logind's Unlock for this
//! session (`follow_unlock`, sent by `switch-user --resume` after the
//! greeter authenticated) ends the lock too. Unlock only ever follows one of
//! those four, and the first one wins (`auth::UnlockGate`).
//!
//! What this process draws is a transparent surface: the clock's plate and
//! the card, both glass. The wallpaper under it and the glass behind the card
//! are the compositor's, drawn into the lock's own scene tree from the
//! `layer_effects "session-lock"` block (sway.nix, patches/swayfx-liquid-
//! glass.patch). The locker used to carry both — a wallpaper decode and a GL
//! refraction pass per output — and the frame where its GL context was not up
//! yet was visible as a card without glass. A client cannot fix that: its
//! first frame has to be presented before its context exists. Do not bring
//! either back here.

pub(crate) mod auth;
pub(crate) mod face;
pub(crate) mod fade;
pub(crate) mod fprint;

use std::cell::RefCell;
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;

use posture_auth_card::SurfaceSet;
use posture_base_core::lock_pam;
use posture_base_core::lock_proto::{
    self, EXIT_ERROR, EXIT_NO_PAM, EXIT_UNAVAILABLE, EXIT_UNLOCKED, LockCmd, UNKNOWN_REASON,
};
use posture_base_core::spawn::spawn_work;
use posture_fp::EngineEvent;
use posture_ui::auth_field::Tone;

/// How long a matched face stays on screen before the session unlocks.
///
/// The length of the animation rather than picked: the verdict (the ring's
/// punch, the smile and the pill's glow, `.ui-face-ring.ok` in
/// components/face.css) is one `--motion-enter`, the same token, so holding
/// for it is the whole gesture as far as the eye is concerned. The face
/// channel is already polled every 200 ms, so this is under two ticks and is
/// not what governs how fast an unlock feels.
fn face_settle() -> Duration {
    posture_ui::anim::span(posture_tokens::motion::ENTER)
}

/// Startup timing, in milliseconds since `run()` was entered.
///
/// The lock screen takes about a second to appear, and the cross-fade work
/// (docs/LOCK_TRANSITION.md) is gated on where that second goes. Attribute
/// it rather than guess: every stage below is a point the measurement needed.
/// Debug level, so it costs a branch in normal use.
pub(crate) fn stage(what: &str) {
    thread_local! {
        static START: std::cell::OnceCell<std::time::Instant> =
            const { std::cell::OnceCell::new() };
    }
    START.with(|cell| {
        let start = cell.get_or_init(std::time::Instant::now);
        log::debug!("lock startup: {what} at {} ms", start.elapsed().as_millis());
    });
}

/// Whether this user has enrolled fingerprints, asked during the warm-up.
///
/// The card needs the answer before it is built, because it decides whether
/// there is a fingerprint slot in it at all — and the reader's own report
/// (`EngineEvent::Ready`) lands a few hundred milliseconds into the entrance,
/// which is precisely when a card must not change size. Unset means nobody
/// asked (cold `posture lock`) or fprintd would not say; both read as
/// "leave room", since blank space costs less than a jump.
static WARM_FP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Is there a reader worth claiming for this user?
///
/// It used to decide the card's height. It does not any more — the card is
/// one size whether or not a reader exists (docs/AUTH_CARD.md) — so all it
/// governs now is whether the fingerprint worker starts at all. Unknown reads
/// as yes: a claim that fails costs a log line, and refusing to try because
/// fprintd was cold at warm-up would cost the feature.
fn fp_expected() -> bool {
    WARM_FP.get().copied().unwrap_or(true)
}

/// Why this lock is happening: `idle`, `manual`, `sleep`, `switch`.
///
/// Set from the `LOCK <reason>` line when the locker was pre-warmed, and from
/// the environment when it was spawned the old way. The pre-warmed process is
/// started before anybody knows why the next lock will happen, so the reason
/// cannot ride on its environment.
static REASON: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Set when the supervisor asked for this lock without a cross-fade.
static NO_FADE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the supervisor suppressed the cross-fade for this lock.
///
/// Some locks must not fade: before-sleep spends the deferral straight out of
/// the logind inhibitor window, and a relaunch after a crash arrives at a
/// compositor already holding an abandoned lock whose backdrop is opaque and
/// pinned, so a ramp would be ignored anyway. Saying so keeps both sides
/// telling the same story.
pub fn fade_suppressed() -> bool {
    NO_FADE.load(std::sync::atomic::Ordering::Relaxed)
        || std::env::var(lock_proto::ENV_FADE).as_deref() == Ok("0")
}

pub fn reason() -> String {
    REASON
        .get()
        .cloned()
        .or_else(|| std::env::var(lock_proto::ENV_REASON).ok())
        .unwrap_or_else(|| UNKNOWN_REASON.into())
}

/// Pay the first-window cost now, then wait to be told to lock.
///
/// The first GTK window a process presents costs ~880 ms (measured;
/// docs/LOCK_TRANSITION.md), and it lands on whichever window is first.
/// For a locker spawned at lock time that is the lock screen itself, which is
/// why the lock screen takes about a second to appear. Presenting a throwaway
/// 1x1 transparent layer surface absorbs it, and doing that while nothing is
/// waiting makes it free.
///
/// The process then waits on stdin until the supervisor sends `LOCK
/// <reason>`, and it waits by running a main loop rather than by blocking in
/// `read(2)`. That is not a style choice. GDK learns which outputs exist by
/// dispatching Wayland events, dispatching happens on the main context, and
/// this process may sit here for hours: parked in a blocking read it keeps
/// the monitor list it had at warm-up, so a dock or an undock in between
/// leaves `gtk_session_lock_instance_lock()` enumerating outputs that are no
/// longer the ones on the desk. Measured: a hotplug during the park is
/// invisible to `gdk_display_get_monitors()` until the main context is
/// pumped. Nothing else pumps it either — `alpha::preload()` roundtrips on a
/// queue of its own precisely so it does not touch GDK's.
fn warm_and_wait() {
    stage("warm: start");
    {
        let app = gtk4::Application::builder()
            .application_id("dev.posture.lockwarm")
            .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let _ = app.register(None::<&gtk4::gio::Cancellable>);
        let surface =
            posture_ui::shell::Surface::builder(&app, posture_ui::shell::Namespace::LockWarm)
                .layer(gtk4_layer_shell::Layer::Background)
                .width(1)
                .height(1)
                .resizable(true)
                .no_card()
                .build();
        // Invisible on every axis that matters: one pixel, fully transparent,
        // on the background layer, and gone before the main loop ever runs.
        surface.window().set_opacity(0.0);
        surface.window().present();
        drop(surface);
    }
    stage("warm: done");

    // Read-only: it neither claims the reader nor disturbs whoever holds it.
    // Off-thread, though, and deliberately not joined: at boot fprintd can be
    // cold, and this is two three-second deadlines standing in front of the
    // READY line and the stdin wait behind it. Nothing reads the answer until
    // a card is built, and a lock that beats the probe gets the default —
    // leave room — which is the safe one.
    std::thread::spawn(|| {
        if let Some(enrolled) = posture_fp::self_enrolled_blocking() {
            let _ = WARM_FP.set(enrolled);
        }
        stage("warm: fingerprint");
    });

    // Tell the supervisor the expensive part is behind us. It does not wait
    // for this -- a LOCK written early simply sits in the pipe -- but it makes
    // the readiness visible in a log or a manual run.
    tell_supervisor(lock_proto::READY);

    // The wait itself. One line is all this ever reads, so the source breaks
    // on the first readable event and the loop quits with it.
    let line: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let waiting = glib::MainLoop::new(None, false);
    {
        let line = line.clone();
        let waiting = waiting.clone();
        posture_base_core::glib_unix::fd_add_local(
            std::io::stdin().as_raw_fd(),
            glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
            move |_fd, _cond| {
                let mut buf = String::new();
                match std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut buf) {
                    // EOF: the supervisor is gone, and a lock screen nobody is
                    // supervising is worse than none. Exiting here is the same
                    // outcome as never having been spawned.
                    Ok(0) => {
                        log::info!("lock: supervisor closed stdin before asking to lock");
                        std::process::exit(EXIT_UNLOCKED);
                    }
                    Ok(_) => {
                        *line.borrow_mut() = buf;
                        waiting.quit();
                        glib::ControlFlow::Break
                    }
                    Err(e) => {
                        eprintln!("posture lock: reading lock command failed: {e}");
                        std::process::exit(EXIT_ERROR);
                    }
                }
            },
        );
    }
    waiting.run();
    let cmd = LockCmd::parse(&line.borrow());
    if !cmd.fade {
        NO_FADE.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let _ = REASON.set(cmd.reason);
    stage("lock commanded");
}

/// One line to the supervisor. Errors ignored: stdout may be a closed pipe.
fn tell_supervisor(word: &str) {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{word}");
    let _ = out.flush();
}

/// Follow the supervisor's HOLD and FREE on stdin, on the main thread.
///
/// A HOLD means the machine is about to sleep, and the supervisor keeps it
/// awake until this process has answered. The gate is asked and the answer
/// written in one go on the thread every unlock is claimed on, so HELD and
/// UNLOCKING can never both be true.
///
/// Read through `std::io::stdin()` on a thread rather than by watching the
/// descriptor: a HOLD written right behind the LOCK line may sit in the
/// buffer `warm_and_wait` read that line through, where no poll sees it.
fn follow_holds(unlock: Rc<RefCell<auth::UnlockGate>>) {
    let (tx, rx) = async_channel::unbounded::<bool>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let hold = match line.as_deref().map(str::trim) {
                Ok(lock_proto::HOLD) => true,
                Ok(lock_proto::FREE) => false,
                Ok(_) => continue,
                Err(_) => break,
            };
            if tx.send_blocking(hold).is_err() {
                return;
            }
        }
        // The supervisor is gone, and nobody else would ever let go.
        let _ = tx.send_blocking(false);
    });
    glib::spawn_future_local(async move {
        while let Ok(hold) = rx.recv().await {
            if !hold {
                unlock.borrow_mut().free();
            } else if unlock.borrow_mut().hold() {
                log::info!("lock: going to sleep, accepting no unlock");
                tell_supervisor(lock_proto::HELD);
            } else {
                log::info!("lock: going to sleep, but an unlock is under way");
            }
        }
    });
}

/// Call `on_unlock` on the main thread whenever logind emits Unlock for this
/// process's session. Best-effort: without the bus the lock still unlocks by
/// password, fingerprint and face.
fn follow_unlock(on_unlock: impl Fn() + 'static) {
    use zbus::export::futures_util::StreamExt;
    let (tx, rx) = async_channel::unbounded::<()>();
    posture_base_core::spawn::spawn_tokio("lock-unlock-signal", async move {
        let run = async {
            let conn = zbus::Connection::system().await?;
            let manager = posture_base_core::logind::ManagerProxy::new(&conn).await?;
            let session = posture_base_core::logind::session(&conn, &manager).await?;
            let mut unlocks = session.receive_unlock().await?;
            while unlocks.next().await.is_some() {
                if tx.send(()).await.is_err() {
                    break;
                }
            }
            zbus::Result::Ok(())
        };
        if let Err(e) = run.await {
            log::warn!("lock: not following logind Unlock: {e}");
        }
    });
    glib::spawn_future_local(async move {
        while rx.recv().await.is_ok() {
            on_unlock();
        }
    });
}

/// How long a refusal waits for the notification service. A sleep may be
/// waiting for this process, inside logind's few seconds.
const NOTIFY_WAIT: Duration = Duration::from_secs(1);

/// What to do about the PAM service before a lock.
#[derive(Debug, PartialEq, Eq)]
enum PamVerdict {
    Lock,
    /// No password could end this lock, and the session is not locked yet.
    Refuse,
    /// No password ends this lock either, but the compositor holds it
    /// already: without a locker the screen stays locked with nothing on it.
    /// A finger, a face or logind's Unlock can still end it.
    LockAnyway,
}

fn pam_verdict(present: bool, takeover: bool) -> PamVerdict {
    match (present, takeover) {
        (true, _) => PamVerdict::Lock,
        (false, false) => PamVerdict::Refuse,
        (false, true) => PamVerdict::LockAnyway,
    }
}

/// Exit with [`EXIT_NO_PAM`], loudly, when no password could end the lock
/// about to start. Asked right before each lock, not when a pre-warmed locker
/// starts: hours may lie between the two.
fn refuse_without_pam() {
    let takeover = std::env::var_os(lock_proto::ENV_TAKEOVER).is_some()
        || reason() == lock_proto::RECOVER_REASON;
    let verdict = pam_verdict(lock_pam::present(), takeover);
    if verdict == PamVerdict::Lock {
        return;
    }
    let text = lock_pam::missing_text();
    if verdict == PamVerdict::LockAnyway {
        log::error!("lock: {text}");
        return;
    }
    eprintln!("posture lock: NOT LOCKED. {text}");
    lock_pam::notify_missing(NOTIFY_WAIT);
    std::process::exit(EXIT_NO_PAM);
}

/// `posture lock --check`: whether a lock could be opened again. Needs no
/// display, so a setup can run it before the first lock.
fn check() -> ! {
    if lock_pam::present() {
        println!(
            "posture lock: the PAM service {} is there",
            lock_pam::SERVICE
        );
        std::process::exit(0);
    }
    eprintln!("posture lock: {}", lock_pam::missing_text());
    std::process::exit(EXIT_NO_PAM);
}

/// `posture lock [--check]`. Any other word is ignored and locks: a mistyped
/// key binding must not leave the session open.
pub fn run(args: impl Iterator<Item = String>) -> ! {
    for arg in args {
        if arg == "--check" {
            check();
        }
        eprintln!("posture lock: ignoring {arg:?}");
    }
    stage("entry");
    let prewarmed = std::env::var_os(lock_proto::ENV_WAIT).is_some();
    if !prewarmed {
        refuse_without_pam();
    }
    if let Err(e) = gtk4::init() {
        eprintln!("posture lock: GTK init failed: {e}");
        std::process::exit(EXIT_ERROR);
    }
    if !gtk4_session_lock::is_supported() {
        eprintln!("posture lock: compositor lacks ext-session-lock-v1");
        std::process::exit(EXIT_UNAVAILABLE);
    }

    stage("gtk init");
    let instance = gtk4_session_lock::Instance::new();

    let Some(user) = posture_base_core::user::current() else {
        eprintln!("posture lock: cannot determine current user");
        std::process::exit(EXIT_ERROR);
    };

    // The stylesheet is the last thing this path loads before the surfaces.
    // A wallpaper decode used to sit here too, pulled out of the per-monitor
    // burst because that burst is exactly the interval the compositor holds
    // the live desktop on screen for; the compositor draws the wallpaper now,
    // so there is nothing left to decode.
    //
    // The panel's theme, like every other surface, and followed from here
    // on, parked or locked: the panel publishes the inputs before it sends
    // the glass, so the text and the glass change together (`theme::follow`).
    posture_ui::theme::load_css();
    posture_ui::theme::follow();
    // The motion setting, for the fade and the ring (`anim::duration`).
    posture_model::store::init();
    stage("css");
    // The inhibitor glyphs on the surfaces: real state now, outside
    // changes followed.
    posture_system::inhibit::prime();
    posture_system::inhibit::watch_external();

    // Pre-warmed mode: absorb the first-window cost and park until told to
    // lock. Spawned the old way (no supervisor), fall straight through.
    if prewarmed {
        warm_and_wait();
        refuse_without_pam();
    }

    // After the LOCK command, never before it: creating this arms the
    // compositor's backdrop for one lock, and that arming expires.
    let fade = fade::LockFade::new();
    // The shape manager's roundtrip, for the same reason as the alpha
    // modifier's: here, and not inside lock().
    posture_ui::effect_shape::preload();

    let main_loop = glib::MainLoop::new(None, false);
    let exit_code = Rc::new(RefCell::new(EXIT_ERROR));
    let surfaces = SurfaceSet::new();
    surfaces.set_crossfade(fade.enabled());
    // What turns a ramp value into a commit the compositor can act on.
    fade.set_ticker({
        let surfaces = surfaces.clone();
        Rc::new(move || surfaces.pulse())
    });
    let gate = Rc::new(RefCell::new(auth::AttemptGate::default()));

    // No user picker is wired here. It used to be: the same chip row the
    // greeter draws, which on this surface asked a question it could not
    // answer — a locked session authenticates one user, so every chip but one
    // had to hand the seat away and the one that didn't was inert. The card
    // says both of those with one "Switch user" button now (`posture_auth_card`), and
    // the warm-up's `switch_user::list()` plus its off-thread refresh went with
    // the row: two D-Bus round trips per lock whose only consumer it was.

    // One unlock, whoever gets there first, and none before the lock is
    // real (auth::UnlockGate).
    let unlock = Rc::new(RefCell::new(auth::UnlockGate::default()));
    // Only under the supervisor: run by hand, stdin is somebody's terminal.
    if prewarmed || std::env::var_os(lock_proto::ENV_REASON).is_some() {
        follow_holds(unlock.clone());
    }

    // How every authenticator asks to end the lock. The supervisor hears of
    // it here, before anything fades: from now on this is not a lock to put
    // the machine to sleep behind.
    let claim: Rc<dyn Fn() -> auth::Claim> = {
        let unlock = unlock.clone();
        Rc::new(move || {
            let claim = unlock.borrow_mut().claim();
            match claim {
                auth::Claim::Won => tell_supervisor(lock_proto::UNLOCKING),
                auth::Claim::Held => log::info!("lock: going to sleep, unlock refused"),
                auth::Claim::Lost => {}
            }
            claim
        })
    };

    // The one way out of the lock: ramp the surfaces down to transparent,
    // then hand the compositor unlock_and_destroy.
    let end_lock: Rc<dyn Fn()> = {
        let fade = fade.clone();
        let instance = instance.clone();
        let unlock = unlock.clone();
        Rc::new(move || {
            let end = unlock.borrow_mut().end();
            if end == auth::End::WhenLocked {
                // Finish arriving so the compositor can confirm the lock,
                // rather than playing out an entrance nobody wants any more.
                fade.rush_to_opaque();
                return;
            }
            let instance = instance.clone();
            fade.exit(move || instance.unlock());
        })
    };

    // ── Password submission ───────────────────────────────────────────
    let on_submit: Rc<dyn Fn(String)> = {
        let surfaces = surfaces.clone();
        let gate = gate.clone();
        let end_lock = end_lock.clone();
        let claim = claim.clone();
        let user = user.clone();
        Rc::new(move |password: String| {
            if !gate.borrow_mut().try_begin(&password) {
                return;
            }
            surfaces.set_status("", Tone::Info);
            surfaces.set_verifying(true);
            let user = user.clone();
            let surfaces = surfaces.clone();
            let gate = gate.clone();
            let end_lock = end_lock.clone();
            let claim = claim.clone();
            spawn_work(
                move || auth::pam_verify(&user, &password),
                move |result| match result {
                    Ok(()) => {
                        gate.borrow_mut().finish(true);
                        match claim() {
                            auth::Claim::Won => {
                                surfaces.flash_success();
                                end_lock();
                            }
                            auth::Claim::Held => {
                                surfaces.set_verifying(false);
                                surfaces.set_status("Going to sleep", Tone::Info);
                            }
                            auth::Claim::Lost => {}
                        }
                    }
                    Err(e) => {
                        let failures = gate.borrow_mut().finish(false);
                        log::info!("password attempt {failures} failed: {e}");
                        surfaces.set_verifying(false);
                        surfaces.set_status(
                            &if failures == 1 {
                                "Wrong password".to_string()
                            } else {
                                format!("Wrong password ({failures} attempts)")
                            },
                            Tone::Error,
                        );
                        surfaces.shake();
                    }
                },
            );
        })
    };

    // ── Lock lifecycle ────────────────────────────────────────────────
    {
        let code = exit_code.clone();
        let ml = main_loop.clone();
        instance.connect_unlocked(move |_| {
            // Fires on our unlock() *and* on compositor-initiated unlock
            // (e.g. sway shutting down) — both are clean ends of the lock.
            *code.borrow_mut() = EXIT_UNLOCKED;
            let ml = ml.clone();
            // Quit from idle so this loop iteration finishes and the
            // unlock request is flushed to the compositor first.
            glib::idle_add_local_once(move || ml.quit());
        });
    }
    {
        let code = exit_code.clone();
        let ml = main_loop.clone();
        instance.connect_failed(move |_| {
            eprintln!("posture lock: could not acquire session lock (already locked?)");
            *code.borrow_mut() = EXIT_UNAVAILABLE;
            let ml = ml.clone();
            glib::idle_add_local_once(move || ml.quit());
        });
    }

    // logind's Unlock for this session ends the lock like a password does.
    // The greeter's "resume" path sends it: the person authenticated there,
    // and `switch-user --resume`, running as this same user after greetd's
    // PAM success, asks logind to unlock and activate this session, which is
    // what GDM, LightDM and SDDM do. logind only lets this user (or root)
    // send it, and the signal comes from logind's own bus name.
    {
        let end_lock = end_lock.clone();
        let claim = claim.clone();
        let surfaces = surfaces.clone();
        follow_unlock(move || {
            if claim() != auth::Claim::Won {
                return;
            }
            log::info!("lock: logind Unlock, ending the lock");
            surfaces.flash_success();
            end_lock();
        });
    }

    // One window per monitor; fires for existing monitors at lock time and
    // for hotplugged ones while locked. The compositor destroys windows of
    // removed monitors (SurfaceSet deregisters them on ::destroy).
    {
        let surfaces = surfaces.clone();
        let on_submit = on_submit.clone();
        let first_frame_hooked = std::cell::Cell::new(false);
        let fade_cb = fade.clone();
        instance.connect_monitor(move |instance, monitor| {
            // A monitor GDK has already invalidated is one the compositor has
            // dropped: its `wl_output` is a proxy for an object the server no
            // longer has, and `get_lock_surface` against it is a protocol
            // error rather than a surface. Only the enumeration `lock()` does
            // can hand one over, since that reads the list as it stands; the
            // hotplug path only ever delivers additions.
            if !monitor.is_valid() {
                log::warn!(
                    "lock: skipping {}, GDK has invalidated it",
                    monitor.connector().unwrap_or_else(|| "unknown".into()),
                );
                return;
            }
            // Named, sized and scaled, because anything that goes wrong on one
            // output and not on another reports itself into this log and has
            // to be pinned to an output before it can be read.
            let geometry = monitor.geometry();
            log::info!(
                "lock: building surface for {} {}x{} scale {}",
                monitor.connector().unwrap_or_else(|| "unknown".into()),
                geometry.width(),
                geometry.height(),
                monitor.scale_factor(),
            );
            stage("monitor: build start");
            let window = surfaces.build_surface(on_submit.clone(), Some(monitor));
            stage("monitor: built");
            // Before assign_window_to_monitor: that call presents the window
            // itself, and ::realize is the only hook early enough to set the
            // multiplier before the first buffer is committed.
            fade_cb.bind(&window);
            instance.assign_window_to_monitor(&window, monitor);
            stage("monitor: assigned");
            window.present();
            stage("monitor: presented");
            // T0, the number the cross-fade is gated on: the first frame GTK
            // actually paints. Hooked on the first monitor only, and once.
            if !first_frame_hooked.replace(true)
                && let Some(clock) = window.frame_clock()
            {
                let id = Rc::new(RefCell::new(None));
                let id_c = id.clone();
                *id.borrow_mut() = Some(clock.connect_after_paint(move |clock| {
                    stage("FIRST FRAME painted");
                    if let Some(id) = id_c.borrow_mut().take() {
                        clock.disconnect(id);
                    }
                }));
            }
        });
    }

    // Fingerprint + clock start once the compositor confirms the lock.
    {
        let surfaces = surfaces.clone();
        let end_lock_on_locked = end_lock.clone();
        let unlock = unlock.clone();
        let user_for_face = user.clone();
        instance.connect_locked(move |_| {
            log::info!("session locked");

            // Readiness handshake with the idle supervisor: one line on
            // stdout once the compositor has confirmed the lock. The
            // supervisor gates DPMS-off and the logind sleep inhibitor on
            // this — process-alive is not session-locked (a suspend freeze
            // can land mid-startup, before the lock request is even sent).
            tell_supervisor(lock_proto::LOCKED);

            let locked = unlock.borrow_mut().on_locked();
            match locked {
                // Authentication landed during the entrance and parked here
                // waiting for the lock to become real. Now it is.
                auth::Locked::Unlock => {
                    end_lock_on_locked();
                    return;
                }
                // The unlock is already in flight: do not spin up the IR
                // camera and grab the fingerprint device milliseconds before
                // this process exits.
                auth::Locked::Quiet => return,
                auth::Locked::Arm => {}
            }

            // The clock once now, then every second, and Caps Lock from here
            // on. A key already latched shows now, after the entrance rather
            // than inside it — the card does not resize for it any more, but
            // a warning that fades in behind a card still fading in reads as
            // something having gone wrong.
            surfaces.tick();
            surfaces.follow_caps_lock();
            surfaces.follow_hardware();
            // The Claude Code line under the date. The directory watch sees
            // every hook write; the tick sees a session whose process died
            // without one.
            let status = posture_system::status::StatusService::start(vec![Box::new(
                posture_system::status::claude::ClaudeSource::new(),
            )]);
            surfaces.set_sessions(&status.items());
            // One lock screen per process.
            status.changes().forever({
                let (surfaces, status) = (surfaces.clone(), Rc::downgrade(&status));
                move || {
                    if let Some(status) = status.upgrade() {
                        surfaces.set_sessions(&status.items());
                    }
                }
            });
            let clock_surfaces = surfaces.clone();
            glib::timeout_add_seconds_local(1, move || {
                clock_surfaces.tick();
                status.refresh();
                glib::ControlFlow::Continue
            });

            // Face attempts share the fingerprint worker's event type but not
            // its pill: the UI has one biometric indicator and the finger owns
            // it, so a face match unlocks and everything else only logs.
            //
            // Gated on the Idle & Lock tab's switch, read from the file at
            // lock time: this is its own process, and a lock is the moment
            // the answer matters. Off only removes a way in.
            let face_unlock = posture_model::store::Settings::load().idle().face_unlock;
            if !face_unlock {
                log::info!("lock: face unlock off (setting)");
            }
            if face_unlock {
                let user = user_for_face.clone();
                let mut face_rx = face::start(user.clone());
                let surfaces = surfaces.clone();
                let end_lock = end_lock.clone();
                let claim = claim.clone();
                // Awaited rather than polled. A 200 ms poll added up to
                // 200 ms between faced's match and the unlock starting, and
                // the same again to every progress hint, on the one path
                // whose whole point is to be instant.
                glib::spawn_future_local(async move {
                    while let Ok(ev) = face_rx.recv().await {
                        match ev {
                            EngineEvent::Match(_) => {
                                // Show the success state, then unlock a beat
                                // later. Unlocking on the same pass drew the
                                // feedback onto a surface that was already
                                // going away, so the one moment the indicator
                                // had something to say was the one moment it
                                // could not be read. The hold is the shortest
                                // thing that fixes that (see face_settle);
                                // long enough to see, short enough that the
                                // attempt still reads as instant.
                                match claim() {
                                    auth::Claim::Won => {}
                                    auth::Claim::Lost => return,
                                    // The worker ended with its match. A new
                                    // one waits for the resume like the first
                                    // would have.
                                    auth::Claim::Held => {
                                        surfaces.show_face(None, "");
                                        face_rx = face::start(user.clone());
                                        continue;
                                    }
                                }
                                surfaces.show_face(
                                    Some(posture_ui::ui::FaceState::Ok),
                                    "Recognised you",
                                );
                                surfaces.flash_success();
                                let end_lock = end_lock.clone();
                                glib::timeout_add_local_once(face_settle(), move || {
                                    end_lock();
                                });
                                return;
                            }
                            EngineEvent::Progress(p) => {
                                surfaces.show_face(Some(p.into()), p.text());
                            }
                            EngineEvent::Hint(hint) => {
                                log::info!("face: {hint}");
                                surfaces.show_face(Some(posture_ui::ui::FaceState::Fail), &hint);
                                // Clear it rather than leaving a stale
                                // failure on screen between attempts.
                                let surfaces = surfaces.clone();
                                glib::timeout_add_local_once(
                                    Duration::from_millis(2200),
                                    move || surfaces.show_face(None, ""),
                                );
                            }
                            EngineEvent::Unavailable(why) => {
                                log::info!("face: {why}");
                                surfaces.show_face(None, "");
                            }
                            EngineEvent::Ready => {}
                        }
                    }
                });
            }

            // Nothing here sizes the card any more, so this is purely about
            // whether to go near the reader at all.
            if !fp_expected() {
                log::info!("fingerprint: no enrolled prints for this user, not claiming");
                return;
            }
            let mut rx = fprint::start(unlock.borrow().held());
            let surfaces = surfaces.clone();
            let end_lock = end_lock.clone();
            let claim = claim.clone();
            // Awaited, like the face channel above: a 40 ms poll stood
            // between the reader's match and the unlock starting.
            glib::spawn_future_local(async move {
                while let Ok(ev) = rx.recv().await {
                    match ev {
                        EngineEvent::Ready => {
                            surfaces.set_fp_armed(true);
                        }
                        EngineEvent::Hint(h) => surfaces.fp_hint(&h),
                        EngineEvent::Match(_) => {
                            match claim() {
                                auth::Claim::Won => {}
                                auth::Claim::Lost => return,
                                // As with the face: the worker is spent, and
                                // the next one takes the reader on resume.
                                auth::Claim::Held => {
                                    surfaces.set_fp_armed(false);
                                    rx = fprint::start(true);
                                    continue;
                                }
                            }
                            surfaces.flash_success();
                            end_lock();
                            return;
                        }
                        EngineEvent::Unavailable(why) => {
                            log::info!("fingerprint unavailable: {why}");
                            surfaces.set_fp_armed(false);
                        }
                        // fprintd reports nothing between touch and verdict,
                        // so the fingerprint engine never emits this.
                        EngineEvent::Progress(_) => {}
                    }
                }
            });
        });
    }

    // Everything queued between the LOCK line and here — the sway IPC round
    // trip `LockFade::new()` makes is milliseconds, and a dock can land in
    // them. `lock()` enumerates GDK's monitor list synchronously and gets one
    // shot at it, so drain the context first and enumerate the outputs that
    // exist now rather than the ones that existed when the command arrived.
    let pending = glib::MainContext::default();
    while pending.iteration(false) {}

    stage("before lock()");
    if !instance.lock() {
        // ::failed also fires (and would quit the loop), but when lock()
        // reports synchronous failure the loop may not be running yet.
        eprintln!("posture lock: lock request failed");
        std::process::exit(EXIT_UNAVAILABLE);
    }
    // If a window never reports a first paint (an output powered off has no
    // frame clock), start the entrance anyway rather than sitting on a
    // see-through backdrop until the compositor's own deadline fires.
    fade.arm_fallback();

    main_loop.run();

    // Drain remaining main-context work so the unlock request is on the
    // wire before the process (and its Wayland socket) goes away.
    let ctx = glib::MainContext::default();
    while ctx.iteration(false) {}

    std::process::exit(*exit_code.borrow());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_starts_only_when_a_password_can_end_it() {
        assert_eq!(pam_verdict(true, false), PamVerdict::Lock);
        assert_eq!(pam_verdict(false, false), PamVerdict::Refuse);
    }

    #[test]
    fn a_lock_the_compositor_already_holds_always_gets_its_screen() {
        assert_eq!(pam_verdict(true, true), PamVerdict::Lock);
        assert_eq!(pam_verdict(false, true), PamVerdict::LockAnyway);
    }
}
