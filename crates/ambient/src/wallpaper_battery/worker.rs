//! The thread that carries a plan out, and turns around when the wanted state
//! changes midway.

use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::json;

use posture_model::store::Wallpaper;

use crate::wallpaper_curtain;

use super::background::{black_marker, blackout, restore};
use super::plan::{Cmd, Target, plan, schedule};
use super::player::{HELD_KEY, Ipc, read, retune};

/// How long a picture mpv changed gets to reach the screen: mpvpaper
/// redraws, commits, and the compositor presents. Measured in a nested
/// sway: black about 80 ms after the video track goes.
const SETTLE: Duration = Duration::from_millis(150);

/// The same for a frame of video that just came back, which the curtain
/// starts uncovering slowly anyway.
const SHOWN: Duration = Duration::from_millis(50);

/// The longest wait for mpv to show a frame, or stop showing one, before
/// carrying on regardless. A video track coming back takes about 0.9 s on
/// the 4K loop (seek, decoder, first frame), measured in a nested sway, and
/// took 15 s once just after a resume from suspend (VA-API,
/// 2026-10-07). The player is resumed only after this wait: resumed with no
/// frame yet, mpvpaper's `-p` pauses it for good.
const FRAME_WAIT: Duration = Duration::from_secs(20);

/// Between two looks at whether mpv shows a frame.
pub(super) const POLL: Duration = Duration::from_millis(10);

/// The longest wait for the curtain to say it is opaque. The curtain lands
/// on its own 250 ms after its span even with no frame clock ticking; this
/// is for a GTK thread that never answers at all.
const COVER_WAIT: Duration = Duration::from_secs(10);

/// What the GTK thread sends: the state wanted, and the wallpaper to put
/// back when the background leaves black (the pick, or `None` for the
/// config's own).
#[derive(Debug, Clone)]
pub(super) struct Want {
    pub(super) target: Target,
    pub(super) restore: Option<Wallpaper>,
}

/// Into the worker.
#[derive(Debug)]
pub(super) enum Msg {
    Want(Want),
    /// The curtain asked for under this number is opaque on screen.
    Covered(u64),
    /// `look.video_speed`, at startup and whenever it changes.
    Speed(f64),
}

/// Out of the worker, to the curtain on the GTK thread; the number is the
/// one to answer [`Msg::Covered`] with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ToCurtain(pub(super) wallpaper_curtain::Cmd, pub(super) u64);

/// How a wait ended.
pub(super) enum Wake {
    /// Its time came.
    Due,
    /// The curtain it waited on is up.
    Covered,
    /// Another target is wanted: turn around to it.
    Turn(Want),
    /// The GTK side is gone.
    Gone,
}

/// Whether a step lets the transition carry on.
pub(super) enum Go {
    On,
    Turn(Want),
    Stop,
}

pub(super) struct Worker {
    pub(super) rx: Receiver<Msg>,
    pub(super) curtain: Box<dyn Fn(ToCurtain) + Send>,
    /// Sway's background is the compositor's, not the player's, and sway
    /// cannot be asked what it shows: whether this service made it black is
    /// kept here and in [`black_marker`]. The file is what a panel restarted
    /// while black (an `nx` switch restarts it) starts from; without it the
    /// new process never put the wallpaper back.
    pub(super) bg_black: bool,
    /// The curtain was last told to come up (in or cover), not to go.
    pub(super) up: bool,
    /// The number of the last curtain asked for.
    pub(super) seq: u64,
    /// The number of the last curtain that said it is up. Kept rather than
    /// matched only while waiting: the curtain can land before the speed
    /// under it does, while the worker is waiting on the speed's clock.
    pub(super) covered: Cell<u64>,
    /// The target last taken up: playing until a battery says otherwise,
    /// and always on a machine without one.
    pub(super) target: Target,
    /// `look.video_speed` as last told.
    pub(super) speed: Cell<f64>,
    /// A speed told that the player has not been given yet: one that came
    /// in midway through a transition waits for its end.
    pub(super) speed_due: Cell<bool>,
    /// The player's unit may be frozen: thaw it before the socket. True at
    /// start, for a panel restarted while it was.
    pub(super) frozen: Cell<bool>,
}

impl Worker {
    pub(super) fn new(rx: Receiver<Msg>, curtain: Box<dyn Fn(ToCurtain) + Send>) -> Worker {
        Worker {
            rx,
            curtain,
            bg_black: black_marker().exists(),
            up: false,
            seq: 0,
            covered: Cell::new(0),
            target: Target::Play,
            speed: Cell::new(1.0),
            speed_due: Cell::new(false),
            frozen: Cell::new(true),
        }
    }

    /// The player's socket, its unit thawed first: a frozen mpv accepts the
    /// connection in the kernel and never answers it.
    pub(super) fn connect(&self, path: &Path) -> io::Result<Ipc> {
        if self.frozen.replace(false) {
            posture_system::wallpaper::freeze_video(false);
        }
        Ipc::connect(path)
    }

    /// Paused or black and settled, freeze the player's unit: mpvpaper polls
    /// whether mpv plays or not. Thawed again before the next connection.
    fn hold(&self) {
        if self.target != Target::Play && !self.frozen.replace(true) {
            log::debug!("wallpaper-battery: freezing the player");
            posture_system::wallpaper::freeze_video(true);
        }
    }

    /// Take in a message between transitions; a want is kept for the next.
    pub(super) fn note(&self, msg: Msg, pending: &mut Option<Want>) {
        match msg {
            Msg::Want(want) => *pending = Some(want),
            Msg::Covered(n) => self.covered.set(self.covered.get().max(n)),
            Msg::Speed(speed) => self.note_speed(speed),
        }
    }

    fn note_speed(&self, speed: f64) {
        self.speed.set(speed);
        self.speed_due.set(true);
    }

    /// Give the player the speed told, if it has not had it: in its
    /// environment file for its next start, and over the socket now.
    fn give_speed(&self, path: &Path) {
        if !self.speed_due.replace(false) {
            return;
        }
        let speed = self.speed.get();
        posture_system::wallpaper::sync_video_speed(speed);
        let mut ipc = match self.connect(path) {
            Ok(ipc) => ipc,
            Err(e) => {
                log::debug!("wallpaper-battery: no player for speed {speed}: {e}");
                return;
            }
        };
        if let Err(e) = retune(&mut ipc, speed, self.target) {
            log::debug!("wallpaper-battery: speed {speed}: {e}");
        }
    }

    pub(super) fn tell(&mut self, cmd: wallpaper_curtain::Cmd) -> u64 {
        use wallpaper_curtain::Cmd as C;
        self.seq += 1;
        self.up = matches!(cmd, C::In | C::Cover);
        (self.curtain)(ToCurtain(cmd, self.seq));
        self.seq
    }

    /// Wait until `until`, or until the curtain numbered `covered` is up,
    /// or until another target is wanted. The same target again (a tick, a
    /// settings change beside it) carries on, with the newest wallpaper to
    /// put back.
    pub(super) fn wait(&self, want: &mut Want, until: Instant, covered: Option<u64>) -> Wake {
        loop {
            let now = Instant::now();
            if now >= until {
                return Wake::Due;
            }
            match self.rx.recv_timeout(until - now) {
                Ok(Msg::Want(next)) if next.target == want.target => want.restore = next.restore,
                Ok(Msg::Want(next)) => return Wake::Turn(next),
                Ok(Msg::Covered(n)) => {
                    self.covered.set(self.covered.get().max(n));
                    if covered.is_some_and(|c| c <= n) {
                        return Wake::Covered;
                    }
                }
                // Given once the transition is over: a speed is no reason
                // to turn one around.
                Ok(Msg::Speed(speed)) => self.note_speed(speed),
                Err(RecvTimeoutError::Timeout) => return Wake::Due,
                Err(RecvTimeoutError::Disconnected) => return Wake::Gone,
            }
        }
    }

    /// Wait for the curtain numbered `n`; a curtain that never answers is
    /// given up on after [`COVER_WAIT`].
    pub(super) fn await_cover(&self, want: &mut Want, n: u64) -> Go {
        if self.covered.get() >= n {
            return Go::On;
        }
        match self.wait(want, Instant::now() + COVER_WAIT, Some(n)) {
            Wake::Covered => Go::On,
            Wake::Due => {
                log::warn!("wallpaper-battery: the curtain did not answer; carrying on");
                Go::On
            }
            Wake::Turn(next) => Go::Turn(next),
            Wake::Gone => Go::Stop,
        }
    }

    /// Wait until mpv shows a frame (`shown`) or does not, then for it to
    /// reach the screen.
    fn await_frame(&self, ipc: &mut Ipc, want: &mut Want, shown: bool) -> io::Result<Go> {
        let give_up = Instant::now() + FRAME_WAIT;
        while ipc.shows_frame()? != shown {
            if Instant::now() >= give_up {
                log::debug!("wallpaper-battery: no change of frame in {FRAME_WAIT:?}; carrying on");
                break;
            }
            match self.wait(want, Instant::now() + POLL, None) {
                Wake::Due | Wake::Covered => {}
                Wake::Turn(next) => return Ok(Go::Turn(next)),
                Wake::Gone => return Ok(Go::Stop),
            }
        }
        let land = if shown { SHOWN } else { SETTLE };
        Ok(match self.wait(want, Instant::now() + land, None) {
            Wake::Due | Wake::Covered => Go::On,
            Wake::Turn(next) => Go::Turn(next),
            Wake::Gone => Go::Stop,
        })
    }

    fn run(&mut self, cmd: Cmd, ipc: &mut Ipc, want: &mut Want) -> io::Result<Go> {
        use wallpaper_curtain::Cmd as C;
        log::debug!("wallpaper-battery: {cmd:?}");
        match cmd {
            Cmd::Restore => {
                restore(want.restore.as_ref(), self.speed.get());
                self.bg_black = false;
            }
            Cmd::Blackout => self.bg_black = blackout(),
            Cmd::Video(true) => {
                ipc.set("vid", json!("auto"))?;
                ipc.set("force-window", json!("no"))?;
            }
            Cmd::Video(false) => {
                // With no track and no window forced, mpv draws nothing and
                // mpvpaper keeps the last frame it drew: the video, which
                // the lock screen would then show (measured: grey 147 of
                // 255 after `vid` went). A forced window draws its
                // background instead, black, within about 80 ms.
                ipc.set("background-color", json!("#000000"))?;
                ipc.set("force-window", json!("yes"))?;
                ipc.set("vid", json!("no"))?;
            }
            Cmd::Pause(on) => {
                ipc.set("pause", json!(on))?;
                ipc.set(HELD_KEY, json!(on))?;
            }
            Cmd::Frame(shown) => return self.await_frame(ipc, want, shown),
            Cmd::FadeIn => {
                self.tell(C::In);
            }
            Cmd::Covered => {
                let n = self.seq;
                return Ok(self.await_cover(want, n));
            }
            Cmd::Cover => {
                let n = self.tell(C::Cover);
                return Ok(self.await_cover(want, n));
            }
            Cmd::FadeOut => {
                self.tell(C::Out);
            }
            Cmd::Lift => {
                self.tell(C::Lift);
            }
        }
        Ok(Go::On)
    }

    /// Take the player to `want`. Returns a newer want for another target if
    /// one came in midway, for the caller to turn around to.
    fn settle(&mut self, path: &Path, want: &mut Want) -> Option<Want> {
        use wallpaper_curtain::Cmd as C;
        let mut ipc = match self.connect(path) {
            Ok(ipc) => ipc,
            Err(e) => {
                log::debug!("wallpaper-battery: no player at {}: {e}", path.display());
                // No video: the background alone, and no curtain left up.
                if want.target == Target::Black {
                    if !self.bg_black {
                        self.bg_black = blackout();
                    }
                    if self.up {
                        self.tell(C::Lift);
                    }
                } else {
                    if self.bg_black {
                        restore(want.restore.as_ref(), self.speed.get());
                        self.bg_black = false;
                    }
                    self.tell(C::Out);
                }
                return None;
            }
        };
        match self.transition(&mut ipc, want) {
            Ok(next) => next,
            Err(e) => {
                log::debug!("wallpaper-battery: {}: {e}", path.display());
                None
            }
        }
    }

    fn transition(&mut self, ipc: &mut Ipc, want: &mut Want) -> io::Result<Option<Want>> {
        macro_rules! step {
            ($go:expr) => {
                match $go {
                    Go::On => {}
                    Go::Turn(next) => return Ok(Some(next)),
                    Go::Stop => return Ok(None),
                }
            };
        }
        let player = read(ipc)?;
        let plan = plan(&player, self.bg_black, self.up, want.target);
        if plan.is_empty() {
            for cmd in plan.before.iter().chain(&plan.after) {
                step!(self.run(*cmd, ipc, want)?);
            }
            return Ok(None);
        }
        log::info!(
            "wallpaper-battery: to {:?} from speed {:.2}{}{}",
            want.target,
            player.speed,
            if player.paused { ", paused" } else { "" },
            if player.video { "" } else { ", no video" },
        );
        for cmd in &plan.before {
            step!(self.run(*cmd, ipc, want)?);
        }
        let start = Instant::now();
        for s in schedule(&plan.speed) {
            match self.wait(want, start + s.at, None) {
                Wake::Due | Wake::Covered => {}
                Wake::Turn(next) => return Ok(Some(next)),
                Wake::Gone => return Ok(None),
            }
            ipc.set("speed", json!(s.speed))?;
        }
        for cmd in &plan.after {
            step!(self.run(*cmd, ipc, want)?);
        }
        Ok(None)
    }
}

/// The worker: wanted states in, transitions out, one at a time and the
/// newest first; and a new speed given between them.
pub(super) fn worker(path: PathBuf, rx: Receiver<Msg>, curtain: Box<dyn Fn(ToCurtain) + Send>) {
    let mut w = Worker::new(rx, curtain);
    let mut pending: Option<Want> = None;
    loop {
        while let Ok(msg) = w.rx.try_recv() {
            w.note(msg, &mut pending);
        }
        if let Some(mut want) = pending.take() {
            w.target = want.target;
            if let Some(next) = w.settle(&path, &mut want) {
                pending = Some(next);
                continue;
            }
        }
        w.give_speed(&path);
        w.hold();
        match w.rx.recv() {
            Ok(msg) => w.note(msg, &mut pending),
            Err(_) => return,
        }
    }
}
