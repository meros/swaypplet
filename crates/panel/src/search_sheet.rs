//! Single-Slab Inline search stage (`Phase::Search`).
//!
//! Replaces the 3-Lane Triptych with one centered Liquid Glass slab
//! (`Card::Floating`) matching `#viewfinder` width (`680 px`, clamped on narrow
//! outputs) and wrapping tightly to content height:
//! - One unified relevance-ranked list (apps, running apps with `Tab ▸ N`,
//!   `64 px` open-window rows with `100×56` live `LivePicture` thumbnails via
//!   shared `jump::feed::Feed`, quick switches & inhibitors with on-row
//!   `Switch`, inline toggle & compact segmented settings edited in place,
//!   clipboard previews with colour swatches, armed destructive session actions
//!   with 3 s drain bar, and ways forward).
//! - Recessed `--fill-1` Docked Context Tray directly below the list (hidden
//!   when selected row has no overflow context) for inhibitor durations,
//!   running-app window chips, live sliders / >3-choice settings, multi-line or
//!   colour clipboard previews, and destructive open-window warnings.
//! - Fixed-pool quiet contextual footer (hidden on short outputs `< 480 px`
//!   usable height).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;

use posture_jump::jump::card::Live;
use posture_jump::jump::feed::Feed;
use posture_jump::jump::live::Want;
use posture_launcher::elephant::SearchResult;
use posture_launcher::{LauncherView, SearchSnapshot};
use posture_model::store;
use posture_ui::ui::{self, SearchSheetCard};

use crate::OnSettings;
use crate::geometry::StageGeometry;
use crate::grading::PreviewGuard;

mod controls;
mod footer;
mod format;
mod glide;
mod rows;
mod select;
#[cfg(test)]
mod tests;
mod tray;

use controls::sync_controls_from_store;
use footer::sync_footer;
use glide::{ListGlide, on_pointer_motion, update_scroller_budget};
use rows::{RowBinding, rebuild_rows, sync_live_feed};
use tray::{TrayWidget, sync_selection_and_tray};

/// Longest a keystroke's local pass waits for elephant's answer before it is
/// drawn anyway. Each keystroke draws twice: the local rows at once, then
/// elephant's ranked list ~40 ms+ later, usually with other rows in another
/// order and another height. Drawing both made the list jump on every key;
/// holding the first lets the second replace the old list in one step. The
/// wait does not restart per key, so fast typing still updates the list
/// every `LOCAL_HOLD_MS` from the newest local pass.
const LOCAL_HOLD_MS: u64 = 140;

/// What `Tab` in `Phase::Search` can drill into in `Phase::CinemaScope`.
#[derive(Clone, Debug)]
pub enum CinemaTrigger {
    /// Selected row is a running app (`Tab ▸ N`): show all its open windows.
    App(SearchResult),
    /// Selected row is a direct open-window match: open CinemaScope focused on
    /// `con_id`.
    Window { query: String, con_id: i64 },
}

/// Callback returning `(is_active, glyph, live_subtitle)` for a quick switch.
pub type SwitchStateFn = Rc<dyn Fn(&str) -> Option<(bool, &'static str, String)>>;
/// Callback toggling a quick switch in place, returning `(is_active, live_subtitle)`.
pub type ToggleSwitchFn = Rc<dyn Fn(&str) -> Option<(bool, String)>>;
/// Callback arming an inhibitor (`"No Sleep"` / `"No Lock"`) for `minutes` (`None` = until off).
pub type ArmInhibitorFn = Rc<dyn Fn(&str, Option<u32>)>;

/// Host callbacks wiring `SearchSheet` to Helm's live quick switches,
/// inhibitors, destructive-arming state, and Settings window.
#[derive(Clone)]
pub struct QuickHost {
    /// Return `Some((is_active, glyph, live_subtitle))` if `action_id` is a
    /// quick switch (`tile:*` or `dnd`).
    pub switch_state: SwitchStateFn,
    /// Toggle a quick switch directly in place when its on-row `Switch` is
    /// clicked, returning the new `(active, subtitle)` line.
    pub toggle_switch: ToggleSwitchFn,
    /// Arm an inhibitor (`"No Sleep"` / `"No Lock"`) for `minutes` (`None` =
    /// until off) and hide Helm.
    pub arm_inhibitor: ArmInhibitorFn,
    /// Whether destructive action `id` is currently armed (`ui::ARMED`).
    pub is_armed: Rc<dyn Fn(&str) -> bool>,
    /// Open `SettingsWindow` (`Shift+Enter` on any setting row).
    pub on_settings: OnSettings,
}

struct State {
    items: Vec<SearchResult>,
    rows: Vec<RowBinding>,
    selected: usize,
    open_apps: Vec<String>,
    query: String,
    notice: Option<String>,
    visible: bool,
    alt_held: bool,
    geom: StageGeometry,
    pointer: Option<(f64, f64)>,
    pointer_live: bool,
    tray: TrayWidget,
    tray_key: Option<String>,
    tray_focus: bool,
    tray_chip_idx: usize,
    app_windows: Vec<SearchResult>,
    app_windows_for: Option<String>,
    app_windows_gen: u64,
    destructive_counts: Option<Vec<(String, usize)>>,
    destructive_gen: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            open_apps: Vec::new(),
            query: String::new(),
            notice: None,
            visible: false,
            alt_held: false,
            geom: StageGeometry::compute(1440.0, 900.0),
            pointer: None,
            pointer_live: false,
            tray: TrayWidget::None,
            tray_key: None,
            tray_focus: false,
            tray_chip_idx: 0,
            app_windows: Vec::new(),
            app_windows_for: None,
            app_windows_gen: 0,
            destructive_counts: None,
            destructive_gen: 0,
        }
    }
}

struct SearchSheetInner {
    card: SearchSheetCard,
    state: RefCell<State>,
    /// Separate `RefCell` so `store::watch` never collides with `PreviewGuard`
    /// calling `store::set_key` during live slider scrubbing.
    preview: RefCell<PreviewGuard>,
    syncing: Cell<bool>,
    live: Rc<RefCell<Live>>,
    feed: RefCell<Option<Feed>>,
    feed_wants: RefCell<Vec<Want>>,
    launcher: std::rc::Weak<LauncherView>,
    host: QuickHost,
    /// A local pass held back for elephant's answer ([`LOCAL_HOLD_MS`]).
    pending: RefCell<Option<SearchSnapshot>>,
    hold: posture_base_core::spawn::Timeout,
    holding: Cell<bool>,
    /// The list's height easing between result sets.
    glide: ListGlide,
}

/// Controller for the single floating Liquid Glass search slab (`Phase::Search`).
#[derive(Clone)]
pub struct SearchSheet {
    inner: Rc<SearchSheetInner>,
}

impl SearchSheet {
    pub fn new(launcher: &Rc<LauncherView>, host: QuickHost) -> Self {
        let card = ui::search_sheet();
        card.root.set_visible(false);

        let inner = Rc::new(SearchSheetInner {
            card: card.clone(),
            state: RefCell::new(State::default()),
            preview: RefCell::new(PreviewGuard::new()),
            syncing: Cell::new(false),
            live: Rc::default(),
            feed: RefCell::default(),
            feed_wants: RefCell::default(),
            launcher: Rc::downgrade(launcher),
            host,
            pending: RefCell::default(),
            hold: posture_base_core::spawn::Timeout::new(),
            holding: Cell::new(false),
            glide: ListGlide::default(),
        });

        // POINTER_SLOP hover protection on the results list.
        {
            let motion = gtk4::EventControllerMotion::new();
            let weak = Rc::downgrade(&inner);
            motion.connect_motion(move |_, x, y| {
                if let Some(inner) = weak.upgrade() {
                    on_pointer_motion(&inner, x, y);
                }
            });
            let weak = Rc::downgrade(&inner);
            motion.connect_leave(move |_| {
                if let Some(inner) = weak.upgrade() {
                    let mut s = inner.state.borrow_mut();
                    s.pointer = None;
                    s.pointer_live = false;
                }
            });
            inner.card.list.add_controller(motion);
        }

        // Keep on-row inline settings and tray sliders synced when store updates.
        {
            let weak = Rc::downgrade(&inner);
            store::watch(&inner.card.root, move |_| {
                if let Some(inner) = weak.upgrade()
                    && inner.state.borrow().visible
                {
                    sync_controls_from_store(&inner);
                }
            });
        }

        Self { inner }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.inner.card.root
    }

    /// Show or hide the Search slab and update layout geometry constraints.
    pub fn set_visible(&self, shown: bool, g: StageGeometry) {
        {
            let mut s = self.inner.state.borrow_mut();
            s.visible = shown;
            s.geom = g;
            if !shown {
                s.tray_focus = false;
            }
        }
        self.inner.card.root.set_visible(shown);
        self.inner.card.footer.set_visible(g.search_show_footer);
        if shown {
            update_scroller_budget(&self.inner);
            sync_live_feed(&self.inner);
        } else {
            drop_pending(&self.inner);
            self.inner.glide.stop(&self.inner);
            self.stop_capture();
            self.commit_preview();
        }
    }

    /// Stop all live window thumbnail captures immediately (on hide, unmap,
    /// phase exit, or drop).
    pub fn stop_capture(&self) {
        self.inner.feed.replace(None);
        self.inner.feed_wants.borrow_mut().clear();
        *self.inner.live.borrow_mut() = Live::default();
    }

    /// Commit and tear down any active `PreviewGuard` (e.g. `night_light.night_k`
    /// slider preview inside the Search slab).
    pub fn commit_preview(&self) {
        if self.inner.preview.borrow().is_active() {
            self.inner.preview.borrow_mut().commit_and_exit();
        }
    }

    /// Clear cached results and stop captures (called on open/reset).
    pub fn reset(&self) {
        drop_pending(&self.inner);
        self.inner.glide.stop(&self.inner);
        self.stop_capture();
        self.commit_preview();
        self.set_alt_hints(false);
        {
            let mut s = self.inner.state.borrow_mut();
            s.items.clear();
            s.rows.clear();
            s.selected = 0;
            s.query.clear();
            s.notice = None;
            s.pointer = None;
            s.pointer_live = false;
            s.tray = TrayWidget::None;
            s.tray_key = None;
            s.tray_focus = false;
            s.tray_chip_idx = 0;
            s.app_windows.clear();
            s.app_windows_for = None;
            s.app_windows_gen = s.app_windows_gen.wrapping_add(1);
            s.destructive_counts = None;
            s.destructive_gen = s.destructive_gen.wrapping_add(1);
        }
        ui::clear_children(&self.inner.card.list);
        ui::clear_children(&self.inner.card.tray);
        self.inner.card.tray.set_visible(false);
        ui::set_search_tray_focused(&self.inner.card.tray, false);
        ui::set_search_tray_warn(&self.inner.card.tray, false);
        self.inner.card.notice.set_visible(false);
        ui::set_search_footer_hints(&self.inner.card, &[], "");
    }

    /// Illuminate or hide `Alt+1..9` direct-fire keycaps (hidden at rest).
    pub fn set_alt_hints(&self, held: bool) {
        let caps: Vec<gtk4::Label> = {
            let mut s = self.inner.state.borrow_mut();
            if s.alt_held == held {
                return;
            }
            s.alt_held = held;
            s.rows.iter().take(9).map(|r| r.alt_cap.clone()).collect()
        };
        ui::set_alt_hints(&self.inner.card.root, held);
        for cap in caps {
            cap.set_visible(held);
        }
        sync_footer(&self.inner);
    }

    /// Update the unified list, live thumbnails, Docked Context Tray, and
    /// footer from a fresh `SearchSnapshot`. A local pass while rows show
    /// waits for elephant's answer ([`LOCAL_HOLD_MS`]); elephant's answer
    /// is drawn at once, in place of any pass still waiting.
    pub fn update(&self, snap: &SearchSnapshot) {
        let showing = !self.inner.state.borrow().rows.is_empty();
        if snap.is_local_pass && showing {
            self.inner.pending.replace(Some(snap.clone()));
            if !self.inner.holding.replace(true) {
                let weak = Rc::downgrade(&self.inner);
                self.inner
                    .hold
                    .arm(Duration::from_millis(LOCAL_HOLD_MS), move || {
                        if let Some(inner) = weak.upgrade() {
                            hold_elapsed(&inner);
                        }
                    });
            }
            return;
        }
        log::debug!(
            "search sheet: {:?} drawn ({} pass)",
            snap.query,
            if snap.is_local_pass {
                "local"
            } else {
                "elephant"
            }
        );
        drop_pending(&self.inner);
        apply_snapshot(&self.inner, snap);
    }

    /// Draw a held local pass now, before a key acts on the list, so it
    /// acts on the rows for what is typed.
    fn flush(&self) {
        flush_pending(&self.inner);
    }
}

fn drop_pending(inner: &Rc<SearchSheetInner>) {
    inner.hold.cancel();
    inner.holding.set(false);
    inner.pending.borrow_mut().take();
}

/// The hold ran out before elephant answered. A local pass with rows is
/// drawn; one with none is not: it would fold the list away for the
/// moment until elephant's rows unfold it again, so the rows showing stay
/// until elephant answers (it always does, with an empty list when down).
fn hold_elapsed(inner: &Rc<SearchSheetInner>) {
    inner.holding.set(false);
    let empty = inner
        .pending
        .borrow()
        .as_ref()
        .is_some_and(|snap| snap.results.is_empty() && snap.notice.is_none());
    if !empty {
        flush_pending(inner);
    }
}

fn flush_pending(inner: &Rc<SearchSheetInner>) {
    inner.hold.cancel();
    inner.holding.set(false);
    let snap = inner.pending.borrow_mut().take();
    if let Some(snap) = snap {
        log::debug!("search sheet: {:?} drawn (held local pass)", snap.query);
        apply_snapshot(inner, &snap);
    }
}

fn apply_snapshot(inner: &Rc<SearchSheetInner>, snap: &SearchSnapshot) {
    {
        let this = SearchSheet {
            inner: inner.clone(),
        };
        let (preserve_selected_id, was_tray_focused) = {
            let s = this.inner.state.borrow();
            let id = if s.query == snap.query && s.selected > 0 {
                s.items
                    .get(s.selected)
                    .map(|r| (r.provider.clone(), r.identifier.clone()))
            } else {
                None
            };
            (id, s.query == snap.query && s.tray_focus)
        };

        let new_selected = preserve_selected_id
            .and_then(|(prov, id)| {
                snap.results
                    .iter()
                    .position(|r| r.provider == prov && r.identifier == id)
            })
            .unwrap_or(0);

        {
            let mut s = this.inner.state.borrow_mut();
            s.query = snap.query.clone();
            s.notice = snap.notice.clone();
            s.open_apps = snap.open_apps.clone();
            s.items = snap.results.clone();
            s.selected = new_selected.min(s.items.len().saturating_sub(1));
            s.pointer_live = false;
            if !was_tray_focused {
                s.tray_focus = false;
            }
        }

        let from = inner.glide.shown_height(inner);
        rebuild_rows(&this.inner);
        sync_selection_and_tray(&this.inner, false);
        update_scroller_budget(&this.inner);
        inner.glide.to_content(inner, from);
    }
}
