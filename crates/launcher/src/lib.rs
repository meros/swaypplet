//! App launcher: the installed apps, open windows, settings and actions, and
//! what the elephant search daemon adds when it runs.
//!
//! [`LauncherView`] is an embeddable widget (search entry + results list +
//! search/keyboard wiring) with no window of its own. Both the standalone
//! full-screen [`Launcher`] and the start-menu popup mount the same view.
//!
//! | module | holds |
//! |---|---|
//! | `route.rs` | where typed text goes: a deck page, a settings pane (`:` prefixes) or a search |
//! | `sources.rs` | the query's prefix (`=`, `>`), which elephant providers the Launcher settings ask, the rows made locally (settings rows among them, from `posture_settings_kit::search`) |
//! | `apps.rs` | the installed apps, from their desktop entries: finding one and starting it |
//! | `calc.rs` | the `=` calculator |
//! | `frecency.rs` | what you launch, and the ranking it gives |
//! | `windows.rs` | open windows as rows, from sway's tree |
//!
//! A keystroke costs one frame, not one round trip. The local rows (a
//! calculator result, the command row, a page by name) are made on the key's
//! own frame, and the rows elephant gave for the query before are narrowed
//! to the ones that still match, so the list follows the typing at once.
//! Elephant's answer for the new query replaces them [`DEBOUNCE_MS`] later,
//! on a worker, ranked by frecency (a hash lookup per row).

mod apps;
mod calc;
pub mod command_stream;
pub mod elephant;
pub mod frecency;
pub mod route;
pub mod sources;
mod windows;

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use elephant::{Daemon, SearchResult};
use posture_ui::shell::{Namespace, Surface};

pub use command_stream::{CommandEvent, CommandStream, StreamKind};
pub use sources::{Action, Page, Query, Ran};
pub use windows::{WindowEntry, parse_con_id};

const MAX_VISIBLE_RESULTS: usize = 10;

/// Coalesces a burst of typing into one elephant query. Short, because the
/// list no longer waits for it: the local pass has already redrawn.
const DEBOUNCE_MS: u64 = 40;

/// Frecent rows the empty query opens with, above elephant's app list.
const MAX_FRECENT_ROWS: usize = 6;

/// How tall the results list stands on a screen with room for it, in a host
/// that gives it a fixed height (the panel). The standalone launcher drops
/// this floor and lets the list follow its rows (`LAUNCHER_CARD_SIZE`).
const RESULTS_HEIGHT: i32 = 300;

/// Slack left above and below the selected row when the list scrolls to it,
/// so the neighbour in the direction of travel peeks into view and the
/// selection never sits flush against the edge of the viewport. As deep as
/// the list's edge fade, so the selected row is never the one dissolving.
const SCROLL_MARGIN: f64 = posture_ui::ui::SCROLL_FADE as f64;

/// What the standalone launcher card asks for on a screen with room for it.
/// The height is a ceiling: the card follows the field and its rows up to it,
/// growing downward from a field that stays put, and the list scrolls past it
/// (`install_monitor_fit`'s `list`).
const LAUNCHER_CARD_SIZE: posture_ui::shell::fit::CardSize = posture_ui::shell::fit::CardSize {
    width: 560,
    height: posture_ui::shell::fit::Height::Max(520),
};

/// What the host does when a row is activated.
#[derive(Default)]
struct Hooks {
    /// Runs after an activation, so a host popup can hide itself.
    done: Option<Box<dyn Fn()>>,
    /// Opens a settings row or a panel section a result names, given the
    /// row's identifier (`posture_settings_kit::search::Target::id`). Set by the host
    /// that can open them; without one the launcher lists no settings rows.
    setting: Option<OpenSetting>,
    /// Runs an action row by its identifier (`set_actions`), and says what
    /// is left to do.
    action: Option<RunAction>,
    /// Offered the typed text on Enter before the selected row is: true
    /// when the host took it (`set_on_enter`).
    enter: Option<TakeEnter>,
    /// The view's state, for a row that changes what is asked (a way
    /// forward).
    state: std::rc::Weak<RefCell<LauncherState>>,
    /// Told what the selected row offers, whenever it changes (the
    /// Helm's foot).
    selection: Option<Rc<dyn Fn(Option<Selected>)>>,
    /// Told the full composed result snapshot whenever local or remote results
    /// update (used by the Helm's 3-Lane Triptych).
    results: Option<OnResults>,
}

type OnResults = Rc<dyn Fn(&SearchSnapshot)>;

type OpenSetting = Box<dyn Fn(&str)>;
type RunAction = Box<dyn Fn(&str) -> sources::Ran>;
type TakeEnter = Box<dyn Fn(&str) -> bool>;

/// The host's actions, as they stand when a query is typed.
type Actions = Rc<dyn Fn() -> Vec<sources::Action>>;

type OnActivate = Rc<RefCell<Hooks>>;

/// What the selected row offers, for a host's hints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selected {
    /// Tab lists its windows: an app with a window open.
    pub windows: bool,
}

/// Snapshot of composed search results handed to a custom renderer (such as
/// the Helm's 3-Lane Triptych) on every local pass and remote response.
#[derive(Clone, Debug)]
pub struct SearchSnapshot {
    pub query: String,
    pub results: Vec<SearchResult>,
    /// Unambiguous setting matches (whole-word title/keyword matches from
    /// `sources::settings`).
    pub clear_settings: Vec<SearchResult>,
    /// Secondary/prefix setting matches.
    pub other_settings: Vec<SearchResult>,
    /// App IDs of all currently open Sway windows (one entry per open window).
    pub open_apps: Vec<String>,
    /// Quiet status notice (elephant not answering, or no local matches).
    pub notice: Option<String>,
    /// `true` on the instant 0 ms local pass, `false` when async remote
    /// results land.
    pub is_local_pass: bool,
}

/// Whether `text` is a standalone arithmetic expression (without requiring `=`).
pub fn looks_like_arithmetic(text: &str) -> bool {
    calc::looks_like_arithmetic(text)
}

/// Evaluate `text` as arithmetic and format the answer, if valid.
pub fn eval_calc(text: &str) -> Option<String> {
    calc::eval(text).map(calc::format)
}

/// How many open Sway windows in `open_apps` belong to `app` (for `Tab ▸ N` badges).
pub fn open_window_count(app: &SearchResult, open_apps: &[String]) -> usize {
    windows::open_window_count(app, open_apps)
}

/// Glyph icon for a search result row.
pub fn provider_icon_for(result: &SearchResult) -> &'static str {
    row_icon(result)
}

/// Quiet trailing badge label for `provider`.
pub fn provider_badge(provider: &str) -> &str {
    provider_label(provider)
}

struct LauncherState {
    /// What is on screen: `local`, `remote`, then `tail`.
    results: Vec<SearchResult>,
    /// Rows made on the key's frame (`sources::local`), and the settings
    /// the query names.
    local: Vec<SearchResult>,
    /// Settings rows the query clearly named (whole-word hits).
    clear_settings: Vec<SearchResult>,
    /// Settings rows the query only might mean, below elephant's.
    tail: Vec<SearchResult>,
    /// Last notice line computed in `compose`.
    last_notice: Option<String>,
    /// When `true`, skip populating `results_box` (the host renders its own
    /// multi-lane view from `set_on_results`).
    headless_list: bool,
    /// Whether the host opens settings rows (`set_on_setting`).
    settings_host: bool,
    /// Rows elephant and the window search gave, for the last query they
    /// answered.
    remote: Vec<SearchResult>,
    /// The pages a query can open by name; empty in a host that cannot
    /// route a prefix.
    pages: Vec<Page>,
    /// What this host does by name; none in a host that has no deck.
    actions: Option<Actions>,
    /// The list shows one app's windows (Tab), not the query's results.
    tabbed: bool,
    selected: usize,
    query_generation: u64,
    /// The pictures of the running-window rows, fed through the shared
    /// `jump::feed::Feed` hub so a pin, peek, or CinemaScope showing the same
    /// window never starts a duplicate compositor capture.
    live: Rc<RefCell<posture_jump::jump::card::Live>>,
    feed: RefCell<Option<posture_jump::jump::feed::Feed>>,
    /// The wants `feed` subscribes to, sorted by window id, so a rebuild that
    /// shows the same windows at the same size keeps its existing subscription.
    feed_wants: RefCell<Vec<posture_jump::jump::live::Want>>,
    /// A quiet line above the list: elephant does not answer, or nothing
    /// matches (requirements §5.5).
    notice: gtk4::Label,
    /// The text the rows are for.
    query: String,
    /// Whether elephant answered the last query it was asked.
    daemon: Daemon,
    /// Nothing at all answered the last query: the list offers the ways
    /// forward instead (`sources::ways_forward`).
    no_match: bool,
    /// One provider asked alone, for this text (a way forward: "Search
    /// files"); any other text asks them all again.
    only: Option<(&'static str, String)>,
    /// Where the pointer last was over the list, and whether it has moved
    /// since the rows were last rebuilt: a resting pointer never steals
    /// the selection while typing (R1-15).
    pointer: Option<(f64, f64)>,
    pointer_live: bool,
    /// The app ids with a window open, read once per open (`reset`).
    open_apps: Vec<String>,
}

/// The provider of the rows this launcher adds itself: a window of the app
/// being searched for that is already open. Activating one goes there
/// instead of starting another.
pub const WINDOW_PROVIDER: &str = "posture-window";
/// At most this many running-window rows, above the results.
const MAX_WINDOW_ROWS: usize = 3;

// ── Embeddable launcher view ────────────────────────────────────────────────

/// Search entry + scrolled results list, wired to elephant. Mountable inside
/// any container. Calls the registered `on_activate` callback (if any) right
/// after firing the activation, so a host popup can hide itself. Cloning
/// shares the same view.
#[derive(Clone)]
pub struct LauncherView {
    root: gtk4::Box,
    entry: gtk4::SearchEntry,
    results_box: gtk4::Box,
    /// The results list. Held because it is the one part of the view a short
    /// output is allowed to shrink (see `install_monitor_fit`).
    scroller: gtk4::ScrolledWindow,
    state: Rc<RefCell<LauncherState>>,
    on_activate: OnActivate,
    /// The host's first look at the field's keys (`set_key_intercept`).
    intercept: KeyIntercept,
}

type KeyIntercept =
    Rc<RefCell<Option<Rc<dyn Fn(gtk4::gdk::Key, gtk4::gdk::ModifierType) -> glib::Propagation>>>>;

impl LauncherView {
    pub fn new() -> Self {
        let root = posture_ui::ui::vbox(0);
        root.add_css_class("launcher-view");

        let entry = gtk4::SearchEntry::builder()
            .placeholder_text("Search")
            .hexpand(true)
            .build();
        posture_ui::ui::entry::adopt(&entry, posture_ui::ui::FieldSize::Large);
        entry.add_css_class("launcher-entry");

        let results_box = posture_ui::ui::vbox(0);

        let scroller = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::External)
            .vexpand(true)
            .child(&results_box)
            .build();
        scroller.add_css_class("launcher-scroller");
        // The floor is a property rather than a CSS `min-height` because GTK
        // takes the larger of the two, so a rule here would override any host
        // that has to shrink the list to fit a short output.
        scroller.set_min_content_height(RESULTS_HEIGHT);

        // GtkSearchEntry waits 150 ms after a key before it says the text
        // changed (its `search-delay`); the local rows cost microseconds, so
        // they draw on the key's own frame and only elephant is asked later
        // (DEBOUNCE_MS, on a worker). Spec §5.4, R3-15.
        log::debug!("launcher: GTK search delay was {} ms", entry.search_delay());
        entry.set_search_delay(0);

        let notice = posture_ui::ui::text(
            "Live results aren't answering. Showing apps, settings and actions.",
            posture_ui::ui::Text::Label,
            posture_ui::ui::Tone::Muted,
        );
        notice.add_css_class("launcher-notice");
        notice.set_xalign(0.0);
        notice.set_wrap(true);
        notice.set_visible(false);

        root.append(&entry);
        root.append(&notice);
        root.append(&posture_ui::ui::scroll_fade(&scroller));

        let view = LauncherView {
            root,
            entry,
            results_box,
            scroller,
            state: Rc::new(RefCell::new(LauncherState {
                results: Vec::new(),
                local: Vec::new(),
                clear_settings: Vec::new(),
                tail: Vec::new(),
                last_notice: None,
                headless_list: false,
                settings_host: false,
                remote: Vec::new(),
                pages: Vec::new(),
                actions: None,
                tabbed: false,
                selected: 0,
                query_generation: 0,
                live: Rc::default(),
                feed: RefCell::default(),
                feed_wants: RefCell::default(),
                notice,
                query: String::new(),
                daemon: Daemon::Up,
                no_match: false,
                only: None,
                pointer: None,
                pointer_live: false,
                open_apps: Vec::new(),
            })),
            on_activate: Rc::default(),
            intercept: Rc::default(),
        };

        view.on_activate.borrow_mut().state = Rc::downgrade(&view.state);
        // The pointer picks the row under it, once it has really moved.
        {
            // The list is reached through the controller: a handler on the
            // list holding the list would keep it forever.
            let motion = gtk4::EventControllerMotion::new();
            let state = view.state.clone();
            motion.connect_motion(move |motion, x, y| {
                if let Some(results_box) = motion.widget().and_downcast::<gtk4::Box>() {
                    pointer_moved(&state, &results_box, x, y);
                }
            });
            let state = view.state.clone();
            motion.connect_leave(move |_| {
                let mut s = state.borrow_mut();
                s.pointer = None;
                s.pointer_live = false;
            });
            view.results_box.add_controller(motion);
        }
        frecency::load();
        view.wire_search();
        // Whatever hosts the view, a launcher off screen captures nothing.
        let weak = Rc::downgrade(&view.state);
        view.root.connect_unmap(move |_| {
            if let Some(state) = weak.upgrade() {
                let s = state.borrow();
                s.feed.replace(None);
                s.feed_wants.borrow_mut().clear();
            }
        });
        view
    }

    /// What Enter does: activate the selected row.
    /// What Enter does: the host's take on the typed text first
    /// (`set_on_enter`), else the selected row. The key controller and the
    /// render harness both come through here.
    pub fn press_enter(&self) {
        press_enter(
            &self.state,
            &self.results_box,
            &self.entry,
            &self.on_activate,
        );
    }

    /// Take the field out of the view, for a host that places it itself
    /// (the Helm keeps it above its stage, whatever the stage shows). Its
    /// keys and search work wherever it goes.
    pub fn detach_entry(&self) -> gtk4::SearchEntry {
        self.root.remove(&self.entry);
        self.entry.clone()
    }

    /// Be told what the selected row offers, whenever it changes.
    pub fn set_on_selection(&self, f: impl Fn(Option<Selected>) + 'static) {
        self.on_activate.borrow_mut().selection = Some(Rc::new(f));
    }

    pub fn entry(&self) -> &gtk4::SearchEntry {
        &self.entry
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    /// The results list, for a host that has to shrink it to fit its output.
    pub fn scroller(&self) -> &gtk4::ScrolledWindow {
        &self.scroller
    }

    /// The pages this host can open by prefix, for the launcher to offer by
    /// name. Activating one types its prefix into the entry, which the host
    /// routes on its own `search-changed`.
    pub fn set_pages(&self, pages: Vec<Page>) {
        self.state.borrow_mut().pages = pages;
    }

    /// Offer what this host does now by name (`sources::Action`), and run
    /// one through `run` when its row is activated. `list` is asked on
    /// every query, so a row says the state its switch is in now. `run`
    /// says what is left to do (`sources::Ran`).
    pub fn set_actions(
        &self,
        list: impl Fn() -> Vec<sources::Action> + 'static,
        run: impl Fn(&str) -> sources::Ran + 'static,
    ) {
        self.state.borrow_mut().actions = Some(Rc::new(list));
        self.on_activate.borrow_mut().action = Some(Box::new(run));
    }

    /// Offer the typed text to the host on Enter, before the selected row
    /// is activated; `take` answers true when it took it. The Helm takes a
    /// settings prefix (`:idle`), which is no row.
    pub fn set_on_enter(&self, take: impl Fn(&str) -> bool + 'static) {
        self.on_activate.borrow_mut().enter = Some(Box::new(take));
    }

    /// Offer the settings and the panel sections by what they do, and open
    /// one through `f` when its row is activated. `f` gets the row's
    /// identifier, a `posture_settings_kit::search::Target` id.
    pub fn set_on_setting<F: Fn(&str) + 'static>(&self, f: F) {
        self.on_activate.borrow_mut().setting = Some(Box::new(f));
        self.state.borrow_mut().settings_host = true;
    }

    /// Register a callback invoked right after an item is activated (used by
    /// the start menu to hide itself).
    pub fn set_on_activate<F: Fn() + 'static>(&self, f: F) {
        self.on_activate.borrow_mut().done = Some(Box::new(f));
    }

    /// Receive every composed search snapshot (both the 0 ms local pass and
    /// async remote answers) for custom multi-lane rendering.
    pub fn set_on_results(&self, f: impl Fn(&SearchSnapshot) + 'static) {
        self.on_activate.borrow_mut().results = Some(Rc::new(f));
    }

    /// Skip building rows in the built-in flat `results_box` when the host
    /// renders results itself via [`Self::set_on_results`].
    pub fn set_headless_list(&self, headless: bool) {
        self.state.borrow_mut().headless_list = headless;
    }

    /// Activate an arbitrary `SearchResult` through the launcher's full
    /// activation pipeline (frecency, launch zoom hand-off, calc clipboard,
    /// `swaymsg exec`, window focus, actions, pages, settings, ways forward).
    pub fn activate_result(&self, item: &SearchResult, anchor: Option<&gtk4::Widget>) {
        if let Some(row) = anchor {
            hand_off_launch(&item.provider, row);
        }
        activate(item, &self.entry, &self.on_activate);
    }

    /// Fetch the open Sway windows belonging to `app` off the main thread.
    pub fn query_windows_of_app(
        &self,
        app: SearchResult,
        cb: impl FnOnce(Vec<SearchResult>) + 'static,
    ) {
        posture_base_core::spawn::spawn_work(move || windows::windows_of_app(&app), cb);
    }

    /// Fetch workspaces + rich [`WindowEntry`] targets for `app` off the main
    /// thread (used by CinemaScope's panoramic deck & 1:1 Spatial Zoom).
    pub fn query_window_entries_of_app(
        &self,
        app: SearchResult,
        cb: impl FnOnce((Vec<String>, Vec<WindowEntry>)) + 'static,
    ) {
        posture_base_core::spawn::spawn_work(move || windows::windows_of_app_entries(&app), cb);
    }

    /// Fetch workspaces + matching open Sway [`WindowEntry`] targets off the
    /// main thread, placing `focus_con_id` first when present.
    pub fn query_all_window_entries(
        &self,
        query: String,
        focus_con_id: Option<i64>,
        cb: impl FnOnce((Vec<String>, Vec<WindowEntry>)) + 'static,
    ) {
        posture_base_core::spawn::spawn_work(
            move || windows::all_window_entries(&query, focus_con_id),
            cb,
        );
    }

    /// Reset to the empty-query state (cleared input + default app list).
    pub fn reset(&self) {
        // Which apps have windows, once per open, off the main thread.
        {
            let weak = Rc::downgrade(&self.state);
            let hooks = Rc::downgrade(&self.on_activate);
            posture_base_core::spawn::spawn_work(windows::open_app_ids, move |ids| {
                if let Some(state) = weak.upgrade() {
                    let headless = {
                        let mut s = state.borrow_mut();
                        s.open_apps = ids;
                        s.headless_list && !s.query.is_empty()
                    };
                    if headless && let Some(hooks) = hooks.upgrade() {
                        notify_results(&state, &hooks, true);
                    }
                }
            });
        }
        self.entry.set_text("");
        {
            let mut s = self.state.borrow_mut();
            s.local.clear();
            s.clear_settings.clear();
            s.tail.clear();
            s.last_notice = None;
            // What you use most, drawn now from memory; elephant's app list
            // follows below it.
            s.remote = frecent_rows();
            s.tabbed = false;
            s.selected = 0;
        }
        compose(&self.state);
        rebuild_results_ui(
            &self.results_box,
            &self.state,
            &self.on_activate,
            &self.entry,
            true,
        );
        run_search(
            String::new(),
            bump_generation(&self.state),
            self.state.clone(),
            self.results_box.clone(),
            self.scroller.clone(),
            self.on_activate.clone(),
            self.entry.clone(),
        );
    }

    pub fn focus_entry(&self) {
        self.entry.grab_focus();
    }

    /// The omnibox keys (↑ ↓ Enter Tab Esc), on the field in the capture
    /// phase, so they reach the launcher before the SearchEntry consumes
    /// them, and only while the field has focus: a page's own controls
    /// keep GTK's focus movement and activation (Tab moves the ring, a
    /// password field submits on Return). `on_escape` is called when Escape
    /// is pressed in the field (e.g. to hide the host popup).
    ///
    /// A host's `set_key_intercept` sees each key first, so a host can give
    /// the keys another meaning while the field stands for something else
    /// (the Helm, on a page).
    pub fn install_key_controller<E: Fn() + 'static>(&self, on_escape: E) {
        let key_controller = gtk4::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk4::PropagationPhase::Capture);

        let view_state = self.state.clone();
        let results_box = self.results_box.clone();
        let scroller = self.scroller.clone();
        let on_activate = self.on_activate.clone();
        let intercept = self.intercept.clone();

        // The field is reached through the controller, which it owns.
        key_controller.connect_key_pressed(move |keys, key, _, mods| {
            let Some(entry) = keys.widget().and_downcast::<gtk4::SearchEntry>() else {
                return glib::Propagation::Proceed;
            };
            let first = intercept.borrow().clone();
            if let Some(first) = first
                && first(key, mods) == glib::Propagation::Stop
            {
                return glib::Propagation::Stop;
            }
            match key {
                gtk4::gdk::Key::Tab | gtk4::gdk::Key::ISO_Left_Tab => {
                    toggle_windows_of(&view_state, &results_box, &scroller, &entry, &on_activate);
                    glib::Propagation::Stop
                }
                gtk4::gdk::Key::Escape => {
                    on_escape();
                    glib::Propagation::Stop
                }
                gtk4::gdk::Key::Down => {
                    move_selection_state(&view_state, &results_box, &scroller, 1);
                    tell_selection(&view_state, &on_activate);
                    glib::Propagation::Stop
                }
                gtk4::gdk::Key::Up => {
                    move_selection_state(&view_state, &results_box, &scroller, -1);
                    tell_selection(&view_state, &on_activate);
                    glib::Propagation::Stop
                }
                gtk4::gdk::Key::Return | gtk4::gdk::Key::KP_Enter => {
                    press_enter(&view_state, &results_box, &entry, &on_activate);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.entry.add_controller(key_controller);
    }

    /// See each key the field's controller takes before it does; `Stop`
    /// keeps it from the launcher.
    pub fn set_key_intercept(
        &self,
        f: impl Fn(gtk4::gdk::Key, gtk4::gdk::ModifierType) -> glib::Propagation + 'static,
    ) {
        *self.intercept.borrow_mut() = Some(Rc::new(f));
    }

    fn wire_search(&self) {
        let results_box = self.results_box.clone();
        let scroller = self.scroller.clone();
        let state = self.state.clone();
        let entry = self.entry.clone();
        let on_activate = self.on_activate.clone();

        let debounce = Rc::new(posture_base_core::spawn::Timeout::new());

        entry.connect_search_changed(move |entry| {
            let query = entry.text().to_string();

            debounce.cancel();

            // This frame: the local rows, and the last answer narrowed to
            // what still matches.
            let started = std::time::Instant::now();
            local_pass(&state, &query);
            rebuild_results_ui(&results_box, &state, &on_activate, entry, true);
            scroller.vadjustment().set_value(0.0);
            log::debug!(
                "launcher: {:?} drawn locally in {:?}",
                query,
                started.elapsed()
            );

            let results_box_c = results_box.clone();
            let scroller_c = scroller.clone();
            let state_c = state.clone();
            let on_activate_c = on_activate.clone();
            let entry_c = entry.clone();

            let generation = bump_generation(&state_c);

            debounce.arm(std::time::Duration::from_millis(DEBOUNCE_MS), move || {
                run_search(
                    query,
                    generation,
                    state_c,
                    results_box_c,
                    scroller_c,
                    on_activate_c,
                    entry_c,
                );
            });
        });
    }
}

impl Default for LauncherView {
    fn default() -> Self {
        Self::new()
    }
}

// ── Standalone full-screen launcher window ──────────────────────────────────

pub struct Launcher {
    surface: Surface,
    view: LauncherView,
}

impl Launcher {
    pub fn new(app: &gtk4::Application) -> Self {
        let surface = Surface::builder(app, Namespace::Launcher)
            .fill()
            .keyboard(gtk4_layer_shell::KeyboardMode::Exclusive)
            .card(posture_ui::ui::Card::Floating)
            .build();
        let window = surface.window().clone();

        let backdrop = surface.root();
        backdrop.set_hexpand(true);
        backdrop.set_vexpand(true);

        let top_spacer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        backdrop.prepend(&top_spacer);

        // Size requests come from install_monitor_fit below, which clamps
        // them to the output the launcher opens on and lets the card's height
        // follow its results.
        let container = surface.card();
        container.set_halign(gtk4::Align::Center);
        container.add_css_class("launcher-container");

        let view = LauncherView::new();
        container.append(view.widget());

        posture_ui::shell::fit::install_monitor_fit(
            &window,
            &top_spacer,
            container,
            LAUNCHER_CARD_SIZE,
            None,
            posture_ui::shell::fit::Part::List(view.scroller()),
        );

        // Enter/exit transition (motion on glass, anim.rs): the container is
        // the pane, the launcher view the content. Pure crossfade.
        surface.set_content(view.widget());
        let reveal = surface.reveal().expect("the launcher has a card").clone();

        // Hide the window after a result is activated.
        {
            let reveal_c = reveal.clone();
            view.set_on_activate(move || reveal_c.hide());
        }

        // Esc / arrows / Enter, on the field in the capture phase.
        {
            let reveal_c = reveal.clone();
            view.install_key_controller(move || reveal_c.hide());
        }
        // And Esc wherever else focus went (a result clicked): the window
        // hears it once nothing inside took it.
        {
            let reveal_c = reveal.clone();
            let keys = gtk4::EventControllerKey::new();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gtk4::gdk::Key::Escape {
                    reveal_c.hide();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            window.add_controller(keys);
        }

        // Backdrop click → dismiss.
        let gesture = gtk4::GestureClick::new();
        {
            let reveal_c = reveal.clone();
            gesture.connect_released(move |_, _, _, _| {
                reveal_c.hide();
            });
        }
        window.add_controller(gesture);

        Launcher { surface, view }
    }

    /// Offer the settings and the panel sections, and open one through `f`
    /// (the panel, which holds them) once this card has gone.
    pub fn set_on_setting(&self, f: impl Fn(&str) + 'static) {
        let surface = self.surface.clone();
        self.view.set_on_setting(move |id| {
            surface.hide();
            f(id);
        });
    }

    pub fn toggle(&self) {
        if self.surface.is_shown() && self.surface.window().is_visible() {
            self.surface.hide();
        } else {
            self.view.reset();
            self.surface.show();
            self.view.focus_entry();
            // Harness hook: the nested session in dev/render.sh has no
            // keyboard, so `POSTURE_LAUNCHER_QUERY` types a query on open.
            // Steps separated by `|` are typed 1.5 s apart, for what the
            // rows do while a query grows ("spo|spot").
            if let Ok(query) = std::env::var("POSTURE_LAUNCHER_QUERY")
                && !query.is_empty()
            {
                let steps: Vec<String> = query.split('|').map(str::to_string).collect();
                for (i, step) in steps.iter().enumerate() {
                    let entry = self.view.entry().clone();
                    let step = step.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(1500 * i as u64),
                        move || entry.set_text(&step),
                    );
                }
                // `POSTURE_LAUNCHER_ACTIVATE=1` then presses Enter, 1.5 s
                // after the last step: the launch hand-off, end to end.
                if std::env::var("POSTURE_LAUNCHER_ACTIVATE").is_ok_and(|v| !v.is_empty()) {
                    let view = self.view.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(1500 * steps.len() as u64),
                        move || view.press_enter(),
                    );
                }
            }
        }
    }
}

// ── Shared helpers ──────────────────────────────────────────────────────────

fn bump_generation(state: &Rc<RefCell<LauncherState>>) -> u64 {
    let mut s = state.borrow_mut();
    s.query_generation += 1;
    s.query_generation
}

/// Real pointer motion over the list selects the row under it. Motion GTK
/// reports when the rows change under a still pointer, or a wobble under
/// [`POINTER_SLOP`] px since the last rebuild, does not (R1-15).
fn pointer_moved(state: &Rc<RefCell<LauncherState>>, results_box: &gtk4::Box, x: f64, y: f64) {
    // Travel is measured in the scroller, which does not move: a list
    // scrolled by the keyboard moves under a still pointer.
    let at = results_box
        .ancestor(gtk4::ScrolledWindow::static_type())
        .and_then(|v| {
            results_box.compute_point(&v, &gtk4::graphene::Point::new(x as f32, y as f32))
        })
        .map_or((x, y), |p| (f64::from(p.x()), f64::from(p.y())));
    let mut s = state.borrow_mut();
    let Some(from) = s.pointer.replace(at) else {
        return;
    };
    if !s.pointer_live {
        if !moved_enough(from, at) {
            // Keep the baseline where it was.
            s.pointer = Some(from);
            return;
        }
        s.pointer_live = true;
    }
    let Some(index) = row_at(results_box, y) else {
        return;
    };
    let old = s.selected;
    if index != old && index < s.results.len() {
        s.selected = index;
        drop(s);
        update_selection(results_box, old, index);
    }
}

/// How far the pointer must move before it selects (px).
const POINTER_SLOP: f64 = 2.0;

fn moved_enough(from: (f64, f64), to: (f64, f64)) -> bool {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    dx * dx + dy * dy > POINTER_SLOP * POINTER_SLOP
}

/// The index of the row at `y` in the list's own coordinates.
fn row_at(results_box: &gtk4::Box, y: f64) -> Option<usize> {
    let mut child = results_box.first_child();
    let mut i = 0;
    while let Some(w) = child {
        let b = w.compute_bounds(results_box)?;
        if f64::from(b.y()) <= y && y < f64::from(b.y() + b.height()) {
            return Some(i);
        }
        child = w.next_sibling();
        i += 1;
    }
    None
}

/// Tell the host what the selected row now offers.
fn tell_selection(state: &Rc<RefCell<LauncherState>>, on_activate: &OnActivate) {
    let Some(f) = on_activate.borrow().selection.clone() else {
        return;
    };
    let selected = {
        let s = state.borrow();
        s.results.get(s.selected).map(|r| Selected {
            windows: r.provider == "desktopapplications" && windows::has_windows(r, &s.open_apps),
        })
    };
    f(selected);
}

fn move_selection_state(
    state: &Rc<RefCell<LauncherState>>,
    results_box: &gtk4::Box,
    scroller: &gtk4::ScrolledWindow,
    delta: i32,
) {
    let mut s = state.borrow_mut();
    if s.results.is_empty() {
        return;
    }
    // The keyboard has the selection now: the pointer takes it back only
    // once it moves again.
    s.pointer_live = false;
    let old = s.selected;
    let len = s.results.len();
    let new = if delta < 0 {
        old.saturating_sub((-delta) as usize)
    } else {
        (old + delta as usize).min(len - 1)
    };
    if new != old {
        s.selected = new;
        drop(s);
        if let Some(row) = update_selection(results_box, old, new) {
            scroll_row_into_view(scroller, results_box, &row);
        }
    }
}

fn activate_selected(
    state: &Rc<RefCell<LauncherState>>,
    results_box: &gtk4::Box,
    entry: &gtk4::SearchEntry,
    on_activate: &OnActivate,
) {
    let s = state.borrow();
    let Some(item) = s.results.get(s.selected).cloned() else {
        return;
    };
    let selected = s.selected;
    drop(s);
    if let Some(row) = nth_child(results_box, selected) {
        hand_off_launch(&item.provider, &row);
    }
    activate(&item, entry, on_activate);
}

/// Enter: the host may take the typed text (a settings prefix is no row),
/// and otherwise the selected row is activated.
fn press_enter(
    state: &Rc<RefCell<LauncherState>>,
    results_box: &gtk4::Box,
    entry: &gtk4::SearchEntry,
    on_activate: &OnActivate,
) {
    let taken = on_activate
        .borrow()
        .enter
        .as_ref()
        .is_some_and(|take| take(entry.text().trim()));
    if !taken {
        activate_selected(state, results_box, entry, on_activate);
    }
}

/// Run `item`, count it, and let the host hide, from Enter or a click.
fn activate(item: &SearchResult, entry: &gtk4::SearchEntry, on_activate: &OnActivate) {
    if item.provider == sources::PAGE {
        // The host routes the prefix and stays open on the page.
        entry.set_text(&item.identifier);
        entry.set_position(-1);
        return;
    }
    if item.provider == sources::ACTION {
        // Done now, and the host puts itself away: a switch flipped, a
        // shot taken, the screen locked. Not remembered: the query that
        // names it is the shortcut.
        let ran = on_activate
            .borrow()
            .action
            .as_ref()
            .map_or(sources::Ran::Hide, |run| run(&item.identifier));
        match ran {
            sources::Ran::Hide => {
                if let Some(done) = on_activate.borrow().done.as_ref() {
                    done();
                }
            }
            sources::Ran::Away => {}
            // The rows again, for what the next Enter does.
            sources::Ran::Stay => entry.emit_by_name::<()>("search-changed", &[]),
        }
        return;
    }
    if item.provider == sources::FORWARD {
        way_forward(item, entry, on_activate);
        return;
    }
    if item.provider == sources::SETTING {
        // The host opens it and stays open on it; nothing is remembered,
        // as for a page.
        if let Some(open) = on_activate.borrow().setting.as_ref() {
            open(&item.identifier);
        }
        return;
    }
    if launcher_settings().frecency {
        frecency::record(item);
    }
    let query = sources::parse(&entry.text()).text().to_string();
    activate_async(
        item.provider.clone(),
        item.identifier.clone(),
        default_action(item),
        query,
    );
    if let Some(cb) = on_activate.borrow().done.as_ref() {
        cb();
    }
}

/// A way forward when nothing matched (`sources::ways_forward`): narrow to
/// one kind of answer, then act on it.
fn way_forward(item: &SearchResult, entry: &gtk4::SearchEntry, on_activate: &OnActivate) {
    let text = sources::parse(&entry.text()).text().to_string();
    match item.identifier.as_str() {
        // The command row for it: Enter runs it.
        sources::FORWARD_RUN => {
            entry.set_text(&format!(">{text}"));
            entry.set_position(-1);
        }
        // Settings, searching for it.
        sources::FORWARD_SETTINGS => {
            if let Some(open) = on_activate.borrow().setting.as_ref() {
                open(&format!("?{text}"));
            }
        }
        // The web search elephant is set up with, opened at once; without
        // elephant, the browser on a search page.
        sources::FORWARD_WEB => {
            std::thread::spawn(move || match elephant::query(&text, &["websearch"], 1) {
                Ok(rows) => match rows.into_iter().next() {
                    Some(r) => {
                        let action = default_action(&r);
                        if let Err(e) =
                            elephant::activate(&r.provider, &r.identifier, &action, &text)
                        {
                            log::warn!("launcher: web search failed: {e}");
                        }
                    }
                    None => log::warn!("launcher: no web search is set up"),
                },
                Err(e) if Daemon::from_error(&e) == Daemon::Absent => {
                    let open = format!(
                        "xdg-open {}",
                        sources::sh_quote(&sources::web_search_url(&text))
                    );
                    let cmd = sources::exec_line("sh", &open);
                    if let Err(e) = posture_base_core::sway::ipc::run_command_blocking(&cmd) {
                        log::warn!("launcher: web search failed: {e}");
                    }
                }
                Err(e) => log::warn!("launcher: web search failed: {e}"),
            });
            if let Some(done) = on_activate.borrow().done.as_ref() {
                done();
            }
        }
        // Elephant's files for it, in the list.
        sources::FORWARD_FILES => {
            if let Some(state) = on_activate.borrow().state.upgrade() {
                let mut s = state.borrow_mut();
                s.only = Some(("files", entry.text().to_string()));
                // Not yet answered: no "no file names match" before it is.
                s.no_match = false;
            }
            entry.emit_by_name::<()>("search-changed", &[]);
        }
        other => log::warn!("launcher: no way forward {other}"),
    }
}

fn launcher_settings() -> posture_model::store::Launcher {
    posture_model::store::with(|s| s.launcher())
}

/// The shell a `>` command runs in: `$SHELL`, else `sh`.
pub fn user_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "sh".to_string())
}

/// Fire-and-forget shell execution via Sway IPC (`swaymsg exec`), detaching
/// the child under the compositor so it outlives Helm.
pub fn exec_in_sway(cmd: &str) {
    posture_base_core::sway::ipc::run_command(&sources::exec_line(&user_shell(), cmd));
}

/// The empty query's first rows: what you launch most, from memory, as far
/// as the settings still show its kind.
fn frecent_rows() -> Vec<SearchResult> {
    let l = launcher_settings();
    if !l.frecency {
        return Vec::new();
    }
    frecency::with(|f| f.top(MAX_FRECENT_ROWS * 2, frecency::now()))
        .unwrap_or_default()
        .into_iter()
        .filter(|r| sources::allows(&l, &r.provider))
        .filter(|r| r.provider != apps::PROVIDER || !apps::is_gone(&r.identifier))
        .take(MAX_FRECENT_ROWS)
        .map(sources::words_only)
        .collect()
}

/// `local`, `remote` and `tail` into `results`, the selection back on the
/// first.
fn compose(state: &Rc<RefCell<LauncherState>>) {
    let mut s = state.borrow_mut();
    let mut results = s.local.clone();
    results.extend(s.remote.iter().cloned());
    results.extend(s.tail.iter().cloned());
    // Nothing answered: offer the ways forward rather than an empty list.
    let plain = match sources::parse(&s.query) {
        Query::Plain(text) => Some(text.to_string()),
        _ => None,
    };
    // Only the web answered, or nothing did: nothing on this computer.
    let off_computer = results.iter().all(|r| r.provider == "websearch");
    let forward = off_computer && s.no_match && s.only.is_none() && plain.is_some();
    if let (true, Some(text)) = (forward, &plain) {
        results = sources::ways_forward(text, s.settings_host, s.daemon != Daemon::Absent);
    }
    let notice = if s.daemon == Daemon::Down {
        Some("Live results aren't answering. Showing apps, settings and actions.".to_string())
    } else if s.only.is_some() && results.is_empty() && s.no_match {
        Some(format!(
            "No file names match \u{201c}{}\u{201d}.",
            sources::parse(&s.query).text()
        ))
    } else if forward {
        Some(format!(
            "Nothing on this computer matches \u{201c}{}\u{201d}. Try one of these:",
            sources::parse(&s.query).text()
        ))
    } else {
        None
    };
    s.notice.set_visible(notice.is_some());
    if let Some(text) = &notice {
        s.notice.set_label(text);
    }
    s.last_notice = notice;
    s.results = results;
    s.selected = 0;
}

/// The keystroke's own frame: the local rows for `text`, and the previous
/// remote rows narrowed to those whose name still has every query word in
/// it. No IO, and nothing but string compares over a dozen rows.
fn local_pass(state: &Rc<RefCell<LauncherState>>, text: &str) {
    let l = launcher_settings();
    let q = sources::parse(text);
    {
        let mut s = state.borrow_mut();
        s.tabbed = false;
        s.query = text.to_string();
        if s.only
            .as_ref()
            .is_some_and(|(_, for_text)| for_text != text)
        {
            s.only = None;
        }
        let actions = s.actions.clone().map(|f| f()).unwrap_or_default();
        let local = sources::local(&l, q, &actions, &s.pages, &user_shell());
        let settings = s.settings_host.then(|| sources::settings(&l, q));
        s.clear_settings = settings
            .as_ref()
            .map(|(clear, _)| clear.clone())
            .unwrap_or_default();
        let remote = std::mem::take(&mut s.remote);
        let pass = sources::merge(local, settings, remote, q);
        s.local = pass.local;
        s.remote = pass.remote;
        s.tail = pass.tail;
    }
    compose(state);
}

/// Tab: the selected app's open windows in place of the results, or back
/// to the results. On a row that is not an app with windows, nothing
/// happens but a shake of the row.
fn toggle_windows_of(
    state: &Rc<RefCell<LauncherState>>,
    results_box: &gtk4::Box,
    scroller: &gtk4::ScrolledWindow,
    entry: &gtk4::SearchEntry,
    on_activate: &OnActivate,
) {
    let (tabbed, item, selected) = {
        let s = state.borrow();
        (s.tabbed, s.results.get(s.selected).cloned(), s.selected)
    };
    if tabbed {
        // Back to the query's results, as a fresh search.
        let query = entry.text().to_string();
        local_pass(state, &query);
        rebuild_results_ui(results_box, state, on_activate, entry, true);
        run_search(
            query,
            bump_generation(state),
            state.clone(),
            results_box.clone(),
            scroller.clone(),
            on_activate.clone(),
            entry.clone(),
        );
        return;
    }
    let shake = || {
        if let Some(row) = nth_child(results_box, selected) {
            posture_ui::ui::shake(&row);
        }
    };
    let Some(app) = item.filter(|r| r.provider == "desktopapplications") else {
        shake();
        return;
    };
    if !launcher_settings().windows {
        shake();
        return;
    }
    let generation = bump_generation(state);
    let view = WeakView::new(state, results_box, scroller, entry, on_activate);
    posture_base_core::spawn::spawn_work(
        move || windows::windows_of_app(&app),
        move |rows| {
            let Some((state, results_box, scroller, entry, on_activate)) = view.upgrade() else {
                return;
            };
            if generation != state.borrow().query_generation {
                return;
            }
            if rows.is_empty() {
                if let Some(row) = nth_child(&results_box, selected) {
                    posture_ui::ui::shake(&row);
                }
                return;
            }
            {
                let mut s = state.borrow_mut();
                s.local.clear();
                s.tail.clear();
                s.remote = rows;
                s.tabbed = true;
            }
            compose(&state);
            rebuild_results_ui(&results_box, &state, &on_activate, &entry, false);
            scroller.vadjustment().set_value(0.0);
        },
    );
}

/// An application about to start opens out of its row's icon (swayfx
/// `handoff open`). Only for applications: every other provider either opens
/// no window or, for the running-window rows, goes to one that exists.
fn hand_off_launch(provider: &str, row: &gtk4::Widget) {
    // Off unless the Look tab's "Launch zoom" is on.
    if !posture_model::store::with(|s| s.look().launch_zoom) {
        return;
    }
    if provider == "desktopapplications"
        && let Some(icon) = row.first_child()
    {
        posture_base_gtk::handoff::open_from(&icon);
    }
}

/// The `n`th child of `parent`.
fn nth_child(parent: &impl IsA<gtk4::Widget>, n: usize) -> Option<gtk4::Widget> {
    let mut child = parent.first_child();
    for _ in 0..n {
        child = child?.next_sibling();
    }
    child
}

fn activate_async(provider: String, identifier: String, action: String, query: String) {
    if provider == sources::CALC {
        if let Some(display) = gtk4::gdk::Display::default() {
            display.clipboard().set_text(&identifier);
        }
        return;
    }
    if provider == sources::RUN {
        posture_base_core::sway::ipc::run_command(&sources::exec_line(&user_shell(), &identifier));
        return;
    }
    if provider == WINDOW_PROVIDER {
        if let Some(con_id) = identifier.split_whitespace().next() {
            posture_base_core::sway::ipc::run_command(&format!("[con_id={con_id}] focus"));
        }
        return;
    }
    // Harness hook: `POSTURE_LAUNCH_EXEC=<cmd>` starts `cmd` in place of
    // the app chosen, after the same hand-off.
    if provider == "desktopapplications"
        && let Ok(cmd) = std::env::var("POSTURE_LAUNCH_EXEC")
        && !cmd.is_empty()
    {
        posture_base_core::sway::ipc::run_command(&format!("exec {cmd}"));
        return;
    }
    if provider == apps::PROVIDER {
        std::thread::spawn(move || {
            if let Err(e) = apps::launch(&identifier) {
                log::warn!("launcher: {e}");
            }
        });
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = elephant::activate(&provider, &identifier, &action, &query) {
            log::warn!("Elephant activate failed: {}", e);
        }
    });
}

fn clear_results_box(results_box: &gtk4::Box) {
    posture_ui::ui::clear_children(&results_box);
}

/// What an answer still on its way updates, held weakly. elephant may take
/// its whole `QUERY_DEADLINE`, and the host's callbacks in `on_activate`
/// hold the host: held strongly, one slow answer kept a dropped Helm, whole.
struct WeakView {
    state: std::rc::Weak<RefCell<LauncherState>>,
    results_box: glib::WeakRef<gtk4::Box>,
    scroller: glib::WeakRef<gtk4::ScrolledWindow>,
    entry: glib::WeakRef<gtk4::SearchEntry>,
    on_activate: std::rc::Weak<RefCell<Hooks>>,
}

type View = (
    Rc<RefCell<LauncherState>>,
    gtk4::Box,
    gtk4::ScrolledWindow,
    gtk4::SearchEntry,
    OnActivate,
);

impl WeakView {
    fn new(
        state: &Rc<RefCell<LauncherState>>,
        results_box: &gtk4::Box,
        scroller: &gtk4::ScrolledWindow,
        entry: &gtk4::SearchEntry,
        on_activate: &OnActivate,
    ) -> Self {
        Self {
            state: Rc::downgrade(state),
            results_box: results_box.downgrade(),
            scroller: scroller.downgrade(),
            entry: entry.downgrade(),
            on_activate: Rc::downgrade(on_activate),
        }
    }

    fn upgrade(&self) -> Option<View> {
        Some((
            self.state.upgrade()?,
            self.results_box.upgrade()?,
            self.scroller.upgrade()?,
            self.entry.upgrade()?,
            self.on_activate.upgrade()?,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_search(
    query: String,
    generation: u64,
    state: Rc<RefCell<LauncherState>>,
    results_box: gtk4::Box,
    scroller: gtk4::ScrolledWindow,
    on_activate: OnActivate,
    entry: gtk4::SearchEntry,
) {
    let l = launcher_settings();
    let q = sources::parse(&query);
    let providers = match &state.borrow().only {
        Some((only, for_text)) if *for_text == query => vec![*only],
        _ => sources::providers(&l, q),
    };
    // One provider asked alone lists nothing else.
    let list_apps = state.borrow().only.is_none() && sources::wants_apps(&l, q);
    let asked = q.text().to_string();
    let plain = matches!(q, Query::Plain(_));
    let windows = l.windows && plain;
    // Nothing remote to ask: the local pass already drew all there is.
    if providers.is_empty() && !windows && !list_apps {
        let mut s = state.borrow_mut();
        if !matches!(q, Query::Empty) {
            s.remote.clear();
        }
        drop(s);
        compose(&state);
        rebuild_results_ui(&results_box, &state, &on_activate, &entry, false);
        return;
    }
    let view = WeakView::new(&state, &results_box, &scroller, &entry, &on_activate);
    posture_base_core::spawn::spawn_work(
        move || {
            let (results, daemon) = if providers.is_empty() {
                (Vec::new(), None)
            } else {
                // Twice what shows, so a frecent row just below the cut can
                // rise into it.
                match elephant::query(&asked, &providers, (MAX_VISIBLE_RESULTS * 2) as i32) {
                    Ok(results) => (results, Some(Daemon::Up)),
                    Err(e) => {
                        let daemon = Daemon::from_error(&e);
                        if daemon == Daemon::Down {
                            log::warn!("Elephant query failed: {}", e);
                        }
                        (Vec::new(), Some(daemon))
                    }
                }
            };
            let mut found = if list_apps {
                apps::search(&asked)
            } else {
                apps::Found::default()
            };
            // A subtitle is words, never a path (R1-21).
            let words = |rows: Vec<SearchResult>| -> Vec<SearchResult> {
                rows.into_iter().map(sources::words_only).collect()
            };
            let results = words(results);
            found.named = words(found.named);
            found.described = words(found.described);
            // An app already open offers its windows first.
            let running = if windows {
                windows::running_windows(&asked, found.named.iter().chain(&found.described))
            } else {
                Vec::new()
            };
            (running, found, results, daemon)
        },
        move |(mut running, found, results, daemon)| {
            let Some((state, results_box, scroller, entry, on_activate)) = view.upgrade() else {
                return;
            };
            // A newer query superseded this one while it ran — drop the results.
            if generation != state.borrow().query_generation {
                return;
            }
            // Whether elephant answered, when it was asked.
            if let Some(daemon) = daemon {
                state.borrow_mut().daemon = daemon;
            }
            let l = launcher_settings();
            let now = frecency::now();
            let ranked = apps::with_others(found, results, |rows| {
                if l.frecency {
                    frecency::with(|f| f.rank(rows.clone(), now)).unwrap_or(rows)
                } else {
                    rows
                }
            });
            let mut remote = if matches!(q_kind(&query), Kind::Empty) {
                // The frecent rows first, then elephant's list without them.
                let frecent = frecent_rows();
                let seen: std::collections::HashSet<String> = frecent
                    .iter()
                    .map(|r| frecency::key(&r.provider, &r.identifier))
                    .collect();
                let mut rows = frecent;
                rows.extend(
                    ranked
                        .into_iter()
                        .filter(|r| !seen.contains(&frecency::key(&r.provider, &r.identifier))),
                );
                rows
            } else {
                ranked
            };
            if let Query::Command(cmd) = sources::parse(&query) {
                remote.retain(|r| !sources::duplicates_run_row(r, cmd));
            }
            remote.truncate(MAX_VISIBLE_RESULTS);
            running.extend(remote);
            {
                let mut s = state.borrow_mut();
                // A web search row is not a match on this computer.
                s.no_match = running.iter().all(|r| r.provider == "websearch")
                    && s.local.is_empty()
                    && s.tail.is_empty();
                s.remote = running;
                s.tabbed = false;
            }
            compose(&state);
            rebuild_results_ui(&results_box, &state, &on_activate, &entry, false);
            log::debug!("launcher: {query:?} answered");
            // A fresh result set selects its first row, so the list has to go
            // back to the top with it — otherwise a search run from halfway
            // down the previous results opens scrolled past the best match.
            scroller.vadjustment().set_value(0.0);
        },
    );
}

/// `Query` borrows the text; the worker's callback needs only the kind.
enum Kind {
    Empty,
    Other,
}

fn q_kind(query: &str) -> Kind {
    match sources::parse(query) {
        Query::Empty => Kind::Empty,
        _ => Kind::Other,
    }
}

fn notify_results(
    state: &Rc<RefCell<LauncherState>>,
    on_activate: &OnActivate,
    is_local_pass: bool,
) {
    let Some(cb) = on_activate.borrow().results.clone() else {
        return;
    };
    let snap = {
        let s = state.borrow();
        SearchSnapshot {
            query: s.query.clone(),
            results: s.results.clone(),
            clear_settings: s.clear_settings.clone(),
            other_settings: s.tail.clone(),
            open_apps: s.open_apps.clone(),
            notice: s.last_notice.clone(),
            is_local_pass,
        }
    };
    cb(&snap);
}

fn rebuild_results_ui(
    results_box: &gtk4::Box,
    state: &Rc<RefCell<LauncherState>>,
    on_activate: &OnActivate,
    entry: &gtk4::SearchEntry,
    is_local_pass: bool,
) {
    // The rows change under the pointer: it selects again only once it
    // moves (R1-15).
    state.borrow_mut().pointer_live = false;
    if state.borrow().headless_list {
        notify_results(state, on_activate, is_local_pass);
        tell_selection(state, on_activate);
        return;
    }
    clear_results_box(results_box);

    let s = state.borrow();
    let selected = s.selected;
    *s.live.borrow_mut() = posture_jump::jump::card::Live::default();

    for (i, result) in s.results.iter().enumerate() {
        let row = if result.provider == WINDOW_PROVIDER {
            window_row(result, i == selected, &mut s.live.borrow_mut(), on_activate)
        } else {
            build_result_row(result, i == selected, on_activate, entry)
        };
        results_box.append(&row);
    }
    drop(s);
    start_live(state);
    notify_results(state, on_activate, is_local_pass);
    tell_selection(state, on_activate);
}

/// Subscribe the running-window rows' `LivePicture`s through the shared
/// `jump::feed::Feed` hub (zero duplicate compositor captures), or drop the
/// subscription when no window rows are on screen.
///
/// The rows are rebuilt on every keystroke; while they show the same windows at
/// the same capture size, the existing `Feed` carries on (delivering into the
/// same `Rc<RefCell<Live>>`), and `Live::add` has already given each new row
/// the window's last cached texture.
fn start_live(state: &Rc<RefCell<LauncherState>>) {
    let s = state.borrow();
    let mut wants = {
        let live = s.live.borrow();
        live.wants(None, live.device_scale())
    };
    wants.sort_by(|a, b| a.id.cmp(&b.id));
    if s.feed.borrow().is_some() && *s.feed_wants.borrow() == wants {
        return;
    }
    s.feed.replace(None);
    *s.feed_wants.borrow_mut() = wants.clone();
    if wants.is_empty() {
        return;
    }
    let fps = posture_jump::jump::view::fps();
    let sub = posture_jump::jump::feed::subscribe(wants, fps, &s.live);
    s.feed.replace(sub);
}

/// A running-window row's picture, at most this box, trailing (R1-14).
const WINDOW_THUMB_W: i32 = 80;
const WINDOW_THUMB_H: i32 = 50;
/// A running-window row stands this tall, for its picture (spec §5.3).
const WINDOW_ROW_H: i32 = 64;

/// A running-window row: the window live where the icon would be, "Go to"
/// its title, and where it is open.
fn window_row(
    result: &SearchResult,
    selected: bool,
    live: &mut posture_jump::jump::card::Live,
    on_activate: &OnActivate,
) -> gtk4::Box {
    let r = posture_ui::ui::row(provider_icon("windows"), &result.text, &result.subtext);
    let row = r.root;
    result_row_style(&row, selected);
    row.set_size_request(-1, WINDOW_ROW_H);
    posture_ui::ui::glyph::adopt(
        &r.icon,
        posture_ui::ui::Text::Title,
        posture_ui::ui::Tone::Muted,
    );
    let picture = posture_jump::jump::card::LivePicture::new();
    picture.set_size_request(WINDOW_THUMB_W, WINDOW_THUMB_H);
    picture.set_valign(gtk4::Align::Center);
    posture_ui::ui::thumb::adopt(&picture);
    if let Some(id) = result.identifier.split_whitespace().nth(1) {
        live.add(id.to_string(), picture.clone());
    }
    // The window live at the row's end; the glyph keeps the icon rail.
    r.end.append(&picture);

    let gesture = gtk4::GestureClick::new();
    let identifier = result.identifier.clone();
    let on_activate = on_activate.clone();
    gesture.connect_released(move |_, _, _, _| {
        activate_async(
            WINDOW_PROVIDER.to_string(),
            identifier.clone(),
            String::new(),
            String::new(),
        );
        if let Some(cb) = on_activate.borrow().done.as_ref() {
            cb();
        }
    });
    row.add_controller(gesture);
    row
}

fn build_result_row(
    result: &SearchResult,
    selected: bool,
    on_activate: &OnActivate,
    entry: &gtk4::SearchEntry,
) -> gtk4::Box {
    // A setting's row says the setting first and where it lives second:
    // "Mode", then "Appearance" in the end slot, rather than the path as
    // one title. The path is the identifier; the name is what was asked
    // for.
    let (title, crumb) = match (
        result.provider == sources::SETTING,
        result.text.rsplit_once(" › "),
    ) {
        (true, Some((place, name))) => (name, Some(place)),
        _ => (result.text.as_str(), None),
    };
    let r = posture_ui::ui::row(row_icon(result), title, &result.subtext);
    let row = r.root.clone();
    result_row_style(&row, selected);
    posture_ui::ui::glyph::adopt(
        &r.icon,
        posture_ui::ui::Text::Title,
        posture_ui::ui::Tone::Muted,
    );
    if let Some(place) = crumb {
        r.end.append(&posture_ui::ui::text(
            place,
            posture_ui::ui::Text::Caption,
            posture_ui::ui::Tone::Faint,
        ));
    }

    // The app's own icon in the glyph's place, when the theme has it.
    if !result.icon.is_empty()
        && !result.icon.contains('/')
        && let Some(display) = gtk4::gdk::Display::default()
    {
        let theme = gtk4::IconTheme::for_display(&display);
        if theme.has_icon(&result.icon) {
            let image = gtk4::Image::builder()
                .icon_name(&result.icon)
                .pixel_size(24)
                .build();
            r.set_icon_image(&image);
        }
    }

    // Only badge non-default providers (websearch, calc, …). The dominant
    // "desktopapplications" source is implied by the surface, so badging every
    // row with it is pure visual noise.
    if result.provider != "desktopapplications" && crumb.is_none() {
        let badge = posture_ui::ui::text(
            provider_label(&result.provider),
            posture_ui::ui::Text::Caption,
            posture_ui::ui::Tone::Faint,
        );
        r.end.append(&badge);
    }

    // Click to activate. The field is held weakly: its own handlers hold
    // the list these rows sit in, and a row holding it back would keep the
    // field, the list and every row.
    let gesture = gtk4::GestureClick::new();
    let item = result.clone();
    let entry = entry.downgrade();
    let on_activate = on_activate.clone();
    gesture.connect_released(move |gesture, _, _, _| {
        if let Some(row) = gesture.widget() {
            hand_off_launch(&item.provider, &row);
        }
        if let Some(entry) = entry.upgrade() {
            activate(&item, &entry, &on_activate);
        }
    });
    row.add_controller(gesture);

    row
}

/// A result row's look: the row component, its selection moving in one frame
/// (`ui::set_instant`: the card's fill is the compositor's key, and a fade from
/// the selected fill back to it spends most of its frames as a dark ghost of
/// the old row).
fn result_row_style(row: &gtk4::Box, selected: bool) {
    posture_ui::ui::set_instant(row, true);
    posture_ui::ui::set_selected(row, selected);
}

/// Move the `selected` class from row `old` to row `new`, returning the row
/// that now carries it so the caller can scroll it into view.
fn update_selection(results_box: &gtk4::Box, old: usize, new: usize) -> Option<gtk4::Widget> {
    let mut selected = None;
    let mut child = results_box.first_child();
    let mut i = 0;
    while let Some(widget) = child {
        if i == old {
            posture_ui::ui::set_selected(&widget, false);
        }
        if i == new {
            posture_ui::ui::set_selected(&widget, true);
            selected = Some(widget.clone());
        }
        child = widget.next_sibling();
        i += 1;
    }
    selected
}

/// Scroll the results list the least amount that puts `row` on screen.
///
/// The rows are plain boxes rather than focusable list rows, and the
/// selection is a CSS class rather than keyboard focus — focus stays in the
/// search entry so typing keeps working while the arrows move through the
/// results. That is the design, but it means GTK's own scroll-to-focus never
/// fires and the viewport used to sit still while the selection walked off
/// the bottom of it.
///
/// `clamp_page` is the same adjustment call GTK's focus handling makes: it
/// scrolls only far enough to bring the range into the page, and does nothing
/// at all when the row is already visible.
fn scroll_row_into_view(
    scroller: &gtk4::ScrolledWindow,
    results_box: &gtk4::Box,
    row: &gtk4::Widget,
) {
    // Bounds in the coordinate space of the scroller's child, which is the
    // space the vertical adjustment measures in.
    let Some(bounds) = row.compute_bounds(results_box) else {
        return;
    };
    let vadj = scroller.vadjustment();
    let top = f64::from(bounds.y()) - SCROLL_MARGIN;
    let bottom = f64::from(bounds.y() + bounds.height()) + SCROLL_MARGIN;
    vadj.clamp_page(top.max(vadj.lower()), bottom.min(vadj.upper()));
}

/// Default action for a result — the first elephant action, or "start".
fn default_action(result: &SearchResult) -> String {
    result
        .actions
        .first()
        .cloned()
        .unwrap_or_else(|| "start".to_string())
}

/// A row's glyph: its provider's, or for a way forward, the kind of
/// answer it narrows to.
fn row_icon(result: &SearchResult) -> &'static str {
    if result.provider != sources::FORWARD {
        return provider_icon(&result.provider);
    }
    match result.identifier.as_str() {
        sources::FORWARD_WEB => provider_icon("websearch"),
        sources::FORWARD_RUN => provider_icon(sources::RUN),
        sources::FORWARD_SETTINGS => provider_icon(sources::SETTING),
        _ => provider_icon("files"),
    }
}

/// The badge a row of `provider` carries.
fn provider_label(provider: &str) -> &str {
    match provider {
        sources::CALC => "calc",
        sources::RUN => "run",
        sources::PAGE => "open",
        sources::ACTION => "do",
        sources::SETTING => "setting",
        sources::FORWARD => "",
        other => other,
    }
}

fn provider_icon(provider: &str) -> &'static str {
    match provider {
        sources::CALC => "󰃬",
        sources::RUN => posture_ui::ui::icons::TERMINAL,
        sources::PAGE | sources::SETTING => "󰒓",
        sources::ACTION => "󱐋",
        "desktopapplications" => "󰀻",
        "runner" => posture_ui::ui::icons::TERMINAL,
        "windows" => "󰖯",
        "clipboard" => "󰅌",
        "calc" | "calculator" => "󰃬",
        "websearch" => "󰖟",
        "files" => "󰈔",
        "menus" => "󰍜",
        "bookmarks" => "󰃃",
        _ => "󰍉",
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_resting_pointer_does_not_select() {
        assert!(!moved_enough((10.0, 10.0), (10.0, 10.0)));
        assert!(!moved_enough((10.0, 10.0), (11.0, 11.0)));
        assert!(moved_enough((10.0, 10.0), (10.0, 13.0)));
    }
    use super::*;

    #[test]
    fn rows_made_here_carry_a_word_and_elephant_rows_their_provider() {
        assert_eq!(provider_label(sources::CALC), "calc");
        assert_eq!(provider_label(sources::RUN), "run");
        assert_eq!(provider_label(sources::PAGE), "open");
        assert_eq!(provider_label(sources::ACTION), "do");
        assert_eq!(provider_label(sources::SETTING), "setting");
        assert_eq!(provider_label("desktopapplications"), "desktopapplications");
    }

    fn result(provider: &str, identifier: &str, text: &str) -> SearchResult {
        SearchResult {
            identifier: identifier.into(),
            text: text.into(),
            subtext: "sub".into(),
            icon: String::new(),
            provider: provider.into(),
            score: 0,
            actions: Vec::new(),
        }
    }

    /// The rows are rebuilt on every keystroke: the ones a rebuild lets go
    /// of, a running window's picture included, must be freed.
    #[test]
    fn rows_a_keystroke_replaces_are_freed() {
        posture_ui::gtk_test::run("launcher rows freed", || {
            let view = LauncherView::new();
            view.install_key_controller(|| {});
            view.state.borrow_mut().results = vec![
                result(WINDOW_PROVIDER, "firefox 42", "Firefox"),
                result("desktopapplications", "firefox.desktop", "Firefox"),
                result(sources::SETTING, "look", "Appearance › Mode"),
                result(sources::CALC, "2", "1+1"),
            ];
            rebuild_results_ui(
                &view.results_box,
                &view.state,
                &view.on_activate,
                &view.entry,
                true,
            );
            let rows: Vec<_> = {
                let mut rows = Vec::new();
                let mut child = view.results_box.first_child();
                while let Some(c) = child {
                    rows.push(posture_ui::gtk_test::watch(&c));
                    child = c.next_sibling();
                }
                rows
            };
            assert_eq!(rows.len(), 4);
            view.state.borrow_mut().results =
                vec![result("desktopapplications", "foot.desktop", "Foot")];
            rebuild_results_ui(
                &view.results_box,
                &view.state,
                &view.on_activate,
                &view.entry,
                true,
            );
            for row in &rows {
                row.assert_gone("a row the keystroke replaced");
            }
        });
    }

    /// The view is built once per host, but its handlers still must not
    /// hold their own widgets: a dropped view, rows and all, is freed.
    #[test]
    fn a_dropped_view_is_freed() {
        posture_ui::gtk_test::run("launcher view freed", || {
            let root = {
                let view = LauncherView::new();
                view.install_key_controller(|| {});
                view.state.borrow_mut().results =
                    vec![result("desktopapplications", "foot.desktop", "Foot")];
                rebuild_results_ui(
                    &view.results_box,
                    &view.state,
                    &view.on_activate,
                    &view.entry,
                    true,
                );
                view.root.clone()
            };
            posture_ui::gtk_test::assert_freed("launcher view", root);
        });
    }

    #[test]
    fn a_row_runs_its_first_action_or_starts() {
        let mut r = SearchResult {
            identifier: "firefox.desktop".into(),
            text: "Firefox".into(),
            subtext: String::new(),
            icon: String::new(),
            provider: "desktopapplications".into(),
            score: 0,
            actions: Vec::new(),
        };
        assert_eq!(default_action(&r), "start");
        r.actions = vec!["new_window".into(), "start".into()];
        assert_eq!(default_action(&r), "new_window");
    }
}
