//! Responsive 3-Lane Triptych wired to `LauncherView` search results.
//!
//! Three air-gapped `Card::Floating` slabs mounted directly in `SpatialStage`:
//! - **Left (`26%`):** Matched Settings, Quick Controls (`ACTION`), and Pages.
//! - **Center (`46%`):** Ranked Apps & Open Windows (`Tab ▸ N` badge on
//!   running apps, `Alt+1..9` direct fire).
//! - **Right (`28%`):** Contextual Preview (instant calc readout, open windows
//!   of the selected running app, secondary clipboard/file/web hits, and
//!   selected-item context + key hints).
//!
//! Collapses cleanly to 2 columns below `960 px` and 1 unified column below
//! `700 px`, preserving every result and protecting selection with
//! `POINTER_SLOP = 2.0 px` across all lanes.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_launcher::elephant::SearchResult;
use swaypplet_launcher::{LauncherView, SearchSnapshot, WINDOW_PROVIDER, sources};
use swaypplet_ui::ui::{self, Pose, Reticle, ReticleRadius, SpatialStage, Text, Tone};

use crate::phase::{Phase, TriptychCols};

/// Minimum pointer travel (px) after a lane rebuild before hover may steal
/// keyboard selection (R1-15 / spec §2.5).
pub const POINTER_SLOP: f64 = 2.0;

/// Scroll margin so the selected row never sits flush against the edge fade.
const SCROLL_MARGIN: f64 = ui::SCROLL_FADE as f64;

/// What `Tab` in `Triptych` can drill into in `Phase::CinemaScope`.
#[derive(Clone, Debug)]
pub enum CinemaTrigger {
    /// Selected row is a running app (`Tab ▸ N`): show all its open windows.
    App(SearchResult),
    /// Selected row is a direct open-window match: open CinemaScope focused on
    /// `con_id`.
    Window { query: String, con_id: i64 },
}

/// Which Triptych lane owns keyboard navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneId {
    Left = 0,
    Center = 1,
    Right = 2,
}

impl LaneId {
    const ALL: [LaneId; 3] = [LaneId::Left, LaneId::Center, LaneId::Right];

    fn idx(self) -> usize {
        self as usize
    }
}

/// Pure result partition across the 3 lanes for a given responsive column mode.
#[derive(Clone, Debug, Default)]
pub struct Partition {
    pub left: Vec<SearchResult>,
    pub center: Vec<SearchResult>,
    pub right_calc: Option<SearchResult>,
    pub right_secondary: Vec<SearchResult>,
}

/// Partition `snap.results` into Left, Center, and Right buckets for `cols`.
pub fn partition_results(snap: &SearchSnapshot, cols: TriptychCols) -> Partition {
    let mut out = Partition::default();
    match cols {
        TriptychCols::One => {
            out.center = snap.results.clone();
        }
        TriptychCols::Two => {
            for r in &snap.results {
                if is_left_provider(&r.provider) {
                    out.left.push(r.clone());
                } else {
                    out.center.push(r.clone());
                }
            }
        }
        TriptychCols::Three => {
            for r in &snap.results {
                if is_left_provider(&r.provider) {
                    out.left.push(r.clone());
                } else if is_calc_provider(&r.provider) {
                    if out.right_calc.is_none() {
                        out.right_calc = Some(r.clone());
                    }
                } else if is_right_secondary_provider(&r.provider) {
                    out.right_secondary.push(r.clone());
                } else {
                    out.center.push(r.clone());
                }
            }
        }
    }
    out
}

fn is_left_provider(provider: &str) -> bool {
    matches!(provider, sources::SETTING | sources::ACTION | sources::PAGE)
}

fn is_calc_provider(provider: &str) -> bool {
    matches!(provider, sources::CALC | "calc" | "calculator")
}

fn is_right_secondary_provider(provider: &str) -> bool {
    matches!(
        provider,
        "clipboard" | "files" | "bookmarks" | "websearch" | "symbols" | "unicode"
    )
}

/// Pointer slop helper shared across all three lanes.
pub fn moved_enough(from: (f64, f64), to: (f64, f64)) -> bool {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    dx * dx + dy * dy > POINTER_SLOP * POINTER_SLOP
}

/// Pure lane-cycling order: from `current`, step forward (`Tab`) or backward
/// (`Shift+Tab`) through visible non-empty lanes (`Center -> Right -> Left`).
pub fn next_lane(current: LaneId, forward: bool, available: [bool; 3]) -> LaneId {
    const ORDER: [LaneId; 3] = [LaneId::Center, LaneId::Right, LaneId::Left];
    let pos = ORDER.iter().position(|&id| id == current).unwrap_or(0);
    for step in 1..=ORDER.len() {
        let next_idx = if forward {
            (pos + step) % ORDER.len()
        } else {
            (pos + ORDER.len() - step) % ORDER.len()
        };
        let candidate = ORDER[next_idx];
        if available[candidate.idx()] {
            return candidate;
        }
    }
    current
}

#[derive(Default)]
struct LaneState {
    items: Vec<SearchResult>,
    /// Row widgets matching `items` 1:1 (for selection updates, scrolling, and
    /// Reticle tracking without touching non-selectable headers/preview cards).
    rows: Vec<gtk4::Box>,
    selected: usize,
    pointer: Option<(f64, f64)>,
    pointer_live: bool,
}

struct TriptychInner {
    lanes: [ui::Lane; 3],
    state: RefCell<State>,
    launcher: std::rc::Weak<LauncherView>,
    stage: gtk4::glib::WeakRef<SpatialStage>,
    reticle: Reticle,
}

struct State {
    cols: TriptychCols,
    active: LaneId,
    phase: Phase,
    lanes: [LaneState; 3],
    open_apps: Vec<String>,
    query: String,
    notice: Option<String>,
    last_snapshot: Option<SearchSnapshot>,
    right_calc: Option<SearchResult>,
    right_secondary: Vec<SearchResult>,
    app_windows: Vec<SearchResult>,
    app_windows_for: Option<String>,
    app_windows_gen: u64,
    alt_held: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            cols: TriptychCols::Three,
            active: LaneId::Center,
            phase: Phase::Rest,
            lanes: [
                LaneState::default(),
                LaneState::default(),
                LaneState::default(),
            ],
            open_apps: Vec::new(),
            query: String::new(),
            notice: None,
            last_snapshot: None,
            right_calc: None,
            right_secondary: Vec::new(),
            app_windows: Vec::new(),
            app_windows_for: None,
            app_windows_gen: 0,
            alt_held: false,
        }
    }
}

/// The responsive 3-Lane Triptych controller.
#[derive(Clone)]
pub struct Triptych {
    inner: Rc<TriptychInner>,
}

impl Triptych {
    pub fn new(launcher: &Rc<LauncherView>, stage: &SpatialStage, reticle: Reticle) -> Self {
        let left = ui::lane("Settings & Controls");
        let center = ui::lane("Apps & Windows");
        let right = ui::lane("Context");

        let inner = Rc::new(TriptychInner {
            lanes: [left, center, right],
            state: RefCell::new(State::default()),
            launcher: Rc::downgrade(launcher),
            stage: stage.downgrade(),
            reticle,
        });

        // Install POINTER_SLOP motion controllers on every lane body.
        for lane_id in LaneId::ALL {
            let motion = gtk4::EventControllerMotion::new();
            let weak = Rc::downgrade(&inner);
            motion.connect_motion(move |_, x, y| {
                if let Some(inner) = weak.upgrade() {
                    on_pointer_motion(&inner, lane_id, x, y);
                }
            });
            let weak = Rc::downgrade(&inner);
            motion.connect_leave(move |_| {
                if let Some(inner) = weak.upgrade() {
                    let mut s = inner.state.borrow_mut();
                    let lane = &mut s.lanes[lane_id.idx()];
                    lane.pointer = None;
                    lane.pointer_live = false;
                }
            });
            inner.lanes[lane_id.idx()].body.add_controller(motion);
        }

        Self { inner }
    }

    pub fn left_widget(&self) -> &gtk4::Box {
        &self.inner.lanes[LaneId::Left.idx()].root
    }

    pub fn center_widget(&self) -> &gtk4::Box {
        &self.inner.lanes[LaneId::Center.idx()].root
    }

    pub fn right_widget(&self) -> &gtk4::Box {
        &self.inner.lanes[LaneId::Right.idx()].root
    }

    /// Set visibility of all 3 slabs according to whether the Triptych is on
    /// screen and the active responsive column count.
    pub fn set_visible_for(&self, shown: bool, cols: TriptychCols) {
        let changed_cols = {
            let mut s = self.inner.state.borrow_mut();
            let prev = s.cols;
            s.cols = cols;
            prev != cols
        };
        self.inner.lanes[LaneId::Left.idx()]
            .root
            .set_visible(shown && cols != TriptychCols::One);
        self.inner.lanes[LaneId::Center.idx()]
            .root
            .set_visible(shown);
        self.inner.lanes[LaneId::Right.idx()]
            .root
            .set_visible(shown && cols == TriptychCols::Three);
        if !shown {
            self.inner.reticle.hide();
        } else if changed_cols {
            let snap = self.inner.state.borrow().last_snapshot.clone();
            if let Some(snap) = snap {
                self.update(&snap);
            }
        }
    }

    /// Inform the Triptych of the currently committed `Phase` (for example,
    /// latching into `GradingRail` focuses the Settings lane, and `Monolith`
    /// focuses the Calc lane).
    pub fn set_phase(&self, phase: Phase) {
        let mut s = self.inner.state.borrow_mut();
        s.phase = phase;
        let want = match phase {
            Phase::GradingRail if !s.lanes[LaneId::Left.idx()].items.is_empty() => {
                Some(LaneId::Left)
            }
            Phase::Monolith if !s.lanes[LaneId::Right.idx()].items.is_empty() => {
                Some(LaneId::Right)
            }
            // Released from GradingRail (an app match arrived): hand focus
            // back to the Apps lane the last update picked Settings over.
            Phase::Triptych
                if s.active == LaneId::Left
                    && !s.lanes[LaneId::Center.idx()].items.is_empty() =>
            {
                Some(LaneId::Center)
            }
            _ => None,
        };
        if let Some(lane_id) = want
            && lane_visible(s.cols, lane_id)
        {
            s.active = lane_id;
            drop(s);
            sync_selection_styles(&self.inner);
            schedule_reticle(&self.inner, false);
        }
    }

    /// Clear cached results and hide the focus reticle (called on open/reset).
    pub fn reset(&self) {
        {
            let mut s = self.inner.state.borrow_mut();
            s.active = LaneId::Center;
            s.query.clear();
            s.notice = None;
            s.last_snapshot = None;
            s.right_calc = None;
            s.right_secondary.clear();
            s.app_windows.clear();
            s.app_windows_for = None;
            s.app_windows_gen = s.app_windows_gen.wrapping_add(1);
            for lane in &mut s.lanes {
                lane.items.clear();
                lane.rows.clear();
                lane.selected = 0;
                lane.pointer = None;
                lane.pointer_live = false;
            }
        }
        for lane in &self.inner.lanes {
            ui::clear_children(&lane.body);
            lane.count.set_visible(false);
            ui::set_lane_active(&lane.root, false);
        }
        self.set_alt_hints(false);
        self.inner.reticle.hide();
    }

    /// Illuminate or dim `Alt+1..9` direct-fire keycap badges across all lanes.
    pub fn set_alt_hints(&self, held: bool) {
        let mut s = self.inner.state.borrow_mut();
        if s.alt_held == held {
            return;
        }
        s.alt_held = held;
        drop(s);
        for lane in &self.inner.lanes {
            ui::set_alt_hints(&lane.root, held);
        }
    }

    /// Update all 3 lanes from a fresh `LauncherView` search snapshot.
    pub fn update(&self, snap: &SearchSnapshot) {
        let cols = self.inner.state.borrow().cols;
        let part = partition_results(snap, cols);

        {
            let mut s = self.inner.state.borrow_mut();
            s.query = snap.query.clone();
            s.notice = snap.notice.clone();
            s.open_apps = snap.open_apps.clone();
            s.last_snapshot = Some(snap.clone());
            s.right_calc = part.right_calc.clone();
            s.right_secondary = part.right_secondary.clone();
            s.lanes[LaneId::Left.idx()].items = part.left;
            s.lanes[LaneId::Left.idx()].selected = 0;
            s.lanes[LaneId::Left.idx()].pointer_live = false;
            s.lanes[LaneId::Center.idx()].items = part.center;
            s.lanes[LaneId::Center.idx()].selected = 0;
            s.lanes[LaneId::Center.idx()].pointer_live = false;
            s.lanes[LaneId::Right.idx()].pointer_live = false;

            // Keep previously fetched open windows only if the selected Center
            // app has not changed.
            let selected_app = selected_running_app(&s);
            if selected_app.as_ref().map(|a| a.identifier.as_str()) != s.app_windows_for.as_deref()
            {
                s.app_windows.clear();
                s.app_windows_for = None;
                s.app_windows_gen = s.app_windows_gen.wrapping_add(1);
            }

            rebuild_right_items(&mut s);

            // Pick the most natural active lane for this result set.
            let left_non_empty =
                lane_visible(s.cols, LaneId::Left) && !s.lanes[LaneId::Left.idx()].items.is_empty();
            let center_non_empty = !s.lanes[LaneId::Center.idx()].items.is_empty();
            let right_non_empty = lane_visible(s.cols, LaneId::Right)
                && !s.lanes[LaneId::Right.idx()].items.is_empty();

            s.active = if s.phase == Phase::GradingRail && left_non_empty {
                LaneId::Left
            } else if s.right_calc.is_some() && right_non_empty && !center_non_empty {
                LaneId::Right
            } else if center_non_empty {
                LaneId::Center
            } else if left_non_empty {
                LaneId::Left
            } else if right_non_empty {
                LaneId::Right
            } else {
                LaneId::Center
            };
        }

        rebuild_lane_widgets(&self.inner, LaneId::Left);
        rebuild_lane_widgets(&self.inner, LaneId::Center);
        rebuild_right_widgets(&self.inner);
        sync_selection_styles(&self.inner);
        refresh_selected_app_windows(&self.inner);
        schedule_reticle(&self.inner, false);
    }

    /// Move keyboard selection up or down inside the active lane.
    pub fn move_selection(&self, delta: i32) {
        let (lane_id, changed_center, row_to_scroll) = {
            let mut s = self.inner.state.borrow_mut();
            let active = s.active;
            let lane = &mut s.lanes[active.idx()];
            if lane.items.is_empty() {
                return;
            }
            let len = lane.items.len();
            let old = lane.selected;
            let new = if delta < 0 {
                old.saturating_sub((-delta) as usize)
            } else {
                (old + delta as usize).min(len - 1)
            };
            if new == old {
                return;
            }
            lane.selected = new;
            let row = lane.rows.get(new).cloned();
            (active, active == LaneId::Center, row)
        };

        sync_selection_styles(&self.inner);
        if let Some(row) = row_to_scroll {
            let ui_lane = &self.inner.lanes[lane_id.idx()];
            scroll_row_into_view(&ui_lane.scroller, &ui_lane.body, row.upcast_ref());
        }
        if changed_center {
            refresh_selected_app_windows(&self.inner);
            rebuild_right_widgets(&self.inner);
            sync_selection_styles(&self.inner);
        }
        schedule_reticle(&self.inner, false);
    }

    /// Cycle keyboard focus across visible non-empty lanes (`Tab` / `Shift+Tab`).
    pub fn cycle_lane(&self, forward: bool) -> bool {
        let changed = {
            let mut s = self.inner.state.borrow_mut();
            let avail = [
                lane_visible(s.cols, LaneId::Left) && !s.lanes[LaneId::Left.idx()].items.is_empty(),
                !s.lanes[LaneId::Center.idx()].items.is_empty(),
                lane_visible(s.cols, LaneId::Right)
                    && !s.lanes[LaneId::Right.idx()].items.is_empty(),
            ];
            let next = next_lane(s.active, forward, avail);
            let moved = next != s.active;
            s.active = next;
            moved
        };
        if changed {
            sync_selection_styles(&self.inner);
            let active = self.inner.state.borrow().active;
            let row = self.inner.state.borrow().lanes[active.idx()]
                .rows
                .get(self.inner.state.borrow().lanes[active.idx()].selected)
                .cloned();
            if let Some(row) = row {
                let ui_lane = &self.inner.lanes[active.idx()];
                scroll_row_into_view(&ui_lane.scroller, &ui_lane.body, row.upcast_ref());
            }
            schedule_reticle(&self.inner, false);
        }
        changed
    }

    /// Activate the currently selected item in the active lane (`Enter`).
    pub fn activate_selected(&self) -> bool {
        let target = {
            let s = self.inner.state.borrow();
            let lane = &s.lanes[s.active.idx()];
            lane.items
                .get(lane.selected)
                .cloned()
                .map(|item| (item, lane.rows.get(lane.selected).cloned()))
        };
        let Some((item, row)) = target else {
            return false;
        };
        if let Some(launcher) = self.inner.launcher.upgrade() {
            launcher.activate_result(&item, row.as_ref().map(|r| r.upcast_ref()));
            true
        } else {
            false
        }
    }

    /// Direct-fire the `index`th (`0..9`) item in the active lane (`Alt+1..9`),
    /// falling back to `Center` if the active lane has fewer entries.
    pub fn activate_index(&self, index: usize) -> bool {
        let target = {
            let s = self.inner.state.borrow();
            let active = &s.lanes[s.active.idx()];
            let from_active = active
                .items
                .get(index)
                .cloned()
                .map(|item| (item, active.rows.get(index).cloned()));
            from_active.or_else(|| {
                let center = &s.lanes[LaneId::Center.idx()];
                center
                    .items
                    .get(index)
                    .cloned()
                    .map(|item| (item, center.rows.get(index).cloned()))
            })
        };
        let Some((item, row)) = target else {
            return false;
        };
        if let Some(launcher) = self.inner.launcher.upgrade() {
            launcher.activate_result(&item, row.as_ref().map(|r| r.upcast_ref()));
            true
        } else {
            false
        }
    }

    /// Whether the currently selected Triptych item can drill into
    /// `Phase::CinemaScope` on `Tab` (a running application with open windows,
    /// or a direct open-window match).
    pub fn cinema_trigger(&self) -> Option<CinemaTrigger> {
        let s = self.inner.state.borrow();
        let lane = &s.lanes[s.active.idx()];
        let item = lane.items.get(lane.selected)?;
        if item.provider == "desktopapplications"
            && swaypplet_launcher::open_window_count(item, &s.open_apps) > 0
        {
            return Some(CinemaTrigger::App(item.clone()));
        }
        if item.provider == WINDOW_PROVIDER
            && let Some(con_id) = swaypplet_launcher::parse_con_id(&item.identifier)
        {
            return Some(CinemaTrigger::Window {
                query: s.query.clone(),
                con_id,
            });
        }
        None
    }

    /// Re-snap the focus reticle after a stage resize so it stays locked to
    /// the active row without trailing behind.
    pub fn resnap_reticle(&self) {
        schedule_reticle(&self.inner, true);
    }
}

fn lane_visible(cols: TriptychCols, lane: LaneId) -> bool {
    matches!(
        (cols, lane),
        (TriptychCols::Three, _)
            | (TriptychCols::Two, LaneId::Left | LaneId::Center)
            | (TriptychCols::One, LaneId::Center)
    )
}

/// If the currently selected Center item is a running app with open windows,
/// return it so the Right lane can display its live open windows.
fn selected_running_app(s: &State) -> Option<SearchResult> {
    if s.cols != TriptychCols::Three {
        return None;
    }
    let center = &s.lanes[LaneId::Center.idx()];
    let item = center.items.get(center.selected)?;
    if item.provider == "desktopapplications"
        && swaypplet_launcher::open_window_count(item, &s.open_apps) > 0
    {
        Some(item.clone())
    } else {
        None
    }
}

/// Assemble the Right lane's selectable item list: calc hit, open windows of
/// the selected app, then secondary hits (clipboard, files, bookmarks, web).
fn rebuild_right_items(s: &mut State) {
    let mut items = Vec::new();
    if let Some(calc) = &s.right_calc {
        items.push(calc.clone());
    }
    items.extend(s.app_windows.iter().cloned());
    items.extend(s.right_secondary.iter().cloned());
    let right = &mut s.lanes[LaneId::Right.idx()];
    right.items = items;
    if right.selected >= right.items.len() {
        right.selected = 0;
    }
}

fn refresh_selected_app_windows(inner: &Rc<TriptychInner>) {
    let fetch = {
        let mut s = inner.state.borrow_mut();
        let Some(app) = selected_running_app(&s) else {
            if !s.app_windows.is_empty() {
                s.app_windows.clear();
                s.app_windows_for = None;
                rebuild_right_items(&mut s);
            }
            return;
        };
        if s.app_windows_for.as_deref() == Some(app.identifier.as_str()) {
            return;
        }
        s.app_windows_gen = s.app_windows_gen.wrapping_add(1);
        let generation = s.app_windows_gen;
        let id = app.identifier.clone();
        (app, id, generation)
    };

    let Some(launcher) = inner.launcher.upgrade() else {
        return;
    };
    let weak = Rc::downgrade(inner);
    let (app, app_id, generation) = fetch;
    launcher.query_windows_of_app(app, move |rows| {
        let Some(inner) = weak.upgrade() else { return };
        {
            let mut s = inner.state.borrow_mut();
            if s.app_windows_gen != generation {
                return;
            }
            s.app_windows = rows;
            s.app_windows_for = Some(app_id);
            rebuild_right_items(&mut s);
        }
        rebuild_right_widgets(&inner);
        sync_selection_styles(&inner);
        schedule_reticle(&inner, false);
    });
}

fn rebuild_lane_widgets(inner: &Rc<TriptychInner>, lane_id: LaneId) {
    let ui_lane = &inner.lanes[lane_id.idx()];
    ui::clear_children(&ui_lane.body);

    let (items, open_apps, notice, active, selected) = {
        let mut s = inner.state.borrow_mut();
        s.lanes[lane_id.idx()].rows.clear();
        (
            s.lanes[lane_id.idx()].items.clone(),
            s.open_apps.clone(),
            (lane_id == LaneId::Center)
                .then(|| s.notice.clone())
                .flatten(),
            s.active == lane_id,
            s.lanes[lane_id.idx()].selected,
        )
    };

    if items.is_empty() {
        ui_lane.count.set_visible(false);
    } else {
        ui_lane.count.set_label(&items.len().to_string());
        ui_lane.count.set_visible(true);
    }

    if let Some(msg) = notice {
        let lbl = ui::text(&msg, Text::Label, Tone::Muted);
        lbl.set_xalign(0.0);
        lbl.set_wrap(true);
        ui::pad(&lbl, 2);
        ui_lane.body.append(&lbl);
    }

    if items.is_empty() {
        let empty = ui::text(
            match lane_id {
                LaneId::Left => "No matching settings or controls",
                LaneId::Center => "No matching apps or windows",
                LaneId::Right => "No extra context",
            },
            Text::Label,
            Tone::Faint,
        );
        empty.set_xalign(0.0);
        empty.set_wrap(true);
        ui::pad(&empty, 3);
        ui_lane.body.append(&empty);
        ui_lane.scroller.vadjustment().set_value(0.0);
        return;
    }

    let mut rows = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let row = build_triptych_row(inner, item, i, active && i == selected, &open_apps);
        ui_lane.body.append(&row);
        rows.push(row);
    }

    inner.state.borrow_mut().lanes[lane_id.idx()].rows = rows;
    ui_lane.scroller.vadjustment().set_value(0.0);
}

fn rebuild_right_widgets(inner: &Rc<TriptychInner>) {
    let ui_lane = &inner.lanes[LaneId::Right.idx()];
    ui::clear_children(&ui_lane.body);

    let (calc_hit, app_windows, secondary, active, selected, selected_primary, query) = {
        let mut s = inner.state.borrow_mut();
        s.lanes[LaneId::Right.idx()].rows.clear();
        let primary_item = {
            let center = &s.lanes[LaneId::Center.idx()];
            let left = &s.lanes[LaneId::Left.idx()];
            if s.active == LaneId::Left {
                left.items.get(left.selected).cloned()
            } else {
                center
                    .items
                    .get(center.selected)
                    .or_else(|| left.items.get(left.selected))
                    .cloned()
            }
        };
        (
            s.right_calc.clone(),
            s.app_windows.clone(),
            s.right_secondary.clone(),
            s.active == LaneId::Right,
            s.lanes[LaneId::Right.idx()].selected,
            primary_item,
            s.query.clone(),
        )
    };

    let total_selectable = usize::from(calc_hit.is_some()) + app_windows.len() + secondary.len();
    if total_selectable > 0 {
        ui_lane.count.set_label(&total_selectable.to_string());
        ui_lane.count.set_visible(true);
    } else {
        ui_lane.count.set_visible(false);
    }

    let mut rows = Vec::with_capacity(total_selectable);
    let mut idx = 0usize;

    // 1. Instant Calculator preview card (clickable & selectable).
    if let Some(calc) = &calc_hit {
        let card = ui::preview_card();
        ui::set_instant(&card, true);
        ui::set_selected(&card, active && idx == selected);
        let expr_line = ui::text(
            if calc.subtext.is_empty() {
                &query
            } else {
                &calc.subtext
            },
            Text::Caption,
            Tone::Faint,
        );
        expr_line.set_xalign(0.0);
        expr_line.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        let answer = calc.text.strip_prefix("= ").unwrap_or(&calc.text);
        let big = ui::preview_calc(answer);

        let hint_row = ui::hbox(2);
        hint_row.append(&ui::key_quiet("↵"));
        hint_row.append(&ui::text("Copy result", Text::Caption, Tone::Muted));

        card.append(&expr_line);
        card.append(&big);
        card.append(&hint_row);
        wire_row_click(inner, &card, calc.clone());
        ui_lane.body.append(&card);
        rows.push(card);
        idx += 1;
    }

    // 2. Live open windows of the currently selected running app.
    if !app_windows.is_empty() {
        let hdr = ui::overline("Open windows · Tab", Tone::Faint);
        hdr.set_xalign(0.0);
        ui::pad(&hdr, 2);
        ui_lane.body.append(&hdr);
        for w in &app_windows {
            let row = build_triptych_row(inner, w, idx, active && idx == selected, &[]);
            ui_lane.body.append(&row);
            rows.push(row);
            idx += 1;
        }
    }

    // 3. Secondary hits (clipboard, files, bookmarks, websearch, symbols).
    if !secondary.is_empty() {
        if calc_hit.is_some() || !app_windows.is_empty() {
            let hdr = ui::overline("More matches", Tone::Faint);
            hdr.set_xalign(0.0);
            ui::pad(&hdr, 2);
            ui_lane.body.append(&hdr);
        }
        for item in &secondary {
            let row = build_triptych_row(inner, item, idx, active && idx == selected, &[]);
            ui_lane.body.append(&row);
            rows.push(row);
            idx += 1;
        }
    }

    // 4. Contextual preview card for the currently selected primary item.
    if let Some(primary) = selected_primary {
        let card = ui::preview_card();
        let (title_text, place) = split_setting_title(&primary);
        let head = ui::hbox(2);
        let glyph = gtk4::Label::new(Some(swaypplet_launcher::provider_icon_for(&primary)));
        ui::glyph::adopt(&glyph, Text::TitleSm, Tone::Muted);
        let title = ui::text(title_text, Text::TitleSm, Tone::Fg);
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        head.append(&glyph);
        head.append(&title);
        card.append(&head);

        let desc = if !primary.subtext.is_empty() {
            primary.subtext.as_str()
        } else if let Some(p) = place {
            p
        } else {
            swaypplet_launcher::provider_badge(&primary.provider)
        };
        if !desc.is_empty() {
            let sub = ui::text(desc, Text::Label, Tone::Muted);
            sub.set_xalign(0.0);
            sub.set_wrap(true);
            card.append(&sub);
        }

        let hints = ui::hbox(3);
        let add_hint = |k: &str, w: &str| {
            let pair = ui::hbox(1);
            pair.append(&ui::key_quiet(k));
            pair.append(&ui::text(w, Text::Caption, Tone::Faint));
            hints.append(&pair);
        };
        add_hint("↵", "Open");
        add_hint("Tab", "Lanes");
        add_hint("Alt+1–9", "Fire");
        card.append(&hints);

        ui_lane.body.append(&card);
    } else if rows.is_empty() {
        let empty = ui::text(
            "Type to search across apps, windows, and settings",
            Text::Label,
            Tone::Faint,
        );
        empty.set_xalign(0.0);
        empty.set_wrap(true);
        ui::pad(&empty, 3);
        ui_lane.body.append(&empty);
    }

    inner.state.borrow_mut().lanes[LaneId::Right.idx()].rows = rows;
    ui_lane.scroller.vadjustment().set_value(0.0);
}

fn split_setting_title(result: &SearchResult) -> (&str, Option<&str>) {
    match (
        result.provider == sources::SETTING,
        result.text.rsplit_once(" › "),
    ) {
        (true, Some((place, name))) => (name, Some(place)),
        _ => (result.text.as_str(), None),
    }
}

fn build_triptych_row(
    inner: &Rc<TriptychInner>,
    result: &SearchResult,
    index: usize,
    selected: bool,
    open_apps: &[String],
) -> gtk4::Box {
    let (title, crumb) = split_setting_title(result);
    let r = ui::row(
        swaypplet_launcher::provider_icon_for(result),
        title,
        &result.subtext,
    );
    let row = r.root.clone();
    ui::set_instant(&row, true);
    ui::set_selected(&row, selected);
    ui::glyph::adopt(&r.icon, Text::Title, Tone::Muted);

    // App theme icon when available.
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

    // Running app badge: `Tab ▸ N`, or direct window match badge: `Tab ▸ Deck`.
    if result.provider == "desktopapplications" {
        let count = swaypplet_launcher::open_window_count(result, open_apps);
        if count > 0 {
            let badge = ui::badge(&format!("Tab ▸ {count}"), ui::BadgeTone::Neutral);
            r.end.append(&badge);
        }
    } else if result.provider == WINDOW_PROVIDER {
        let badge = ui::badge("Tab ▸ Deck", ui::BadgeTone::Neutral);
        r.end.append(&badge);
    } else if let Some(place) = crumb {
        r.end.append(&ui::text(place, Text::Caption, Tone::Faint));
    } else {
        let label = swaypplet_launcher::provider_badge(&result.provider);
        if !label.is_empty() {
            r.end.append(&ui::text(label, Text::Caption, Tone::Faint));
        }
    }

    // Direct-fire `Alt+1..9` keycap on the first 9 rows of every lane.
    if index < 9 {
        r.end.append(&ui::alt_keycap(index + 1));
    }

    wire_row_click(inner, &row, result.clone());
    row
}

fn wire_row_click(inner: &Rc<TriptychInner>, row: &gtk4::Box, item: SearchResult) {
    let gesture = gtk4::GestureClick::new();
    let launcher = inner.launcher.clone();
    gesture.connect_released(move |gesture, _, _, _| {
        if let Some(launcher) = launcher.upgrade() {
            let anchor = gesture.widget();
            launcher.activate_result(&item, anchor.as_ref());
        }
    });
    row.add_controller(gesture);
}

fn sync_selection_styles(inner: &Rc<TriptychInner>) {
    let s = inner.state.borrow();
    for lane_id in LaneId::ALL {
        let is_active = s.active == lane_id;
        ui::set_lane_active(&inner.lanes[lane_id.idx()].root, is_active);
        let lane = &s.lanes[lane_id.idx()];
        for (i, row) in lane.rows.iter().enumerate() {
            ui::set_selected(row, is_active && i == lane.selected);
        }
    }
}

fn on_pointer_motion(inner: &Rc<TriptychInner>, lane_id: LaneId, x: f64, y: f64) {
    let switched = {
        let mut s = inner.state.borrow_mut();
        let active_before = s.active;
        let lane = &mut s.lanes[lane_id.idx()];
        let Some((px, py)) = lane.pointer.replace((x, y)) else {
            return;
        };
        if !lane.pointer_live {
            if !moved_enough((px, py), (x, y)) {
                lane.pointer = Some((px, py));
                return;
            }
            lane.pointer_live = true;
        }
        let body = &inner.lanes[lane_id.idx()].body;
        let hit = lane.rows.iter().enumerate().find_map(|(i, row)| {
            let b = row.compute_bounds(body)?;
            (f64::from(b.y()) <= y && y < f64::from(b.y() + b.height())).then_some(i)
        });
        let Some(index) = hit else {
            return;
        };
        if active_before == lane_id && lane.selected == index {
            return;
        }
        lane.selected = index;
        let center_changed = lane_id == LaneId::Center;
        s.active = lane_id;
        center_changed
    };

    sync_selection_styles(inner);
    if switched {
        refresh_selected_app_windows(inner);
        rebuild_right_widgets(inner);
        sync_selection_styles(inner);
    }
    schedule_reticle(inner, false);
}

fn scroll_row_into_view(scroller: &gtk4::ScrolledWindow, body: &gtk4::Box, row: &gtk4::Widget) {
    let Some(bounds) = row.compute_bounds(body) else {
        return;
    };
    let vadj = scroller.vadjustment();
    let top = f64::from(bounds.y()) - SCROLL_MARGIN;
    let bottom = f64::from(bounds.y() + bounds.height()) + SCROLL_MARGIN;
    vadj.clamp_page(top.max(vadj.lower()), bottom.min(vadj.upper()));
}

/// Aim (or snap on resize) the focus reticle onto the active lane's selected
/// row once GTK has allocated the freshly built row widgets.
fn schedule_reticle(inner: &Rc<TriptychInner>, snap: bool) {
    let weak = Rc::downgrade(inner);
    glib::idle_add_local_once(move || {
        let Some(inner) = weak.upgrade() else { return };
        let Some(stage) = inner.stage.upgrade() else {
            return;
        };
        let (lane_id, row) = {
            let s = inner.state.borrow();
            let lane = &s.lanes[s.active.idx()];
            (s.active, lane.rows.get(lane.selected).cloned())
        };
        let ui_lane = &inner.lanes[lane_id.idx()];
        if !ui_lane.root.is_visible() {
            inner.reticle.hide();
            return;
        }
        let Some(row) = row else {
            inner.reticle.hide();
            return;
        };
        let (Some(rb_local), Some(sb_local), Some(lane_own), Some(target_slab)) = (
            row.compute_bounds(&ui_lane.root),
            ui_lane.scroller.compute_bounds(&ui_lane.root),
            ui_lane.root.compute_bounds(&ui_lane.root),
            stage.target_pose(&ui_lane.root),
        ) else {
            inner.reticle.hide();
            return;
        };
        if rb_local.width() <= 0.0
            || rb_local.height() <= 0.0
            || rb_local.y() < sb_local.y() - 1.0
            || rb_local.y() + rb_local.height() > sb_local.y() + sb_local.height() + 1.0
        {
            inner.reticle.hide();
            return;
        }
        inner.reticle.set_radius(ReticleRadius::Tile);
        // `compute_bounds(&ui_lane.root)` is in the lane's content-box space,
        // while `target_slab` places the lane's border-box origin; subtracting
        // `lane_own.{x,y}` converts cleanly into border-box offset with zero
        // hardcoded padding literals.
        let target_pose = Pose::rect(
            target_slab.x + f64::from(rb_local.x() - lane_own.x()),
            target_slab.y + f64::from(rb_local.y() - lane_own.y()),
            f64::from(rb_local.width()),
            f64::from(rb_local.height()),
        );
        let cur_slab = stage.pose(&ui_lane.root).unwrap_or(target_slab);
        let slab_moving = (cur_slab.x - target_slab.x).abs() > 0.5
            || (cur_slab.y - target_slab.y).abs() > 0.5
            || (cur_slab.scale - target_slab.scale).abs() > 0.01;
        if snap {
            inner.reticle.snap_to(&stage, target_pose);
        } else if slab_moving {
            if let Some(cur_b) = row.compute_bounds(&stage)
                && !inner.reticle.is_visible()
            {
                inner.reticle.snap_to(
                    &stage,
                    Pose::rect(
                        f64::from(cur_b.x()),
                        f64::from(cur_b.y()),
                        f64::from(cur_b.width()),
                        f64::from(cur_b.height()),
                    ),
                );
            }
            // Ride the same morph spring as the entering slab so the reticle
            // stays locked onto the selected row all the way to settlement.
            stage.animate_to(inner.reticle.widget(), target_pose);
        } else {
            inner.reticle.aim_at(&stage, target_pose);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(provider: &str, text: &str) -> SearchResult {
        SearchResult {
            identifier: text.into(),
            text: text.into(),
            subtext: String::new(),
            icon: String::new(),
            provider: provider.into(),
            score: 0,
            actions: Vec::new(),
        }
    }

    fn snap(results: Vec<SearchResult>) -> SearchSnapshot {
        SearchSnapshot {
            query: "test".into(),
            results,
            clear_settings: Vec::new(),
            other_settings: Vec::new(),
            open_apps: Vec::new(),
            notice: None,
            is_local_pass: true,
        }
    }

    #[test]
    fn partition_routes_providers_into_three_two_and_one_columns() {
        let s = snap(vec![
            item(sources::CALC, "= 42"),
            item(sources::SETTING, "Appearance › Mode"),
            item(sources::ACTION, "Night Light"),
            item("desktopapplications", "Firefox"),
            item(WINDOW_PROVIDER, "Go to Firefox"),
            item("files", "notes.md"),
        ]);

        let three = partition_results(&s, TriptychCols::Three);
        assert_eq!(three.left.len(), 2);
        assert_eq!(three.center.len(), 2);
        assert_eq!(
            three.right_calc.as_ref().map(|r| r.text.as_str()),
            Some("= 42")
        );
        assert_eq!(three.right_secondary.len(), 1);

        let two = partition_results(&s, TriptychCols::Two);
        assert_eq!(two.left.len(), 2);
        assert_eq!(two.center.len(), 4);
        assert!(two.right_calc.is_none() && two.right_secondary.is_empty());

        let one = partition_results(&s, TriptychCols::One);
        assert!(one.left.is_empty());
        assert_eq!(one.center.len(), 6);
    }

    #[test]
    fn tab_cycles_only_through_available_lanes() {
        // All 3 available: Center -> Right -> Left -> Center.
        assert_eq!(
            next_lane(LaneId::Center, true, [true, true, true]),
            LaneId::Right
        );
        assert_eq!(
            next_lane(LaneId::Right, true, [true, true, true]),
            LaneId::Left
        );
        assert_eq!(
            next_lane(LaneId::Left, true, [true, true, true]),
            LaneId::Center
        );

        // Shift+Tab reverses: Center -> Left -> Right -> Center.
        assert_eq!(
            next_lane(LaneId::Center, false, [true, true, true]),
            LaneId::Left
        );
        assert_eq!(
            next_lane(LaneId::Left, false, [true, true, true]),
            LaneId::Right
        );

        // Right empty: skips Right cleanly.
        assert_eq!(
            next_lane(LaneId::Center, true, [true, true, false]),
            LaneId::Left
        );
        assert_eq!(
            next_lane(LaneId::Left, true, [true, true, false]),
            LaneId::Center
        );

        // Only Center available: stays on Center.
        assert_eq!(
            next_lane(LaneId::Center, true, [false, true, false]),
            LaneId::Center
        );
    }

    #[test]
    fn pointer_slop_blocks_resting_and_sub_2px_wobble() {
        assert!(!moved_enough((100.0, 200.0), (100.0, 200.0)));
        assert!(!moved_enough((100.0, 200.0), (101.0, 201.0))); // sqrt(2) < 2.0
        assert!(!moved_enough((100.0, 200.0), (102.0, 200.0))); // == 2.0
        assert!(moved_enough((100.0, 200.0), (102.1, 200.0))); // > 2.0
    }
}
