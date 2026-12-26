//! App launcher: the installed apps, open windows, settings and actions, and
//! what the elephant search daemon adds when it runs.
//!
//! [`LauncherView`] is the search behind the Helm's field: the field, what a
//! query finds and what a result does. It draws no results: the host does,
//! from the [`SearchSnapshot`] it is handed.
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
//! to the ones that still match, so the results follow the typing at once.
//! Elephant's answer for the new query replaces them [`DEBOUNCE_MS`] later,
//! on a worker, ranked by frecency (a hash lookup per row).

mod apps;
mod calc;
pub mod command_stream;
pub mod elephant;
pub mod frecency;
mod protobuf;
pub mod route;
pub mod sources;
mod windows;

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use elephant::{Daemon, SearchResult};

pub use command_stream::{CommandEvent, CommandStream, StreamKind};
pub use sources::{Action, Page, Query, Ran};
pub use windows::{WindowEntry, parse_con_id};

const MAX_VISIBLE_RESULTS: usize = 10;

/// Coalesces a burst of typing into one elephant query. Short, because the
/// list no longer waits for it: the local pass has already redrawn.
const DEBOUNCE_MS: u64 = 40;

/// Frecent rows the empty query opens with, above elephant's app list.
const MAX_FRECENT_ROWS: usize = 6;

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
    /// The view's state, for a row that changes what is asked (a way
    /// forward).
    state: std::rc::Weak<RefCell<LauncherState>>,
    /// Told the full composed result snapshot whenever local or remote results
    /// update (used by the Helm's 3-Lane Triptych).
    results: Option<OnResults>,
}

type OnResults = Rc<dyn Fn(&SearchSnapshot)>;

type OpenSetting = Box<dyn Fn(&str)>;
type RunAction = Box<dyn Fn(&str) -> sources::Ran>;

/// The host's actions, as they stand when a query is typed.
type Actions = Rc<dyn Fn() -> Vec<sources::Action>>;

type OnActivate = Rc<RefCell<Hooks>>;

/// Snapshot of composed search results handed to the host, which draws them, on every local pass and remote response.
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
    query_generation: u64,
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
    /// The app ids with a window open, read once per open (`reset`).
    open_apps: Vec<String>,
}

/// The provider of the rows this launcher adds itself: a window of the app
/// being searched for that is already open. Activating one goes there
/// instead of starting another.
pub const WINDOW_PROVIDER: &str = "posture-window";
/// At most this many running-window rows, above the results.
const MAX_WINDOW_ROWS: usize = 3;

// ── The launcher view ───────────────────────────────────────────────────────

/// The search entry, wired to the local rows and to elephant. Calls the
/// registered `on_activate` callback (if any) right after firing the
/// activation, so the host can hide itself. Cloning shares the same view.
#[derive(Clone)]
pub struct LauncherView {
    entry: gtk4::SearchEntry,
    state: Rc<RefCell<LauncherState>>,
    on_activate: OnActivate,
    /// The host's first look at the field's keys (`set_key_intercept`).
    intercept: KeyIntercept,
}

type KeyIntercept =
    Rc<RefCell<Option<Rc<dyn Fn(gtk4::gdk::Key, gtk4::gdk::ModifierType) -> glib::Propagation>>>>;

impl LauncherView {
    pub fn new() -> Self {
        let entry = gtk4::SearchEntry::builder()
            .placeholder_text("Search")
            .hexpand(true)
            .build();
        posture_ui::ui::entry::adopt(&entry, posture_ui::ui::FieldSize::Large);

        // GtkSearchEntry waits 150 ms after a key before it says the text
        // changed (its `search-delay`); the local rows cost microseconds, so
        // they draw on the key's own frame and only elephant is asked later
        // (DEBOUNCE_MS, on a worker).
        log::debug!("launcher: GTK search delay was {} ms", entry.search_delay());
        entry.set_search_delay(0);

        let view = LauncherView {
            entry,
            state: Rc::new(RefCell::new(LauncherState {
                results: Vec::new(),
                local: Vec::new(),
                clear_settings: Vec::new(),
                tail: Vec::new(),
                last_notice: None,
                settings_host: false,
                remote: Vec::new(),
                pages: Vec::new(),
                actions: None,
                query_generation: 0,
                query: String::new(),
                daemon: Daemon::Up,
                no_match: false,
                only: None,
                open_apps: Vec::new(),
            })),
            on_activate: Rc::default(),
            intercept: Rc::default(),
        };

        view.on_activate.borrow_mut().state = Rc::downgrade(&view.state);
        frecency::load();
        view.wire_search();
        view
    }

    pub fn entry(&self) -> &gtk4::SearchEntry {
        &self.entry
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

    /// Offer the settings and the panel sections by what they do, and open
    /// one through `f` when its row is activated. `f` gets the row's
    /// identifier, a `posture_settings_kit::search::Target` id.
    pub fn set_on_setting<F: Fn(&str) + 'static>(&self, f: F) {
        self.on_activate.borrow_mut().setting = Some(Box::new(f));
        self.state.borrow_mut().settings_host = true;
    }

    /// Register a callback invoked right after an item is activated (the
    /// host hides itself).
    pub fn set_on_activate<F: Fn() + 'static>(&self, f: F) {
        self.on_activate.borrow_mut().done = Some(Box::new(f));
    }

    /// Receive every composed search snapshot (both the 0 ms local pass and
    /// async remote answers) for custom multi-lane rendering.
    pub fn set_on_results(&self, f: impl Fn(&SearchSnapshot) + 'static) {
        self.on_activate.borrow_mut().results = Some(Rc::new(f));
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
                    let asked = {
                        let mut s = state.borrow_mut();
                        s.open_apps = ids;
                        !s.query.is_empty()
                    };
                    if asked && let Some(hooks) = hooks.upgrade() {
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
        }
        compose(&self.state);
        notify_results(&self.state, &self.on_activate, true);
        run_search(
            String::new(),
            bump_generation(&self.state),
            self.state.clone(),
            self.on_activate.clone(),
        );
    }

    pub fn focus_entry(&self) {
        self.entry.grab_focus();
    }

    /// The field's keys, in the capture phase, so they are seen before the
    /// SearchEntry consumes them, and only while the field has focus: a
    /// page's own controls keep GTK's focus movement and activation (Tab
    /// moves the ring, a password field submits on Return). The host sees
    /// each key first (`set_key_intercept`) and gives the arrows, Tab and
    /// Enter their meaning; `on_escape` is called for an Escape it lets by.
    pub fn install_key_controller<E: Fn() + 'static>(&self, on_escape: E) {
        let key_controller = gtk4::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let intercept = self.intercept.clone();
        let entry = self.entry.downgrade();
        let state = Rc::downgrade(&self.state);
        key_controller.connect_key_pressed(move |_, key, _, mods| {
            if let (Some(entry), Some(state)) = (entry.upgrade(), state.upgrade()) {
                catch_up(&entry, &state);
            }
            let first = intercept.borrow().clone();
            if let Some(first) = first
                && first(key, mods) == glib::Propagation::Stop
            {
                return glib::Propagation::Stop;
            }
            if key == gtk4::gdk::Key::Escape {
                on_escape();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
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
        let state = self.state.clone();
        let on_activate = self.on_activate.clone();

        let debounce = Rc::new(posture_base_core::spawn::Timeout::new());

        self.entry.connect_search_changed(move |entry| {
            let query = entry.text().to_string();

            debounce.cancel();

            // This frame: the local rows, and the last answer narrowed to
            // what still matches.
            let started = std::time::Instant::now();
            local_pass(&state, &query);
            notify_results(&state, &on_activate, true);
            log::debug!(
                "launcher: {:?} drawn locally in {:?}",
                query,
                started.elapsed()
            );

            let state_c = state.clone();
            let on_activate_c = on_activate.clone();

            let generation = bump_generation(&state_c);

            debounce.arm(std::time::Duration::from_millis(DEBOUNCE_MS), move || {
                run_search(query, generation, state_c, on_activate_c);
            });
        });
    }
}

impl Default for LauncherView {
    fn default() -> Self {
        Self::new()
    }
}

// ── Shared helpers ──────────────────────────────────────────────────────────

/// Bring the rows up to the text, for a key that acts on them. GTK says from
/// a timer that the text changed, also with a delay of 0: after a slow frame
/// Enter can be handled before that, and would take a row of the text before.
fn catch_up(entry: &gtk4::SearchEntry, state: &Rc<RefCell<LauncherState>>) {
    let behind = state.borrow().query != entry.text().as_str();
    if behind {
        entry.emit_by_name::<()>("search-changed", &[]);
    }
}

fn bump_generation(state: &Rc<RefCell<LauncherState>>) -> u64 {
    let mut s = state.borrow_mut();
    s.query_generation += 1;
    s.query_generation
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

/// `local`, `remote` and `tail` into `results`.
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
    s.last_notice = notice;
    s.results = results;
}

/// The keystroke's own frame: the local rows for `text`, and the previous
/// remote rows narrowed to those whose name still has every query word in
/// it. No IO, and nothing but string compares over a dozen rows.
fn local_pass(state: &Rc<RefCell<LauncherState>>, text: &str) {
    let l = launcher_settings();
    let q = sources::parse(text);
    {
        let mut s = state.borrow_mut();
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

/// What an answer still on its way updates, held weakly. elephant may take
/// its whole `QUERY_DEADLINE`, and the host's callbacks in `on_activate`
/// hold the host: held strongly, one slow answer kept a dropped Helm, whole.
struct WeakView {
    state: std::rc::Weak<RefCell<LauncherState>>,
    on_activate: std::rc::Weak<RefCell<Hooks>>,
}

impl WeakView {
    fn upgrade(&self) -> Option<(Rc<RefCell<LauncherState>>, OnActivate)> {
        Some((self.state.upgrade()?, self.on_activate.upgrade()?))
    }
}

fn run_search(
    query: String,
    generation: u64,
    state: Rc<RefCell<LauncherState>>,
    on_activate: OnActivate,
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
        notify_results(&state, &on_activate, false);
        return;
    }
    let view = WeakView {
        state: Rc::downgrade(&state),
        on_activate: Rc::downgrade(&on_activate),
    };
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
            // A subtitle is words, never a path.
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
            let Some((state, on_activate)) = view.upgrade() else {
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
            }
            compose(&state);
            notify_results(&state, &on_activate, false);
            log::debug!("launcher: {query:?} answered");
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

    /// The view is built once per host, but its handlers still must not
    /// hold their own field: a dropped view is freed, once it has searched.
    #[test]
    fn a_dropped_view_is_freed() {
        posture_ui::gtk_test::run("launcher view freed", || {
            let entry = {
                let view = LauncherView::new();
                view.install_key_controller(|| {});
                view.entry().set_text("1+1");
                // GTK says so from its main loop, which no test turns here.
                view.entry().emit_by_name::<()>("search-changed", &[]);
                assert!(!view.state.borrow().results.is_empty());
                view.entry().clone()
            };
            posture_ui::gtk_test::assert_freed("launcher view", entry);
        });
    }

    /// Text and Enter at once, before GTK's timer and any provider: the main
    /// loop is not turned between them.
    #[test]
    fn enter_acts_on_the_text_as_typed() {
        use glib::translate::IntoGlib;
        use gtk4::gdk::{Key, ModifierType};
        posture_ui::gtk_test::run("enter at once", || {
            let view = LauncherView::new();
            let seen = Rc::new(RefCell::new(Vec::new()));
            {
                let seen = seen.clone();
                let state = Rc::downgrade(&view.state);
                view.set_key_intercept(move |_, _| {
                    let state = state.upgrade().expect("the view");
                    let first = state.borrow().results.first().map(|r| r.text.clone());
                    seen.borrow_mut().push(first);
                    glib::Propagation::Stop
                });
            }
            view.install_key_controller(|| {});
            let keys = view
                .entry()
                .observe_controllers()
                .iter::<glib::Object>()
                .flatten()
                .filter_map(|c| c.downcast::<gtk4::EventControllerKey>().ok())
                .find(|c| c.propagation_phase() == gtk4::PropagationPhase::Capture)
                .expect("the field's keys");
            for sum in ["=1+1", "=20+22"] {
                view.entry().set_text(sum);
                keys.emit_by_name::<bool>(
                    "key-pressed",
                    &[&Key::Return.into_glib(), &0u32, &ModifierType::empty()],
                );
            }
            let seen = seen.borrow();
            for (first, answer) in seen.iter().zip(["2", "42"]) {
                let first = first.as_deref().unwrap_or("no row");
                assert!(first.contains(answer), "{first} is not {answer}");
            }
            assert_eq!(seen.len(), 2);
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
