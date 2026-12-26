//! One averaged frame for every picture that shows the same thing.
//!
//! The worker copies each window once, however many views it has
//! (`live.rs`). Here the pictures that show the same piece of it at the same
//! size, a pin and the bar's peek of the same workspace say, share one view,
//! and each frame of it becomes one texture.
//!
//! A subscription is a [`Feed`]. Dropping the last one of a view drops the
//! view, which ends its frames; nothing here ticks.
//!
//! Frames coalesce. The worker queues them as they come; the main thread,
//! on each wake, takes everything queued and shows only the newest frame
//! of each view. A main thread that fell behind (a long layout, a busy
//! animation) then catches up in one step instead of turning a backlog of
//! stale frames into textures it throws away.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gtk4::glib;

use super::card::{self, Live};
use super::live::{self, Want};
use super::pace::Due;
use posture_ui::window_view;

/// A view and the pictures that share it, by subscription id. Generic over
/// the view so the bookkeeping is a unit test without a compositor.
struct Entry<V> {
    view: V,
    subscribers: Vec<(u64, Weak<RefCell<Live>>)>,
}

/// Every running view, by [`key`].
struct Hub<V> {
    entries: HashMap<String, Entry<V>>,
}

impl<V> Default for Hub<V> {
    fn default() -> Self {
        Hub {
            entries: HashMap::new(),
        }
    }
}

impl<V> Hub<V> {
    /// Add subscriber `id` to `key`, whose view `start` makes when none
    /// runs.
    fn join(&mut self, key: &str, id: u64, live: Weak<RefCell<Live>>, start: impl FnOnce() -> V) {
        self.entries
            .entry(key.to_string())
            .or_insert_with(|| Entry {
                view: start(),
                subscribers: Vec::new(),
            })
            .subscribers
            .push((id, live));
    }

    /// Take subscriber `id` off `key`. The view comes back, for the caller
    /// to drop, when that was its last subscriber.
    fn leave(&mut self, key: &str, id: u64) -> Option<V> {
        let entry = self.entries.get_mut(key)?;
        entry.subscribers.retain(|(sub, _)| *sub != id);
        if entry.subscribers.is_empty() {
            self.entries.remove(key).map(|e| e.view)
        } else {
            None
        }
    }

    /// The pictures still alive of the view that `is` picks.
    fn subscribers(&self, is: impl Fn(&V) -> bool) -> Vec<Rc<RefCell<Live>>> {
        self.entries
            .values()
            .filter(|e| is(&e.view))
            .flat_map(|e| &e.subscribers)
            .filter_map(|(_, w)| w.upgrade())
            .collect()
    }
}

thread_local! {
    static HUB: RefCell<Hub<live::View>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// Where every view here sends its frames: one queue, so one wake of
    /// the main thread takes whatever is ready of all of them.
    static FRAMES: async_channel::Sender<live::Frame> = {
        let (tx, rx) = async_channel::unbounded::<live::Frame>();
        glib::spawn_future_local(async move {
            while let Ok(first) = rx.recv().await {
                for frame in newest(first, &rx) {
                    fan_out(frame);
                }
            }
        });
        tx
    };
}

/// A picture's share of its windows' views. Drop it to stop its frames.
pub struct Feed {
    keys: Vec<String>,
    id: u64,
    /// What the compositor draws itself; then nothing is captured, and
    /// `keys` is empty.
    drawn: Vec<window_view::View>,
    /// The [`window_view::generation`] it was made in.
    made_in: Option<u32>,
}

impl Feed {
    /// Whether the compositor draws the windows. Such a feed costs nothing
    /// while its picture is hidden, and need not be stopped for that.
    pub fn is_drawn_by_compositor(&self) -> bool {
        !self.drawn.is_empty()
    }

    /// Whether it is still the best there is. Not when the compositor was
    /// replaced by one that draws windows, or by one that does not: then ask
    /// again, [`show`] finds what there is now.
    pub fn is_current(&self) -> bool {
        self.made_in == window_view::generation()
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        if self.keys.is_empty() {
            log::info!(target: "posture::feed", "leave {} drawn", self.drawn.len());
            return;
        }
        // The views leave the map before they are dropped, so their Drop
        // never runs inside a borrow of the map.
        let gone: Vec<_> = HUB.with(|h| {
            let mut hub = h.borrow_mut();
            (self.keys.iter())
                .filter_map(|key| hub.leave(key, self.id))
                .collect()
        });
        log::info!(target: "posture::feed", "leave {:?} last={}", self.keys, gone.len());
        drop(gone);
    }
}

/// A view's identity: its window with the piece and the size.
fn key(want: &Want) -> String {
    format!("{}|{:?}|{:?}", want.id, want.crop, want.size)
}

/// Show the windows of `live`'s pictures live, or `piece` of them (with the
/// size of the window): drawn by the compositor where it can
/// (`posture_ui::window_view`), captured where it cannot. `scale` is the
/// device pixels to one of GTK's.
///
/// Only for pictures with nothing of ours over them, outside of a list that
/// scrolls: the compositor draws above all we paint.
pub fn show(
    live: &Rc<RefCell<Live>>,
    piece: Option<(live::Crop, (i32, i32))>,
    scale: f64,
) -> Option<Feed> {
    if let Some(drawn) = live.borrow().draw_by_compositor(piece) {
        log::info!(target: "posture::feed", "join {} drawn", drawn.len());
        return Some(Feed {
            keys: Vec::new(),
            id: 0,
            drawn,
            made_in: window_view::generation(),
        });
    }
    let wants = live.borrow().wants(piece.map(|(crop, _)| crop), scale);
    subscribe(wants, live)
}

/// Feed `live`'s pictures from a capture of `wants`: every picture each
/// window draws. `None` when there is nothing to capture.
pub fn subscribe(wants: Vec<Want>, live: &Rc<RefCell<Live>>) -> Option<Feed> {
    if wants.is_empty() {
        return None;
    }
    let id = NEXT.with(|n| {
        let v = n.get();
        n.set(v + 1);
        v
    });
    let frames = FRAMES.with(Clone::clone);
    let keys: Vec<String> = HUB.with(|h| {
        let mut hub = h.borrow_mut();
        (wants.into_iter())
            .map(|want| {
                let key = key(&want);
                hub.join(&key, id, Rc::downgrade(live), || {
                    live::View::start(want, frames.clone())
                });
                key
            })
            .collect()
    });
    log::info!(target: "posture::feed", "join {keys:?}");
    Some(Feed {
        keys,
        id,
        drawn: Vec::new(),
        made_in: window_view::generation(),
    })
}

/// A frame, by the view it is of.
trait Keyed {
    fn view(&self) -> u64;
    /// Take over what `older`, which it replaces unshown, still holds.
    fn replaces(&mut self, older: Self);
}

impl Keyed for live::Frame {
    fn view(&self) -> u64 {
        self.view
    }

    /// Its permits: it was not painted either, so they are not given back.
    fn replaces(&mut self, mut older: Self) {
        self.permits.append(&mut older.permits);
    }
}

/// `first` and everything queued behind it, keeping each view's newest
/// frame only, in the order the views first appeared. A frame replaced
/// here is dropped, and its GPU buffer goes back to the worker at once.
fn newest<F: Keyed>(first: F, rx: &async_channel::Receiver<F>) -> Vec<F> {
    let mut frames = vec![first];
    while let Ok(frame) = rx.try_recv() {
        match frames.iter_mut().find(|f| f.view() == frame.view()) {
            Some(slot) => {
                let older = std::mem::replace(slot, frame);
                slot.replaces(older);
            }
            None => frames.push(frame),
        }
    }
    frames
}

/// One frame to every picture of its view, as one texture.
fn fan_out(mut frame: live::Frame) {
    let view = frame.view;
    let subscribers = HUB.with(|h| h.borrow().subscribers(|v| v.number() == view));
    if subscribers.is_empty() {
        return;
    }
    // One line per frame shown, for dev/live-bench.sh to count.
    log::debug!(target: "posture::feed", "frame {} {}x{}", frame.id, frame.width, frame.height);
    let due = Due::new(std::mem::take(&mut frame.permits));
    let Some((id, texture)) = card::remember(frame) else {
        return;
    };
    for live in subscribers {
        live.borrow().show_due(&id, &texture, &due);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_the_window_its_piece_and_the_size() {
        let want = |id: &str, crop: Option<live::Crop>, w: u32| Want {
            id: id.to_string(),
            crop,
            size: (w, w),
        };
        let a = key(&want("x", None, 400));
        assert_eq!(a, key(&want("x", None, 400)));
        assert_ne!(a, key(&want("y", None, 400)));
        assert_ne!(a, key(&want("x", None, 200)));
        assert_ne!(a, key(&want("x", Some((0.0, 0.0, 0.5, 0.5)), 400)));
    }

    /// A stand-in view: which one it is.
    type Hub = super::Hub<u32>;

    #[test]
    fn a_pin_keeps_its_view_when_the_peek_of_it_closes() {
        let (pin, peek) = (
            Rc::<RefCell<Live>>::default(),
            Rc::<RefCell<Live>>::default(),
        );
        let mut hub = Hub::default();
        hub.join("ws", 0, Rc::downgrade(&pin), || 1);
        hub.join("ws", 1, Rc::downgrade(&peek), || unreachable!());
        assert_eq!(hub.subscribers(|v| *v == 1).len(), 2);
        // The peek closes: nothing stops.
        assert_eq!(hub.leave("ws", 1), None);
        assert_eq!(hub.subscribers(|v| *v == 1).len(), 1);
        // Leaving twice changes nothing.
        assert_eq!(hub.leave("ws", 1), None);
        // The pin hides: its view comes back to be dropped.
        assert_eq!(hub.leave("ws", 0), Some(1));
        assert!(hub.subscribers(|_| true).is_empty());
        // Shown again: a new view starts.
        hub.join("ws", 2, Rc::downgrade(&pin), || 2);
        assert_eq!(hub.leave("ws", 2), Some(2));
    }

    #[test]
    fn a_dropped_picture_gets_no_frames() {
        let gone = Rc::<RefCell<Live>>::default();
        let mut hub = Hub::default();
        hub.join("ws", 0, Rc::downgrade(&gone), || 1);
        drop(gone);
        assert!(hub.subscribers(|_| true).is_empty());
    }

    struct Frame(u64, Vec<u32>);

    impl Keyed for Frame {
        fn view(&self) -> u64 {
            self.0
        }
        fn replaces(&mut self, mut older: Self) {
            self.1.append(&mut older.1);
        }
    }

    #[test]
    fn a_backlog_keeps_each_views_newest_frame_and_every_permit() {
        let (tx, rx) = async_channel::unbounded();
        for (view, n) in [(2, 2), (1, 3), (2, 4), (1, 5)] {
            tx.try_send(Frame(view, vec![n])).unwrap();
        }
        let got = newest(Frame(1, vec![1]), &rx);
        let got: Vec<(u64, &[u32])> = got.iter().map(|f| (f.0, f.1.as_slice())).collect();
        assert_eq!(got, [(1, &[5, 3, 1][..]), (2, &[4, 2][..])]);
        assert!(rx.try_recv().is_err());
    }
}
