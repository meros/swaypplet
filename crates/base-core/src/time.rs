//! Aiming a timer at a minute boundary, and the local time of day.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Past the boundary by this much, so whatever reads the clock when the
/// timer fires already sees the new minute.
const PAST: Duration = Duration::from_millis(50);

/// How long until `since` reaches its next whole minute, plus a margin
/// past it. `since` is any count that turns over each minute: the time
/// since the Unix epoch for the clock's minute (see [`now`]), or an age
/// for the minute an age label changes. Exactly on a boundary is a whole
/// minute away: the label for that minute is already up.
pub fn until_next_minute(since: Duration) -> Duration {
    const MINUTE: u128 = 60_000_000_000;
    let into = (since.as_nanos() % MINUTE) as u64;
    Duration::from_nanos(MINUTE as u64 - into) + PAST
}

/// The wall clock as time since the Unix epoch, zero before it. Local time
/// turns over its minutes at the same instants, since every zone's offset
/// is whole minutes.
pub fn now() -> Duration {
    since_epoch(SystemTime::now())
}

/// `at` as time since the Unix epoch, zero before it.
pub fn since_epoch(at: SystemTime) -> Duration {
    at.duration_since(UNIX_EPOCH).unwrap_or_default()
}

unsafe extern "C" {
    /// time.h; the libc crate does not declare it for Linux.
    fn tzset();
}

/// The local time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// The local time of day now; `None` on a clock the platform cannot read.
/// libc, so the settings schema needs no GLib for it.
pub fn local() -> Option<TimeOfDay> {
    let secs = libc::time_t::try_from(now().as_secs()).ok()?;
    // SAFETY: tzset takes nothing and locks inside libc; localtime_r reads
    // `secs` and writes the `tm` it is given, both alive here. tzset first,
    // because localtime_r alone keeps the zone of its first call.
    let tm = unsafe {
        tzset();
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return None;
        }
        tm
    };
    Some(TimeOfDay {
        hour: tm.tm_hour as u8,
        minute: tm.tm_min as u8,
        second: tm.tm_sec as u8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_lands_just_past_the_next_minute() {
        let at = |ms: u64| until_next_minute(Duration::from_millis(ms));
        assert_eq!(at(0), Duration::from_millis(60_050));
        assert_eq!(at(10_500), Duration::from_millis(49_550));
        assert_eq!(at(59_999), Duration::from_millis(51));
        assert_eq!(at(120_000), Duration::from_millis(60_050));
        // A clock reading in 2026, well past what an f64 of seconds keeps.
        assert_eq!(
            until_next_minute(Duration::from_secs(1_793_400_000 + 45)),
            Duration::from_millis(15_050)
        );
    }

    #[test]
    fn the_local_time_is_glibs() {
        let of = |t: glib::DateTime| (t.hour() as u8, t.minute() as u8, t.second() as u8);
        // A second can turn between two reads, not between all three.
        let found = (0..3).any(|_| {
            let ours = local().map(|t| (t.hour, t.minute, t.second));
            ours == glib::DateTime::now_local().ok().map(of)
        });
        assert!(found);
    }

    #[test]
    fn before_the_epoch_is_zero() {
        assert_eq!(
            since_epoch(UNIX_EPOCH - Duration::from_secs(5)),
            Duration::ZERO
        );
        assert_eq!(
            since_epoch(UNIX_EPOCH + Duration::from_secs(5)),
            Duration::from_secs(5)
        );
    }
}
