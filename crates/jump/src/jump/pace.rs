//! What a live picture may ask for: the next frame, once an earlier one was
//! painted.
//!
//! Every frame the worker sends carries a [`Permit`], and a view has
//! [`AHEAD`] of them. The picture that paints the frame gives it back
//! ([`Due`]), and only then is another copy asked of the compositor. So the
//! screen is the clock: a picture gets a new frame for every refresh that
//! can show one, never more, and one that is not painted gets none. A
//! hidden panel, a window that covers the pin, a locked session, a screen
//! that is off and a row that is scrolled out all stop the captures the same
//! way, because nothing paints there; no code has to know about each.

use std::cell::RefCell;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Frames of one view on their way or waiting to be painted. One is being
/// painted while the next is copied; with only one, a window that draws on
/// every refresh would be shown on every second.
const AHEAD: u32 = 2;

/// Wakes the worker from another thread: an eventfd it polls.
pub struct Bell(OwnedFd);

impl Bell {
    pub fn new() -> std::io::Result<Arc<Bell>> {
        // SAFETY: a plain syscall; the descriptor it returns is ours alone.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: as above, and it is open.
        Ok(Arc::new(Bell(unsafe { OwnedFd::from_raw_fd(fd) })))
    }

    pub fn ring(&self) {
        let one = 1u64.to_ne_bytes();
        // SAFETY: eight readable bytes. It fails only when the count is
        // full, and then the worker is already woken.
        unsafe { libc::write(self.0.as_raw_fd(), one.as_ptr().cast(), one.len()) };
    }

    /// Take the rings so far.
    pub fn hush(&self) {
        let mut count = [0u8; 8];
        // SAFETY: eight writable bytes; without a ring it returns at once.
        unsafe { libc::read(self.0.as_raw_fd(), count.as_mut_ptr().cast(), count.len()) };
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

/// One view's permits, on the worker's side.
pub struct Gate {
    out: AtomicU32,
    /// The worker found none left and waits for the bell.
    starved: AtomicBool,
    bell: Arc<Bell>,
}

impl Gate {
    pub fn new(bell: Arc<Bell>) -> Arc<Gate> {
        Arc::new(Gate {
            out: AtomicU32::new(0),
            starved: AtomicBool::new(false),
            bell,
        })
    }

    /// Whether a permit is left. When none is, the next one given back
    /// rings the bell.
    pub fn open(&self) -> bool {
        if self.out.load(Ordering::SeqCst) < AHEAD {
            return true;
        }
        self.starved.store(true, Ordering::SeqCst);
        // One may have come back between the two.
        self.out.load(Ordering::SeqCst) < AHEAD
    }

    /// One permit, for the frame about to be sent. Only the worker takes
    /// them, so what [`Self::open`] said still holds here.
    pub fn take(self: &Arc<Self>) -> Permit {
        self.out.fetch_add(1, Ordering::SeqCst);
        Permit(self.clone())
    }
}

/// Dropped, it lets the worker ask for one more frame.
pub struct Permit(Arc<Gate>);

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.out.fetch_sub(1, Ordering::SeqCst);
        if self.0.starved.swap(false, Ordering::SeqCst) {
            self.0.bell.ring();
        }
    }
}

/// The permits of a frame that several pictures show: the first of them to
/// paint it gives them back. A picture keeps every one it got until it
/// paints, also those of frames it never showed, or a hidden one would be
/// sent frames as fast as it can throw them away.
#[derive(Clone, Default)]
pub struct Due(Rc<RefCell<Vec<Permit>>>);

impl Due {
    pub fn new(permits: Vec<Permit>) -> Due {
        Due(Rc::new(RefCell::new(permits)))
    }

    pub fn painted(&self) {
        // Out of the cell first: a permit's drop reaches other code.
        let permits = std::mem::take(&mut *self.0.borrow_mut());
        drop(permits);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rung(bell: &Bell) -> bool {
        let mut fd = libc::pollfd {
            fd: bell.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one initialised pollfd, and no wait.
        let n = unsafe { libc::poll(&mut fd, 1, 0) };
        bell.hush();
        n > 0
    }

    #[test]
    fn a_view_that_is_not_painted_is_sent_two_frames_and_no_more() {
        let bell = Bell::new().unwrap();
        let gate = Gate::new(bell.clone());
        let pictures = [(); 2].map(|()| {
            assert!(gate.open());
            Due::new(vec![gate.take()])
        });
        assert!(!gate.open());
        assert!(!rung(&bell));
        // Painted by one of the pictures that show it: room again, and the
        // worker hears of it once.
        let other = pictures[0].clone();
        pictures[0].painted();
        assert!(rung(&bell) && gate.open());
        other.painted();
        assert!(!rung(&bell), "it gave nothing more back");
    }

    #[test]
    fn a_permit_given_back_rings_only_for_a_worker_that_waits() {
        let bell = Bell::new().unwrap();
        let gate = Gate::new(bell.clone());
        // The normal run: painted before the next is asked for.
        for _ in 0..5 {
            assert!(gate.open());
            drop(gate.take());
        }
        assert!(!rung(&bell));
    }
}
