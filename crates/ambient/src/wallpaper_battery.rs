//! The animated wallpaper on battery (`look.wallpaper_on_battery`): keep it
//! playing, slow it to a stop, or fade it to black with the shell in dark
//! mode. Every change is eased, both ways.
//!
//! The wallpaper video is mpvpaper's, a systemd user service this process
//! does not own. The NixOS side starts it with mpv's JSON IPC on
//! `$XDG_RUNTIME_DIR/mpvpaper.sock`, and this service moves its `speed`,
//! `pause` and video track over it:
//!
//! - **pause**: `speed` eases from the player's own speed (its base, read
//!   from it, never assumed) down to mpv's floor of 0.01 over
//!   [`SPEED_SPAN`], fast at first and settling, and only then is `pause`
//!   set. Back on mains, `pause` goes first and the speed climbs from the
//!   floor, slowly at first.
//! - **black**: a black curtain fades in over the video
//!   (`crate::wallpaper_curtain`, a layer surface eased on GTK's frame
//!   clock) over [`FADE_SPAN`], with the video playing on at its own
//!   speed under it: only `pause` slows down and speeds up. Once the
//!   curtain is up the player is paused, its video track dropped with
//!   mpv told to draw black without one (so mpvpaper's own buffer, which the
//!   lock screen shows, is black too), sway's background set to solid black,
//!   and the curtain lifted off a picture that is black under it. The shell
//!   goes dark in the same moment the curtain starts, through the theme's
//!   own cross-fade (`theme::set_battery_dark`, an override over the Look
//!   mode rather than a write to it). Back on mains the order reverses: the
//!   curtain goes up opaque over the black, the wallpaper pick goes back,
//!   the video track comes back with the player still paused, and once mpv
//!   shows a frame again the player resumes and the curtain fades away over
//!   the video playing at its base speed, the mode let go in the same moment.
//!   The player resumes only after that first frame because of mpvpaper's
//!   `-p`: it pauses a playing mpv that sends no frame for 2 s, and resumes
//!   it only on a frame callback, which a paused mpv never causes. A track
//!   that took 15 s to come back after a resume (2026-10-07)
//!   left the wallpaper paused on its first frame for good.
//!
//! The fade is not the player's own (contrast and saturation over IPC, as it
//! once was) because mpv applies those only when it renders a video frame:
//! 15 a second at the wallpaper's half speed, fewer while it slows, so the
//! fade stepped with the video.
//!
//! Every transition starts from what the player says it is at now, read
//! over the socket, and from what this service last told the curtain, so a
//! transition cut off by the opposite one turns around where it is rather
//! than from its end (the curtain from its current opacity, for its share
//! of the span), and a player that restarted (it comes up playing, at its
//! own speed) is taken from where it is to the state wanted.
//!
//! What this service did to a player is kept on the player, in mpv's
//! `user-data`: its base speed, and whether the pause on it is this
//! service's. Both die with the player, so a restarted mpvpaper has neither
//! and a restarted panel finds both. Resuming is only ever undoing this
//! service's own pause: a player paused by anything else (mpvpaper's own
//! `-p` while the screen is off, a person over IPC) stays paused, though its
//! speed still goes back, since nothing else moves it.
//!
//! Three things re-assert the state: a battery change (`posture_system::battery`,
//! UPower), a settings change, and a 30-second tick while the wallpaper is
//! not meant to be playing, for a player that restarted (nothing announces
//! it) or that something else resumed. Polling only then keeps a machine on
//! mains free of the wake-up.
//!
//! Paused or black and settled, the player's unit is frozen (systemd's
//! cgroup freezer, `posture_system::wallpaper::freeze_video`): mpvpaper polls on a
//! 10 ms timer whether mpv plays or not, about 200 wake-ups a second and
//! 0.7 % of a core paused (2026-10-03), and none frozen. Its
//! last frame, the paused video or black, stays on screen and behind the
//! lock card. Every connection to the socket thaws it first, so the tick
//! thaws, finds nothing to do, and freezes it again.
//!
//! The socket runs on a worker thread, one connection per transition: the
//! GTK thread sends it the wanted state and tells it when the curtain is
//! up; the worker sends the curtain what to do. A missing socket is the
//! normal state of a session without the animated wallpaper and is logged
//! at debug only; `black` then still turns the background black.
//!
//! The same worker gives the player `look.video_speed`, the Look pane's
//! multiplier, on a machine with a battery or without one: a new speed
//! becomes the player's base (so a pause or black comes back to it), and is
//! set on the player at once when it is meant to be playing. Held slowed,
//! paused or black, only the base moves. The unit's environment file gets it
//! too, for the player's next start (`settings::wallpaper`), which a new
//! speed alone never forces.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use crate::{wallpaper_curtain, wallpaper_curtain::Curtain};
use posture_system::battery;

mod background;
mod plan;
mod player;
#[cfg(test)]
mod tests;
mod worker;

use background::runtime_dir;
use plan::{FADE_SPAN, Target, wanted};
use worker::{Msg, ToCurtain, Want, worker};

/// How often the state is re-asserted while the wallpaper is not meant to
/// be playing.
const TICK_S: u32 = 30;

thread_local! {
    /// The target `POSTURE_WALLPAPER_SCRIPT` has put in place of the
    /// battery's, while it runs.
    static SCRIPTED: Cell<Option<Target>> = const { Cell::new(None) };
}

/// `POSTURE_WALLPAPER_SCRIPT="black:6,play:6"`: a test hook for the
/// nested-sway check, which has no battery to unplug. Each target in turn
/// stands in for the battery's for that many seconds, through the same path
/// a real unplug takes; the last one stays.
fn script() -> Option<Vec<(Target, f64)>> {
    let raw = std::env::var("POSTURE_WALLPAPER_SCRIPT").ok()?;
    let steps: Option<Vec<_>> = raw
        .split(',')
        .map(|item| {
            let (name, secs) = item.trim().split_once(':')?;
            let target = match name {
                "play" => Target::Play,
                "pause" => Target::Pause,
                "black" => Target::Black,
                _ => return None,
            };
            Some((target, secs.parse::<f64>().ok()?))
        })
        .collect();
    if steps.is_none() {
        log::warn!("wallpaper-battery: POSTURE_WALLPAPER_SCRIPT={raw:?} is not target:seconds,…");
    }
    steps
}

/// Start following, from the panel process. On a machine without a
/// battery, where no target but playing can ever be wanted, only the speed
/// is followed.
pub fn follow(app: &gtk4::Application) {
    let script = script();
    let on_battery_matters = battery::start() || script.is_some();
    let path = runtime_dir().join("mpvpaper.sock");
    let (tx, rx) = mpsc::channel::<Msg>();
    let (to_gtk, from_worker) = async_channel::unbounded::<ToCurtain>();
    let tell: Box<dyn Fn(ToCurtain) + Send> = Box::new(move |c| {
        let _ = to_gtk.send_blocking(c);
    });
    let spawned = std::thread::Builder::new()
        .name("wallpaper-battery".into())
        .spawn(move || worker(path, rx, tell));
    if let Err(e) = spawned {
        log::warn!("wallpaper-battery: failed to spawn thread: {e}");
        return;
    }
    follow_speed(tx.clone());
    if !on_battery_matters {
        return;
    }

    let curtain = Curtain::new(app, FADE_SPAN.as_secs_f64() * 1000.0);
    // Black is wanted, as the GTK thread last saw it: a curtain told to go
    // by a transition this one has overtaken must not lighten the shell.
    let black_wanted = Rc::new(Cell::new(false));
    {
        let tx = tx.clone();
        let black_wanted = black_wanted.clone();
        glib::spawn_future_local(async move {
            while let Ok(ToCurtain(cmd, n)) = from_worker.recv().await {
                if cmd == wallpaper_curtain::Cmd::Out && !black_wanted.get() {
                    // The picture comes back as the curtain starts going:
                    // the mode goes with it.
                    posture_ui::theme::set_battery_dark(false);
                }
                let tx = tx.clone();
                curtain.apply(cmd, move || {
                    let _ = tx.send(Msg::Covered(n));
                });
            }
        });
    }

    let want_now = || {
        let (setting, restore) =
            posture_model::store::with(|s| (s.look().wallpaper_on_battery, s.wallpaper.clone()));
        let target = SCRIPTED
            .with(Cell::get)
            .unwrap_or_else(|| wanted(setting, battery::current().map(|b| b.on_battery())));
        Want { target, restore }
    };
    let tick: Rc<posture_base_core::spawn::Timeout> = Rc::default();
    let apply = Rc::new(move || {
        let want = want_now();
        let still = want.target != Target::Play;
        let black = want.target == Target::Black;
        black_wanted.set(black);
        // The shell darkens as the curtain starts, through the theme's own
        // cross-fade. It lightens when the worker lets the curtain go.
        if black {
            posture_ui::theme::set_battery_dark(true);
        }
        let _ = tx.send(Msg::Want(want));
        match (still, tick.is_armed()) {
            (true, false) => {
                let tx = tx.clone();
                tick.every_seconds(TICK_S, move || {
                    let _ = tx.send(Msg::Want(want_now()));
                    glib::ControlFlow::Continue
                });
            }
            (false, true) => tick.cancel(),
            _ => {}
        }
    });
    if let Some(steps) = script {
        let mut at = Duration::ZERO;
        for (target, secs) in steps {
            let apply = apply.clone();
            glib::timeout_add_local_once(at, move || {
                log::info!("wallpaper-battery: script: {target:?}");
                SCRIPTED.with(|s| s.set(Some(target)));
                apply();
            });
            at += Duration::from_secs_f64(secs);
        }
    }
    apply();
    {
        let apply = apply.clone();
        battery::observe_forever(move || apply());
    }
    posture_model::store::observe_forever(move || apply());
}

/// Tell the worker `look.video_speed` now and whenever it changes.
fn follow_speed(tx: mpsc::Sender<Msg>) {
    let last: Rc<Cell<Option<f64>>> = Rc::default();
    let send = move || {
        let speed = posture_model::store::with(|s| s.look().video_speed);
        if last.get() != Some(speed) {
            last.set(Some(speed));
            let _ = tx.send(Msg::Speed(speed));
        }
    };
    send();
    posture_model::store::observe_forever(send);
}
