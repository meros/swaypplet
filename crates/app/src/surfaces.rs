//! The Helm and settings: built when they open, dropped once they have
//! stayed closed for [`grace`].
//!
//! Both were built at startup and kept for the life of the process, about
//! 5 300 widgets between them (settings 4 000, the Helm 1 300) against the
//! bar's 160, for surfaces that are open a few minutes a day. Kept for a
//! grace period after they close, so closing and opening again at once
//! finds the same surface as it was left; past it the tree goes
//! (`Surface::teardown`) and the next open builds a new one.
//!
//! The services they read are started once, here, and handed to every
//! build (`HelmServices`): the surfaces come and go, the bus connections
//! and threads do not.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4::glib;
use gtk4::prelude::*;

use swaypplet_notifyd::store::NotificationStore;
use swaypplet_panel::{HelmServices, Panel};
use swaypplet_settings::Open;
use swaypplet_settings::window::SettingsWindow;

/// How long a closed surface is kept before it is dropped:
/// `SWAYPPLET_DROP_AFTER_MS`, for the leak soak, which drops after every
/// close so that every open is a fresh build.
pub(crate) fn grace() -> std::time::Duration {
    const DEFAULT_MS: u64 = 45_000;
    let ms = std::env::var("SWAYPPLET_DROP_AFTER_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_MS);
    std::time::Duration::from_millis(ms)
}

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
            me: me.clone(),
        })
    }

    /// The Helm, built if it is not.
    pub(crate) fn panel(&self) -> Rc<Panel> {
        if let Some(panel) = self.panel_if_built() {
            return panel;
        }
        let started = std::time::Instant::now();
        let panel = Rc::new(self.build_panel());
        log::info!(
            "surfaces: built the Helm in {} ms",
            started.elapsed().as_millis()
        );
        *self.panel.borrow_mut() = Some(panel.clone());
        self.on_next_hide(Which::Panel);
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
        let started = std::time::Instant::now();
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

    /// Settings on `open`, the Helm put away first.
    pub(crate) fn open_settings(&self, open: Open) {
        if let Some(panel) = self.panel_if_built() {
            panel.hide();
        }
        self.settings().open(open);
    }

    fn build_panel(&self) -> Panel {
        let on_settings: swaypplet_panel::OnSettings = {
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
            panel.window().connect_map(move |_| {
                if let Some(settings) = me.upgrade().and_then(|me| me.settings_if_built()) {
                    settings.hide();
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

    /// Drop `which` once it has stayed closed for [`grace`].
    fn release_later(&self, which: Which) {
        let hides = match which {
            Which::Panel => &self.panel_hides,
            Which::Settings => &self.settings_hides,
        };
        let hide = hides.get() + 1;
        hides.set(hide);
        let me = self.me.clone();
        glib::timeout_add_local_once(grace(), move || {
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
            swaypplet_base::process_tune::trim_soon();
        }
    }
}
