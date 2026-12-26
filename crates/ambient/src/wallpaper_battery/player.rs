//! The player over its socket: what it does now, and the marks this service keeps
//! on it.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::plan::{EPS, FLOOR, Player, Target, plays_at_base};

/// The player's `user-data` keys this service keeps its own marks under.
const BASE_KEY: &str = "user-data/posture/base-speed";
pub(super) const HELD_KEY: &str = "user-data/posture/held";

/// One connection to mpv's JSON IPC: a line out, lines back until the one
/// that answers it (mpv also sends events on the same socket).
pub(super) struct Ipc {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    pub(super) next: u64,
}

impl Ipc {
    pub(super) fn connect(path: &Path) -> io::Result<Ipc> {
        let stream = UnixStream::connect(path)?;
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        let reader = BufReader::new(stream.try_clone()?);
        Ok(Ipc {
            stream,
            reader,
            next: 1,
        })
    }

    /// mpv's answer: its `data` on success, its error string otherwise.
    fn request(&mut self, command: Value) -> io::Result<Result<Value, String>> {
        let id = self.next;
        self.next += 1;
        writeln!(
            self.stream,
            "{}",
            json!({ "command": command, "request_id": id })
        )?;
        let mut line = String::new();
        loop {
            line.clear();
            if self.reader.read_line(&mut line)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let Ok(reply) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if reply.get("request_id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            return Ok(match reply.get("error").and_then(Value::as_str) {
                Some("success") => Ok(reply.get("data").cloned().unwrap_or(Value::Null)),
                other => Err(other.unwrap_or("no error field").to_string()),
            });
        }
    }

    pub(super) fn get(&mut self, property: &str) -> io::Result<Option<Value>> {
        Ok(self.request(json!(["get_property", property]))?.ok())
    }

    pub(super) fn set(&mut self, property: &str, value: Value) -> io::Result<()> {
        if let Err(e) = self.request(json!(["set_property", property, value]))? {
            log::debug!("wallpaper-battery: {property} = {value}: {e}");
        }
        Ok(())
    }

    /// Whether mpv shows a frame of video: `video-frame-info` is there
    /// exactly while one is displayed, and turns up the moment a returning
    /// track's first frame does (measured: within a refresh of it reaching
    /// the screen), where `vo-configured` and `video-out-params` outlive the
    /// track.
    pub(super) fn shows_frame(&mut self) -> io::Result<bool> {
        Ok(self.get("video-frame-info")?.is_some_and(|v| !v.is_null()))
    }
}

/// The player as it is, its base speed marked on it if it was not yet.
pub(super) fn read(ipc: &mut Ipc) -> io::Result<Player> {
    let number = |v: Option<Value>| v.as_ref().and_then(Value::as_f64);
    let speed = number(ipc.get("speed")?).ok_or_else(|| io::Error::other("no speed"))?;
    let base = match number(ipc.get(BASE_KEY)?) {
        Some(base) => base,
        None if speed > FLOOR + EPS => {
            // Never touched by this service: what it plays at is its base.
            ipc.set(BASE_KEY, json!(speed))?;
            speed
        }
        None => {
            // At the floor with no mark: slowed by something that kept no
            // record (an mpv without user-data). mpv's own default, then.
            log::warn!("wallpaper-battery: player at its floor with no base speed; using 1.0");
            1.0
        }
    };
    let paused = ipc.get("pause")?.and_then(|v| v.as_bool()).unwrap_or(false);
    let held = ipc
        .get(HELD_KEY)?
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let video = ipc.get("vid")? != Some(Value::Bool(false));
    Ok(Player {
        base,
        speed,
        paused,
        held,
        video,
    })
}

/// A new base speed for the player: marked on it, so a pause or black comes
/// back to it, and played at once if it is meant to be playing.
pub(super) fn retune(ipc: &mut Ipc, speed: f64, target: Target) -> io::Result<()> {
    let player = read(ipc)?;
    ipc.set(BASE_KEY, json!(speed))?;
    if plays_at_base(target) && (player.speed - speed).abs() > EPS {
        log::info!("wallpaper-battery: speed {:.2} to {speed:.2}", player.speed);
        ipc.set("speed", json!(speed))?;
    }
    Ok(())
}
