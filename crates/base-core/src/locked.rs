//! Whether the session is locked, from logind's LockedHint, on the GTK
//! thread.
//!
//! The lock runs in its own process; logind is where it says so. Followed
//! as a property stream ([`crate::logind::watch_locked_hint`]), not polled.
//! A locked session shows nobody the panel, so whatever only feeds what the
//! panel draws stops with the lock and starts again with the unlock: the
//! PipeWire monitor behind the capture marks, the bar's slow polls. The
//! theme reads it too, to time a sun-driven mode switch for when nobody is
//! looking.
//!
//! One follower per process, started by the first caller of [`follow`].
//! Without the bus nothing is ever said, and the session counts as
//! unlocked, which is what every caller did before it asked.

use std::cell::Cell;

use crate::service::{Changes, Subscription};

thread_local! {
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static FOLLOWING: Cell<bool> = const { Cell::new(false) };
    /// Called on the GTK thread when LockedHint moves.
    static ON_CHANGE: Changes = Changes::new();
}

/// Start following LockedHint, for as long as this process lives. Later
/// calls do nothing.
pub fn follow() {
    if FOLLOWING.with(|f| f.replace(true)) {
        return;
    }
    let rx = crate::logind::watch_locked_hint();
    glib::spawn_future_local(async move {
        while let Ok(locked) = rx.recv().await {
            set(locked);
        }
    });
}

/// Whether the session is locked now, as far as logind has said.
pub fn is_locked() -> bool {
    LOCKED.with(Cell::get)
}

/// Run `cb` whenever the lock state changes, until the subscription drops.
pub fn subscribe(cb: impl Fn() + 'static) -> Subscription {
    ON_CHANGE.with(|c| c.subscribe(cb))
}

/// Run `cb` with `owner` whenever the lock state changes, for as long as
/// `owner` lives: held weakly, and the slot goes when it is finalized.
pub fn watch<O: glib::prelude::IsA<glib::Object>>(owner: &O, cb: impl Fn(&O) + 'static) {
    ON_CHANGE.with(|c| c.watch(owner, cb));
}

/// Run `cb` whenever the lock state changes, for the rest of the process.
pub fn on_change(cb: impl Fn() + 'static) {
    ON_CHANGE.with(|c| c.forever(cb));
}

/// Record a lock state and tell the subscribers when it moved. What the
/// follower calls; tests call it to stand in for logind.
pub fn set(locked: bool) {
    if LOCKED.with(|l| l.replace(locked)) != locked {
        ON_CHANGE.with(Changes::fire);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn a_change_fires_once_and_a_repeat_does_not() {
        let fired = Rc::new(Cell::new(0));
        let f = fired.clone();
        let sub = subscribe(move || f.set(f.get() + 1));
        set(true);
        set(true);
        assert!(is_locked());
        set(false);
        assert_eq!(fired.get(), 2);
        drop(sub);
        set(true);
        assert_eq!(fired.get(), 2);
        set(false);
    }
}
