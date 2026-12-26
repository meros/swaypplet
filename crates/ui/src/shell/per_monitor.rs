//! One of something per output, following hotplug.
//!
//! A layer surface is bound to its `wl_output`: it cannot be moved to another
//! one, so a surface that belongs on every screen (the bar, the OSD, the
//! keybinding sheet) is built per monitor, and a monitor that leaves takes
//! its surface with it. [`PerMonitor`] is that reconciliation, written once:
//! drop the entry of a monitor that went away, build one for a monitor that
//! arrived, leave the rest alone.
//!
//! Dropping an entry is its teardown, so an entry that owns a
//! [`Surface`](super::Surface) needs nothing else to leave cleanly.
//!
//! [`once_named`](PerMonitor::once_named) holds a monitor back until its
//! output has said its name, for a surface that reads the connector when it
//! is built (the bar shows the workspaces of its own output).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use gtk4::{gdk, gio};

type Build<T> = Box<dyn Fn(&gdk::Monitor) -> T>;

pub struct PerMonitor<T> {
    entries: RefCell<Vec<(gdk::Monitor, T)>>,
    build: RefCell<Option<Build<T>>>,
    after: RefCell<Option<Box<dyn Fn()>>>,
    once_named: Cell<bool>,
    /// Monitors seen without a connector yet, each waiting on its
    /// `notify::connector`.
    unnamed: RefCell<Vec<gdk::Monitor>>,
    me: RefCell<Weak<Self>>,
}

impl<T: 'static> PerMonitor<T> {
    /// An empty set, following nothing yet: [`watch`](Self::watch) starts it.
    /// Split in two so an owner can hand the build closure a weak handle to
    /// itself.
    pub fn new() -> Rc<Self> {
        Rc::new(PerMonitor {
            entries: RefCell::new(Vec::new()),
            build: RefCell::new(None),
            after: RefCell::new(None),
            once_named: Cell::new(false),
            unnamed: RefCell::new(Vec::new()),
            me: RefCell::new(Weak::new()),
        })
    }

    /// Build a monitor's entry only once it has a connector. Set it before
    /// [`watch`](Self::watch).
    pub fn once_named(&self) {
        self.once_named.set(true);
    }

    /// Run `f` after every reconciliation that added or dropped an entry
    /// (the greeter moves keyboard focus to a card that still exists). Set it
    /// before [`watch`](Self::watch) to have it run for the first one too.
    pub fn after_change(&self, f: impl Fn() + 'static) {
        *self.after.borrow_mut() = Some(Box::new(f));
    }

    /// Build an entry for every monitor now, and keep doing so as monitors
    /// come and go. `build` runs with nothing borrowed, so it may read this
    /// set (to copy what the others show, say).
    pub fn watch(self: &Rc<Self>, build: impl Fn(&gdk::Monitor) -> T + 'static) {
        *self.build.borrow_mut() = Some(Box::new(build));
        *self.me.borrow_mut() = Rc::downgrade(self);
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitors = display.monitors();
        // Weak: the monitor list lives for the display, and a strong
        // capture would keep the set, and every surface in it, alive with it.
        let weak: Weak<Self> = Rc::downgrade(self);
        monitors.connect_items_changed(move |monitors, _, _, _| {
            if let Some(this) = weak.upgrade() {
                this.sync(monitors);
            }
        });
        self.sync(&monitors);
    }

    fn sync(&self, monitors: &gio::ListModel) {
        let all: Vec<gdk::Monitor> = monitors
            .iter::<gdk::Monitor>()
            .filter_map(Result::ok)
            .collect();
        // GDK lists a monitor before its output has said its name; one held
        // back for it is built when the name arrives.
        let current: Vec<gdk::Monitor> = if self.once_named.get() {
            let (named, unnamed): (Vec<_>, Vec<_>) =
                all.into_iter().partition(|m| m.connector().is_some());
            for m in &unnamed {
                self.build_when_named(m);
            }
            named
        } else {
            all
        };

        // Taken out before they drop: an entry's teardown may call back into
        // GTK, and GTK back into this set.
        let gone: Vec<(gdk::Monitor, T)> = {
            let mut entries = self.entries.borrow_mut();
            let (keep, gone) = std::mem::take(&mut *entries)
                .into_iter()
                .partition(|(m, _)| current.contains(m));
            *entries = keep;
            gone
        };
        let mut changed = !gone.is_empty();
        drop(gone);

        for monitor in current {
            if self.entries.borrow().iter().any(|(m, _)| *m == monitor) {
                continue;
            }
            let entry = {
                let build = self.build.borrow();
                let Some(build) = build.as_ref() else { return };
                build(&monitor)
            };
            self.entries.borrow_mut().push((monitor, entry));
            changed = true;
        }
        if changed && let Some(after) = &*self.after.borrow() {
            after();
        }
    }

    /// Reconcile once `monitor` has a connector.
    fn build_when_named(&self, monitor: &gdk::Monitor) {
        if self.unnamed.borrow().contains(monitor) {
            return;
        }
        self.unnamed.borrow_mut().push(monitor.clone());
        let weak = self.me.borrow().clone();
        monitor.connect_connector_notify(move |m| {
            if let Some(this) = weak.upgrade() {
                this.unnamed.borrow_mut().retain(|u| u != m);
                if let Some(display) = gdk::Display::default() {
                    this.sync(&display.monitors());
                }
            }
        });
    }

    /// Visit every entry.
    pub fn for_each(&self, mut f: impl FnMut(&T)) {
        for (_, entry) in self.entries.borrow().iter() {
            f(entry);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.borrow().is_empty()
    }
}
