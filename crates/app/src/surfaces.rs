//! The Helm and settings, and how long each stays built.
//!
//! The Helm is built once, shortly after startup ([`Surfaces::prewarm`]),
//! and kept for the life of the process: it is the surface behind the one
//! key, and its open must never pay for a build. dev/frame-bench.sh, key to
//! first painted frame: an open that had to build it (what every open
//! after 45 s closed was) took 100-138 ms, a kept one takes 5-10 ms. Kept,
//! it costs 8-12 MB of PSS at rest (47-52 MB without it, 59-60 MB with
//! it, fresh processes). It does nothing while hidden: no timer of its
//! own, and its lists follow the stores they show by signal (the bench's
//! `hidden` step: 0 frames and 1-5 wakeups in 5 s, as before).
//!
//! Settings (about 4 000 widgets, open a few minutes a week) is built when
//! it opens and dropped once it has stayed closed for [`grace`]; closing
//! and opening again at once finds it as it was left. Past the grace the
//! tree goes (`Surface::teardown`) and the next open builds a new one.
//!
//! `POSTURE_DROP_AFTER_MS` drops the Helm too, after that long closed:
//! the leak soak sets it so that every open is a fresh build.
//!
//! The services they read are started once, here, and handed to every
//! build (`HelmServices`): the surfaces come and go, the bus connections
//! and threads do not.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk4::glib;
use gtk4::prelude::*;

use posture_notifyd::store::NotificationStore;
use posture_panel::{HelmServices, Panel};
use posture_settings::Open;
use posture_settings::window::SettingsWindow;

/// `POSTURE_DROP_AFTER_MS`, when it is set: the leak soak's.
fn drop_after_env() -> Option<Duration> {
    std::env::var("POSTURE_DROP_AFTER_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
}

/// How long a closed settings window is kept before it is dropped.
pub(crate) fn grace() -> Duration {
    drop_after_env().unwrap_or(Duration::from_millis(45_000))
}

/// How long a closed `which` is kept before it is dropped; `None` keeps it
/// for the life of the process.
fn drop_after(which: Which) -> Option<Duration> {
    match which {
        Which::Panel => drop_after_env(),
        Which::Settings => Some(grace()),
    }
}

/// How long after the first activation the Helm is built, when nothing has
/// opened it yet: past the bar's and the other surfaces' first frames.
const PREWARM_AFTER: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug)]
enum Which {
    Panel,
    Settings,
}

pub(crate) struct Surfaces {
    app: gtk4::Application,
    store: Rc<RefCell<NotificationStore>>,
    services: HelmServices,
    panel: RefCell<Option<Rc<Panel>>>,
    settings: RefCell<Option<Rc<SettingsWindow>>>,
    /// Bumped on every hide; a release timer from an older hide does
    /// nothing.
    panel_hides: Cell<u64>,
    settings_hides: Cell<u64>,
    /// When the Helm was last asked for while it was not shown: its open
    /// is timed from there to its first painted frame.
    asked: Cell<Option<Instant>>,
    me: Weak<Surfaces>,
}

impl Surfaces {
    pub(crate) fn new(
        app: &gtk4::Application,
        store: Rc<RefCell<NotificationStore>>,
        services: HelmServices,
    ) -> Rc<Self> {
        Rc::new_cyclic(|me| Surfaces {
            app: app.clone(),
            store,
            services,
            panel: RefCell::default(),
            settings: RefCell::default(),
            panel_hides: Cell::new(0),
            settings_hides: Cell::new(0),
            asked: Cell::new(None),
            me: me.clone(),
        })
    }

    /// The Helm, built if it is not.
    pub(crate) fn panel(&self) -> Rc<Panel> {
        let asked = Instant::now();
        let panel = match self.panel_if_built() {
            Some(panel) => panel,
            None => self.build_and_keep_panel(),
        };
        if !panel.is_shown() {
            self.asked.set(Some(asked));
        }
        panel
    }

    /// Build the Helm now, if nothing has, so that its first open finds it
    /// built: called once, after the first activation. A low-priority
    /// timeout, so the bar's first frames go first.
    pub(crate) fn prewarm(&self) {
        let me = self.me.clone();
        glib::timeout_add_local_full(PREWARM_AFTER, glib::Priority::LOW, move || {
            if let Some(me) = me.upgrade()
                && me.panel_if_built().is_none()
            {
                let panel = me.build_and_keep_panel();
                warm(&panel);
            }
            glib::ControlFlow::Break
        });
    }

    fn build_and_keep_panel(&self) -> Rc<Panel> {
        let started = Instant::now();
        let panel = Rc::new(self.build_panel());
        log::info!(
            target: "posture::metrics",
            "surfaces: built the Helm in {} ms",
            started.elapsed().as_millis()
        );
        *self.panel.borrow_mut() = Some(panel.clone());
        if drop_after(Which::Panel).is_some() {
            self.on_next_hide(Which::Panel);
        }
        panel
    }

    /// The Helm, if it is built: for what only updates it.
    pub(crate) fn panel_if_built(&self) -> Option<Rc<Panel>> {
        self.panel.borrow().clone()
    }

    /// Settings, built if it is not.
    pub(crate) fn settings(&self) -> Rc<SettingsWindow> {
        if let Some(settings) = self.settings_if_built() {
            return settings;
        }
        let started = Instant::now();
        let settings = self.build_settings();
        log::info!(
            "surfaces: built settings in {} ms",
            started.elapsed().as_millis()
        );
        *self.settings.borrow_mut() = Some(settings.clone());
        self.on_next_hide(Which::Settings);
        settings
    }

    pub(crate) fn settings_if_built(&self) -> Option<Rc<SettingsWindow>> {
        self.settings.borrow().clone()
    }

    /// The Helm's key: it closes settings when settings is what is open
    /// (one key, one surface to put away), else shows or hides the Helm.
    pub(crate) fn toggle_panel(&self) {
        match self.settings_if_built().filter(|s| s.is_shown()) {
            Some(settings) => settings.hide(),
            None => self.panel().toggle(),
        }
    }

    /// The launcher's key: it shows or hides the Helm, which opens on its
    /// search. Open settings are put away by the Helm as it maps.
    pub(crate) fn toggle_search(&self) {
        self.panel().toggle();
    }

    /// Settings on `open`, the Helm put away first.
    pub(crate) fn open_settings(&self, open: Open) {
        if let Some(panel) = self.panel_if_built() {
            panel.hide();
        }
        self.settings().open(open);
    }

    fn build_panel(&self) -> Panel {
        let on_settings: posture_panel::OnSettings = {
            let me = self.me.clone();
            Rc::new(move |open| {
                if let Some(me) = me.upgrade() {
                    me.open_settings(open);
                }
            })
        };
        let panel = Panel::new(
            crate::panel_surface(&self.app),
            self.store.clone(),
            &self.services,
            on_settings,
        );
        {
            // Never both: the Helm opened by any door (the bar's start
            // button, a notification's card, a page from settings' search)
            // puts settings away, so two surfaces never hold the keyboard.
            let me = self.me.clone();
            panel.window().connect_map(move |window| {
                let Some(me) = me.upgrade() else { return };
                if let Some(settings) = me.settings_if_built() {
                    settings.hide();
                }
                if let Some(asked) = me.asked.take() {
                    log_first_frame(window, asked);
                }
            });
        }
        panel
    }

    fn build_settings(&self) -> Rc<SettingsWindow> {
        let settings = SettingsWindow::new(&self.app);
        {
            // A Helm page among settings' search hits: the Helm, on it.
            let me = self.me.clone();
            settings.set_on_page(move |prefix| {
                let Some(me) = me.upgrade() else { return };
                if let Some(settings) = me.settings_if_built() {
                    settings.hide();
                }
                let prefix = prefix.to_string();
                let me = Rc::downgrade(&me);
                // After the hide has let go of the keyboard.
                glib::idle_add_local_once(move || {
                    if let Some(me) = me.upgrade() {
                        me.panel().open_page(&prefix);
                    }
                });
            });
        }
        settings
    }

    /// Start the grace period when `which` next finishes hiding. The hook
    /// runs once (`Reveal::connect_hidden`), so it arms the next one.
    fn on_next_hide(&self, which: Which) {
        let me = self.me.clone();
        let hook = move || {
            if let Some(me) = me.upgrade() {
                me.release_later(which);
                me.on_next_hide(which);
            }
        };
        match which {
            Which::Panel => {
                if let Some(panel) = self.panel_if_built() {
                    panel.connect_hidden(hook);
                }
            }
            Which::Settings => {
                if let Some(settings) = self.settings_if_built() {
                    settings.connect_hidden(hook);
                }
            }
        }
    }

    /// Drop `which` once it has stayed closed for [`drop_after`].
    fn release_later(&self, which: Which) {
        let hides = match which {
            Which::Panel => &self.panel_hides,
            Which::Settings => &self.settings_hides,
        };
        let hide = hides.get() + 1;
        hides.set(hide);
        let Some(after) = drop_after(which) else {
            return;
        };
        let me = self.me.clone();
        glib::timeout_add_local_once(after, move || {
            if let Some(me) = me.upgrade() {
                me.release(which, hide);
            }
        });
    }

    fn release(&self, which: Which, hide: u64) {
        // Taken under the borrow, dropped after it: the teardown runs GTK
        // code that may come back here.
        let gone: Option<Box<dyn std::any::Any>> = match which {
            Which::Panel => {
                let shown = self.panel.borrow().as_ref().is_none_or(|p| p.is_shown());
                if self.panel_hides.get() != hide || shown {
                    return;
                }
                self.panel.borrow_mut().take().map(|p| Box::new(p) as _)
            }
            Which::Settings => {
                let shown = self.settings.borrow().as_ref().is_none_or(|s| s.is_shown());
                if self.settings_hides.get() != hide || shown {
                    return;
                }
                self.settings.borrow_mut().take().map(|s| Box::new(s) as _)
            }
        };
        let dropped = gone.is_some();
        drop(gone);
        if dropped {
            log::info!("surfaces: dropped the closed {which:?}");
            // What the tree freed lies scattered through the heap, and
            // stays resident until it is given back.
            posture_base_core::process_tune::trim_soon();
        }
    }
}

/// Log how long the Helm took from being asked for to its first painted
/// frame once mapped: the open as the eye sees it, build included when
/// there was one. dev/frame-bench.sh reads these lines.
fn log_first_frame(window: &gtk4::Window, asked: Instant) {
    let Some(clock) = window.frame_clock() else {
        return;
    };
    let handler: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
    let id = {
        let handler = handler.clone();
        clock.connect_after_paint(move |clock| {
            log::info!(
                target: "posture::metrics",
                "helm: open to first frame {} ms",
                asked.elapsed().as_millis()
            );
            // The wall clock, for dev/frame-bench.sh's `keys` step, which
            // times from the key it typed and not from the ask.
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            log::info!(target: "posture::metrics", "helm: first frame painted at {at}");
            if let Some(id) = handler.take() {
                clock.disconnect(id);
            }
        })
    };
    handler.set(Some(id));
}

/// What the Helm's first show would do before it can draw, done now while
/// nothing waits on it: realize the window (its `wl_surface` and the
/// renderer behind it; no layer role is given and nothing maps until the
/// show) and resolve the style and size of every widget in it. 60-125 ms
/// here takes the first open from 236-302 ms to 76-102 ms in the bench;
/// later opens are 5-10 ms. What is left is the first map's own frame (the
/// renderer's first uploads): an off-screen render cannot reach it, since
/// GTK draws nothing for an unmapped widget.
fn warm(panel: &Panel) {
    let started = Instant::now();
    let window = panel.window();
    if !window.is_realized() {
        gtk4::prelude::WidgetExt::realize(window);
    }
    let (_, w, _, _) = window.measure(gtk4::Orientation::Horizontal, -1);
    let _ = window.measure(gtk4::Orientation::Vertical, w);
    log::info!(
        target: "posture::metrics",
        "surfaces: warmed the Helm in {} ms",
        started.elapsed().as_millis()
    );
}
