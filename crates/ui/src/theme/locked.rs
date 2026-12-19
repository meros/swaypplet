//! Whether the session is locked: `swaypplet_base_core::locked`, which follows
//! logind's LockedHint for the whole process. The theme reads it to time a
//! sun-driven mode switch for when nobody is looking
//! (docs/design-system.md §2.1).

/// Run `cb` whenever the lock state changes, for the rest of the process:
/// a sun switch waits for the lock, so the lock is one of the theme's
/// triggers.
pub(super) fn on_change(cb: impl Fn() + 'static) {
    swaypplet_base_core::locked::on_change(cb);
}

pub(super) fn is_locked() -> bool {
    swaypplet_base_core::locked::is_locked()
}

/// Start following LockedHint, for as long as this process lives.
pub(super) fn follow() {
    swaypplet_base_core::locked::follow();
}
