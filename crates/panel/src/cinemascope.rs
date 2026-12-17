//! CinemaScope Stage & 1:1 Spatial Zoom for Aperture Phase V3.
//!
//! - Top **Workspace Rail** (`Card::Floating` glass pill beside `#viewfinder`)
//!   listing every Sway workspace with live match counts and click / `↑`/`↓`
//!   workspace filtering.
//! - Panoramic **16:9 Live Window Deck** (`94vw`, up to 3 air-gapped
//!   `Card::Floating` slabs: `1.0×` centered focus, `0.88×` flanking) fed
//!   through the shared `jump::feed::Feed` hub (zero duplicate compositor
//!   captures, automatic frame coalescing, immediate teardown on exit/unmap).
//! - **1:1 Spatial Zoom on `Enter`** (or clicking the centered card /
//!   `Alt+1..9`): drops capture cleanly (preserving the last live frame),
//!   focuses the target window's workspace + `[con_id=<id>]`, hides sibling
//!   slabs so zero glass shapes overlap, flies the active card via pure
//!   `GskTransform` (`SpatialStage::fly_to_rect`) to the real Sway screen rect
//!   from `jump::scene::all_windows` over `--motion-exit` (`200 ms`), and fades
//!   Helm and its veil out in lockstep.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use swaypplet_jump::jump::card::{self, Live, LivePicture};
use swaypplet_jump::jump::feed::{self, Feed};
use swaypplet_jump::jump::live::Want;
use swaypplet_launcher::{LauncherView, WindowEntry};
use swaypplet_ui::ui::{self, Pose, Reticle, ReticleRadius, SpatialStage};

use crate::phase::{Phase, PhaseController, StageGeometry};
use crate::triptych::CinemaTrigger;

/// Physical reusable card slot on `SpatialStage` (left flank, center, right flank).
struct SlotCard {
    card: ui::CinemaCard,
    picture: RefCell<Option<LivePicture>>,
}

struct State {
    shown: bool,
    zooming: bool,
    geom: StageGeometry,
    workspaces: Vec<String>,
    all_windows: Vec<WindowEntry>,
    ws_filter: Option<String>,
    base_query: String,
    extra_filter: String,
    /// Indices into `all_windows` matching `extra_filter` AND `ws_filter`.
    visible: Vec<usize>,
    /// Active index into `visible`.
    active: usize,
    /// Which `con_id` each physical slot `0..3` currently displays.
    slot_con_ids: [Option<i64>; 3],
    /// Which physical slot index `0..3` occupies `[left, center, right]`.
    pos_to_slot: [Option<usize>; 3],
    /// Active `jump::feed::Feed` subscription for currently visible cards.
    feed: Option<Feed>,
    feed_wants: Vec<Want>,
    fetch_gen: u64,
    alt_held: bool,
}

impl State {
    fn new(geom: StageGeometry) -> Self {
        Self {
            shown: false,
            zooming: false,
            geom,
            workspaces: Vec::new(),
            all_windows: Vec::new(),
            ws_filter: None,
            base_query: String::new(),
            extra_filter: String::new(),
            visible: Vec::new(),
            active: 0,
            slot_con_ids: [None; 3],
            pos_to_slot: [None; 3],
            feed: None,
            feed_wants: Vec::new(),
            fetch_gen: 0,
            alt_held: false,
        }
    }
}

struct CinemaInner {
    rail: ui::WorkspaceRail,
    slots: [SlotCard; 3],
    live: Rc<RefCell<Live>>,
    state: RefCell<State>,
    launcher: Weak<LauncherView>,
    stage: gtk4::glib::WeakRef<SpatialStage>,
    viewfinder_root: gtk4::glib::WeakRef<gtk4::Box>,
    reticle: Reticle,
    phase_ctrl: PhaseController,
    on_zoom_hide: Rc<dyn Fn()>,
}

/// Controller for the Aperture Phase V3 CinemaScope window deck & 1:1 Spatial Zoom.
#[derive(Clone)]
pub struct CinemaScope {
    inner: Rc<CinemaInner>,
}

impl CinemaScope {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        launcher: &Rc<LauncherView>,
        stage: &SpatialStage,
        viewfinder_root: &gtk4::Box,
        reticle: Reticle,
        phase_ctrl: PhaseController,
        initial_geom: StageGeometry,
        on_zoom_hide: Rc<dyn Fn()>,
    ) -> Self {
        let rail = ui::workspace_rail();
        rail.root.set_visible(false);

        let slots = [
            SlotCard {
                card: ui::cinema_card(1),
                picture: RefCell::new(None),
            },
            SlotCard {
                card: ui::cinema_card(2),
                picture: RefCell::new(None),
            },
            SlotCard {
                card: ui::cinema_card(3),
                picture: RefCell::new(None),
            },
        ];
        for slot in &slots {
            slot.card.root.set_visible(false);
        }

        let inner = Rc::new(CinemaInner {
            rail,
            slots,
            live: Rc::default(),
            state: RefCell::new(State::new(initial_geom)),
            launcher: Rc::downgrade(launcher),
            stage: stage.downgrade(),
            viewfinder_root: viewfinder_root.downgrade(),
            reticle,
            phase_ctrl,
            on_zoom_hide,
        });

        // Wire click on every physical card: clicking a flank centers it;
        // clicking the active center card triggers 1:1 Spatial Zoom.
        for slot_idx in 0..3 {
            let click = gtk4::GestureClick::new();
            let weak = Rc::downgrade(&inner);
            click.connect_released(move |_, _, _, _| {
                if let Some(inner) = weak.upgrade() {
                    on_card_clicked(&inner, slot_idx);
                }
            });
            inner.slots[slot_idx].card.root.add_controller(click);
        }

        Self { inner }
    }

    /// Mount the Workspace Rail and 3 panoramic card slabs on `stage` (before
    /// the Focus Reticle so the reticle always renders on top).
    pub fn mount(&self, stage: &SpatialStage) {
        let g = self.inner.state.borrow().geom;
        stage.add(&self.inner.rail.root, g.workspace_rail);
        for (i, slot) in self.inner.slots.iter().enumerate() {
            stage.add(&slot.card.root, g.cinema_slots[i]);
        }
    }

    /// Enter `Phase::CinemaScope` from a Triptych `Tab` trigger (either a
    /// running application or a direct open-window match).
    pub fn open(&self, trigger: CinemaTrigger, base_query: String) {
        let Some(launcher) = self.inner.launcher.upgrade() else {
            return;
        };
        let generation = {
            let mut s = self.inner.state.borrow_mut();
            s.fetch_gen = s.fetch_gen.wrapping_add(1);
            s.zooming = false;
            s.ws_filter = None;
            s.base_query = base_query;
            s.extra_filter.clear();
            s.active = 0;
            s.fetch_gen
        };

        self.inner.phase_ctrl.force(Phase::CinemaScope);

        let weak = Rc::downgrade(&self.inner);
        let apply_result = move |(workspaces, entries): (Vec<String>, Vec<WindowEntry>)| {
            let Some(inner) = weak.upgrade() else { return };
            if inner.state.borrow().fetch_gen != generation {
                return;
            }
            if entries.is_empty() {
                // Window closed before the worker answered: unwind cleanly.
                if inner.phase_ctrl.phase() == Phase::CinemaScope {
                    inner.phase_ctrl.force(Phase::Triptych);
                }
                return;
            }
            {
                let mut s = inner.state.borrow_mut();
                s.workspaces = workspaces;
                s.all_windows = entries;
                s.ws_filter = None;
                s.active = 0;
                recompute_visible(&mut s);
            }
            sync_all(&inner, true, false);
        };

        match trigger {
            CinemaTrigger::App(app) => launcher.query_window_entries_of_app(app, apply_result),
            CinemaTrigger::Window { query, con_id } => {
                launcher.query_all_window_entries(query, Some(con_id), apply_result)
            }
        }
    }

    /// Open CinemaScope directly showing all open Sway windows (used by the
    /// render harness `SWAYPPLET_PANEL_CINEMASCOPE=1` and global deck).
    pub fn open_all(&self, query: String) {
        let Some(launcher) = self.inner.launcher.upgrade() else {
            return;
        };
        let generation = {
            let mut s = self.inner.state.borrow_mut();
            s.fetch_gen = s.fetch_gen.wrapping_add(1);
            s.zooming = false;
            s.ws_filter = None;
            s.base_query = query.clone();
            s.extra_filter.clear();
            s.active = 0;
            s.fetch_gen
        };
        self.inner.phase_ctrl.force(Phase::CinemaScope);

        let weak = Rc::downgrade(&self.inner);
        launcher.query_all_window_entries(query, None, move |(workspaces, entries)| {
            let Some(inner) = weak.upgrade() else { return };
            if inner.state.borrow().fetch_gen != generation {
                return;
            }
            {
                let mut s = inner.state.borrow_mut();
                s.workspaces = workspaces;
                s.all_windows = entries;
                s.ws_filter = None;
                s.active = 0;
                recompute_visible(&mut s);
            }
            sync_all(&inner, true, false);
        });
    }

    /// Handle a query change while `Phase::CinemaScope` is active. Returns
    /// `true` if CinemaScope consumed the query (live-filtering windows and
    /// Workspace Rail counts), or `false` if the user replaced the query and
    /// Helm should return to `Triptych`.
    pub fn on_query(&self, text: &str) -> bool {
        let extra = {
            let s = self.inner.state.borrow();
            extract_extra_filter(&s.base_query, text)
        };
        let Some(extra) = extra else {
            return false;
        };
        {
            let mut s = self.inner.state.borrow_mut();
            if s.extra_filter == extra {
                return true;
            }
            s.extra_filter = extra;
            s.active = 0;
            recompute_visible(&mut s);
        }
        sync_all(&self.inner, true, false);
        true
    }

    /// Show or hide the CinemaScope stage slabs during a phase transition.
    pub fn set_visible(&self, shown: bool, geom: StageGeometry, animate: bool, from_vf: Pose) {
        let was_shown = {
            let mut s = self.inner.state.borrow_mut();
            s.geom = geom;
            let prev = s.shown;
            s.shown = shown;
            if !shown {
                s.zooming = false;
                s.feed = None;
                s.feed_wants.clear();
            }
            prev
        };

        if !shown {
            self.inner.rail.root.set_visible(false);
            for slot in &self.inner.slots {
                slot.card.root.set_visible(false);
            }
            return;
        }

        if let Some(stage) = self.inner.stage.upgrade() {
            if !was_shown && animate {
                let gutter = f64::from(swaypplet_tokens::space(4));
                // Keep the rail strictly separated from `#viewfinder` at t=0
                // along the same axis they separate at t=1 (right on wide
                // layouts, below on narrow stacked layouts). Because both run
                // on the identical critically-damped spring, separation holds
                // for every t in [0, 1] with zero mid-flight glass overlap.
                let start = if geom.workspace_rail.x > geom.viewfinder_cinema.x {
                    Pose::rect(
                        (from_vf.x + from_vf.width + gutter).max(geom.workspace_rail.x),
                        from_vf.y,
                        geom.workspace_rail.width,
                        geom.workspace_rail.height,
                    )
                } else {
                    Pose::rect(
                        geom.workspace_rail.x,
                        (from_vf.y + from_vf.height + gutter).max(geom.workspace_rail.y),
                        geom.workspace_rail.width,
                        geom.workspace_rail.height,
                    )
                };
                stage.set_pose(&self.inner.rail.root, start);
            }
            self.inner.rail.root.set_visible(true);
            if animate {
                stage.animate_to(&self.inner.rail.root, geom.workspace_rail);
            } else {
                stage.set_pose(&self.inner.rail.root, geom.workspace_rail);
            }
        }

        sync_all(&self.inner, animate, !was_shown && animate);
    }

    /// Step the active window card left (`-1`) or right (`+1`), gliding the
    /// panoramic cards smoothly between `0.88×` flanking and `1.0×` focus.
    pub fn step(&self, delta: i32, wrap: bool) {
        let moved = {
            let mut s = self.inner.state.borrow_mut();
            let len = s.visible.len();
            if len <= 1 || s.zooming {
                return;
            }
            let old = s.active;
            let next = if delta < 0 {
                let d = (-delta) as usize;
                if wrap {
                    (old + len - (d % len)) % len
                } else {
                    old.saturating_sub(d)
                }
            } else {
                let d = delta as usize;
                if wrap {
                    (old + d) % len
                } else {
                    (old + d).min(len - 1)
                }
            };
            s.active = next;
            next != old
        };
        if moved {
            sync_cards_and_feed(&self.inner, true, false);
        }
    }

    /// Cycle the Workspace Rail filter (`All` -> `WS 1` -> `WS 2` -> ...).
    pub fn cycle_workspace(&self, delta: i32) {
        let changed = {
            let mut s = self.inner.state.borrow_mut();
            if s.zooming {
                return;
            }
            let matched = filter_by_query(&s.all_windows, &s.extra_filter);
            let counts = workspace_counts(&s.workspaces, &matched);
            if counts.is_empty() {
                return;
            }
            // Index 0 = None ("All"), 1..=counts.len() = specific workspace.
            let total = counts.len() + 1;
            let cur = match &s.ws_filter {
                None => 0,
                Some(ws) => counts
                    .iter()
                    .position(|(name, _)| name == ws)
                    .map_or(0, |i| i + 1),
            };
            let next = if delta < 0 {
                (cur + total - ((-delta) as usize % total)) % total
            } else {
                (cur + delta as usize) % total
            };
            let next_filter = if next == 0 {
                None
            } else {
                Some(counts[next - 1].0.clone())
            };
            if s.ws_filter == next_filter {
                false
            } else {
                s.ws_filter = next_filter;
                s.active = 0;
                recompute_visible(&mut s);
                true
            }
        };
        if changed {
            sync_all(&self.inner, true, false);
        }
    }

    /// Activate the currently focused CinemaScope card with **1:1 Spatial Zoom**
    /// (`Enter`).
    pub fn activate_active(&self) -> bool {
        let target = {
            let s = self.inner.state.borrow();
            if s.zooming {
                return true;
            }
            let Some(&win_idx) = s.visible.get(s.active) else {
                return false;
            };
            let Some(slot_idx) = s.pos_to_slot[1] else {
                return false;
            };
            (s.all_windows[win_idx].clone(), slot_idx)
        };
        zoom_to_window(&self.inner, target.0, target.1);
        true
    }

    /// Direct-fire `Alt+1..9`: matches the visual left-to-right `1..N` keycaps
    /// printed on the visible CinemaScope cards, falling back to `visible[idx]`
    /// for indices beyond the visible deck.
    pub fn activate_index(&self, index: usize) -> bool {
        let target = {
            let s = self.inner.state.borrow();
            if s.zooming {
                return true;
            }
            // Match visible cards left-to-right (1-based keycaps printed on cards).
            let vis_idx = visible_indices(s.visible.len(), s.active, s.geom.cinema_wide);
            let visible_cards: Vec<(usize, usize)> = (0..3)
                .filter_map(|pos| {
                    let v_idx = vis_idx[pos]?;
                    let slot_idx = s.pos_to_slot[pos]?;
                    Some((v_idx, slot_idx))
                })
                .collect();
            if let Some(&(v_idx, slot_idx)) = visible_cards.get(index) {
                let win_idx = s.visible[v_idx];
                Some((s.all_windows[win_idx].clone(), slot_idx))
            } else if let Some(&win_idx) = s.visible.get(index) {
                let entry = s.all_windows[win_idx].clone();
                let slot_idx = s
                    .slot_con_ids
                    .iter()
                    .position(|id| *id == Some(entry.con_id))
                    .or(s.pos_to_slot[1])
                    .unwrap_or(1);
                Some((entry, slot_idx))
            } else {
                None
            }
        };
        let Some((entry, slot_idx)) = target else {
            return false;
        };
        zoom_to_window(&self.inner, entry, slot_idx);
        true
    }

    /// Illuminate or dim `Alt+1..3` keycap badges across the panoramic cards.
    pub fn set_alt_hints(&self, held: bool) {
        let mut s = self.inner.state.borrow_mut();
        if s.alt_held == held {
            return;
        }
        s.alt_held = held;
        drop(s);
        for slot in &self.inner.slots {
            ui::set_alt_hints(&slot.card.root, held);
        }
    }

    /// Stop the shared `jump::feed::Feed` immediately (called on unmap, hide,
    /// or phase exit so compositor capture and dmabuf FDs release at once).
    pub fn stop_capture(&self) {
        let mut s = self.inner.state.borrow_mut();
        s.feed = None;
        s.feed_wants.clear();
        s.zooming = false;
    }

    /// Reset all cached windows, stop capture, and hide slabs (called on fresh
    /// Helm open).
    pub fn reset(&self) {
        {
            let mut s = self.inner.state.borrow_mut();
            s.shown = false;
            s.zooming = false;
            s.fetch_gen = s.fetch_gen.wrapping_add(1);
            s.workspaces.clear();
            s.all_windows.clear();
            s.ws_filter = None;
            s.base_query.clear();
            s.extra_filter.clear();
            s.visible.clear();
            s.active = 0;
            s.slot_con_ids = [None; 3];
            s.pos_to_slot = [None; 3];
            s.feed = None;
            s.feed_wants.clear();
        }
        *self.inner.live.borrow_mut() = Live::default();
        ui::clear_children(&self.inner.rail.pills);
        self.inner.rail.root.set_visible(false);
        for slot in &self.inner.slots {
            slot.card.root.set_visible(false);
            clear_slot_picture(slot);
        }
        self.set_alt_hints(false);
    }

    /// Whether a 1:1 Spatial Zoom exit flight is currently in progress.
    pub fn is_zooming(&self) -> bool {
        self.inner.state.borrow().zooming
    }

    #[cfg(test)]
    pub(crate) fn load_fixture_for_test(&self, workspaces: Vec<String>, entries: Vec<WindowEntry>) {
        {
            let mut s = self.inner.state.borrow_mut();
            s.workspaces = workspaces;
            s.all_windows = entries;
            s.ws_filter = None;
            s.active = 0;
            recompute_visible(&mut s);
        }
        self.inner.phase_ctrl.force(Phase::CinemaScope);
        sync_all(&self.inner, false, false);
    }
}

// ── 1:1 Spatial Zoom ──────────────────────────────────────────────────────────

fn zoom_to_window(inner: &Rc<CinemaInner>, entry: WindowEntry, slot_idx: usize) {
    let geom = {
        let mut s = inner.state.borrow_mut();
        s.zooming = true;
        // Stop compositor capture right away; LivePicture keeps its last
        // rendered texture during the 200 ms exit flight with zero flicker.
        s.feed = None;
        s.feed_wants.clear();
        s.geom
    };

    // 1. Focus the target window (switching to its workspace first).
    swaypplet_base::sway::ipc::run_commands(vec![focus_command(
        entry.con_id,
        Some(&entry.workspace),
    )]);

    // 2. Hide all sibling glass slabs and reticle so ONLY the zooming preview
    //    card remains on SpatialStage (zero overlapping effect_shape rects).
    inner.reticle.hide();
    inner.rail.root.set_visible(false);
    if let Some(vf) = inner.viewfinder_root.upgrade() {
        vf.set_visible(false);
    }
    for (i, slot) in inner.slots.iter().enumerate() {
        if i != slot_idx {
            slot.card.root.set_visible(false);
        }
    }

    // 3. Fly the active preview card via pure GskTransform to the target
    //    window's real Sway screen rectangle over --motion-exit (200 ms).
    let target_rect = map_target_rect(
        entry.local_rect,
        entry.output_size,
        (geom.stage_w, geom.stage_h),
    );
    if let Some(stage) = inner.stage.upgrade() {
        stage.fly_to_rect(
            &inner.slots[slot_idx].card.root,
            target_rect,
            swaypplet_tokens::motion::EXIT,
        );
    }

    // 4. Simultaneously fade Helm out via wp_alpha_modifier_v1 over the exact
    //    same --motion-exit (200 ms) and unmap cleanly via Reveal::hide().
    (inner.on_zoom_hide)();
}

/// Build a safe Sway focus command for `con_id`, switching to `workspace`
/// first when it contains no quote or escape characters (matching
/// `swaypplet_base::sway::tree::focus_command`).
fn focus_command(con_id: i64, workspace: Option<&str>) -> String {
    match workspace {
        Some(ws) if !ws.is_empty() && !ws.contains(['"', '\\']) => {
            format!("workspace \"{ws}\"; [con_id={con_id}] focus")
        }
        _ => format!("[con_id={con_id}] focus"),
    }
}

// ── UI synchronization & shared Feed wiring ───────────────────────────────────

fn sync_all(inner: &Rc<CinemaInner>, animate: bool, entering: bool) {
    rebuild_workspace_rail(inner);
    sync_cards_and_feed(inner, animate, entering);
}

fn rebuild_workspace_rail(inner: &Rc<CinemaInner>) {
    ui::clear_children(&inner.rail.pills);
    let (counts, total_matches, active_ws) = {
        let s = inner.state.borrow();
        let matched = filter_by_query(&s.all_windows, &s.extra_filter);
        let counts = workspace_counts(&s.workspaces, &matched);
        (counts, matched.len(), s.ws_filter.clone())
    };

    // "All" pill showing total live matches across every workspace.
    let all_pill = ui::ws_pill("All", total_matches, active_ws.is_none());
    {
        let weak = Rc::downgrade(inner);
        all_pill.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                select_workspace(&inner, None);
            }
        });
    }
    inner.rail.pills.append(&all_pill);

    for (ws_name, count) in counts {
        let label = format_ws_label(&ws_name);
        let is_active = active_ws.as_deref() == Some(ws_name.as_str());
        let pill = ui::ws_pill(&label, count, is_active);
        let weak = Rc::downgrade(inner);
        let target_ws = ws_name.clone();
        pill.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                select_workspace(&inner, Some(target_ws.clone()));
            }
        });
        inner.rail.pills.append(&pill);
    }
}

fn select_workspace(inner: &Rc<CinemaInner>, ws: Option<String>) {
    let changed = {
        let mut s = inner.state.borrow_mut();
        if s.zooming || s.ws_filter == ws {
            return;
        }
        s.ws_filter = ws;
        s.active = 0;
        recompute_visible(&mut s);
        true
    };
    if changed {
        sync_all(inner, true, false);
    }
}

fn on_card_clicked(inner: &Rc<CinemaInner>, slot_idx: usize) {
    let action = {
        let s = inner.state.borrow();
        if !s.shown || s.zooming {
            return;
        }
        if s.pos_to_slot[1] == Some(slot_idx) {
            // Clicked the centered active card -> 1:1 Spatial Zoom!
            s.visible
                .get(s.active)
                .map(|&idx| (true, s.all_windows[idx].clone()))
        } else if s.pos_to_slot[0] == Some(slot_idx) {
            // Clicked the left flanking card -> step left into center focus.
            return {
                drop(s);
                let wrap = inner.state.borrow().visible.len() >= 3;
                CinemaScope {
                    inner: inner.clone(),
                }
                .step(-1, wrap);
            };
        } else if s.pos_to_slot[2] == Some(slot_idx) {
            // Clicked the right flanking card -> step right into center focus.
            return {
                drop(s);
                let wrap = inner.state.borrow().visible.len() >= 3;
                CinemaScope {
                    inner: inner.clone(),
                }
                .step(1, wrap);
            };
        } else {
            None
        }
    };
    if let Some((true, entry)) = action {
        zoom_to_window(inner, entry, slot_idx);
    }
}

fn sync_cards_and_feed(inner: &Rc<CinemaInner>, animate: bool, entering: bool) {
    let Some(stage) = inner.stage.upgrade() else {
        return;
    };

    let (
        shown,
        geom,
        solo_mode,
        desired_entries,
        pos_to_slot,
        newly_bound,
        active_slot_idx,
        active_pose,
    ) = {
        let mut s = inner.state.borrow_mut();
        if !s.shown || s.zooming {
            return;
        }
        let vis_idx = visible_indices(s.visible.len(), s.active, s.geom.cinema_wide);
        let solo_mode = s.visible.len() <= 1 || !s.geom.cinema_wide;

        let desired_entries: [Option<WindowEntry>; 3] = [
            vis_idx[0].map(|i| s.all_windows[s.visible[i]].clone()),
            vis_idx[1].map(|i| s.all_windows[s.visible[i]].clone()),
            vis_idx[2].map(|i| s.all_windows[s.visible[i]].clone()),
        ];
        let desired_con_ids = [
            desired_entries[0].as_ref().map(|e| e.con_id),
            desired_entries[1].as_ref().map(|e| e.con_id),
            desired_entries[2].as_ref().map(|e| e.con_id),
        ];

        let pos_to_slot = assign_slots(s.slot_con_ids, desired_con_ids);
        let mut newly_bound = [false; 3];
        let mut next_con_ids = [None; 3];
        for pos in 0..3 {
            if let (Some(slot_idx), Some(entry)) = (pos_to_slot[pos], &desired_entries[pos]) {
                newly_bound[slot_idx] = s.slot_con_ids[slot_idx] != Some(entry.con_id);
                next_con_ids[slot_idx] = Some(entry.con_id);
            }
        }
        s.slot_con_ids = next_con_ids;
        s.pos_to_slot = pos_to_slot;

        let active_pose = if solo_mode {
            s.geom.cinema_solo
        } else {
            s.geom.cinema_slots[1]
        };

        (
            s.shown,
            s.geom,
            solo_mode,
            desired_entries,
            pos_to_slot,
            newly_bound,
            pos_to_slot[1],
            active_pose,
        )
    };

    if !shown {
        return;
    }

    let (pic_w, pic_h) = if solo_mode {
        geom.cinema_solo_pic_size
    } else {
        geom.cinema_pic_size
    };
    let mut used_slots = [false; 3];

    // Rebuild Live map referencing every visible slot's LivePicture.
    let mut new_live = Live::default();
    let mut card_num = 0usize;

    for pos in 0..3 {
        let Some(slot_idx) = pos_to_slot[pos] else {
            continue;
        };
        let Some(entry) = &desired_entries[pos] else {
            continue;
        };
        card_num += 1;
        used_slots[slot_idx] = true;
        let slot = &inner.slots[slot_idx];
        let is_center = pos == 1;

        // Update card metadata.
        let title = if entry.title.is_empty() {
            entry.app_name.as_str()
        } else {
            entry.title.as_str()
        };
        slot.card.title.set_label(title);
        slot.card.meta.set_label(&entry.app_name);
        slot.card
            .ws_badge
            .set_label(&format_ws_label(&entry.workspace));
        let icon_name = resolve_icon_name(&entry.app_id);
        slot.card.app_icon.set_icon_name(Some(&icon_name));
        slot.card.placeholder_icon.set_icon_name(Some(&icon_name));
        slot.card.keycap.set_label(&card_num.to_string());
        ui::set_cinema_active(&slot.card, is_center);

        // Attach or resize 16:9 LivePicture.
        let pic = if newly_bound[slot_idx] || slot.picture.borrow().is_none() {
            clear_slot_picture(slot);
            let p = LivePicture::new();
            p.set_size_request(pic_w, pic_h);
            p.set_halign(gtk4::Align::Center);
            p.set_valign(gtk4::Align::Center);
            slot.card.frame.add_overlay(&p);
            *slot.picture.borrow_mut() = Some(p.clone());
            p
        } else {
            let p = slot.picture.borrow().clone().unwrap();
            p.set_size_request(pic_w, pic_h);
            p
        };
        slot.card.frame.set_size_request(pic_w, pic_h);

        if let Some(toplevel_id) = &entry.toplevel_id {
            new_live.add(toplevel_id.clone(), pic);
        }

        // Target SpatialStage pose for this card.
        let target_pose = if solo_mode && is_center {
            geom.cinema_solo
        } else {
            geom.cinema_slots[pos]
        };

        let was_visible = slot.card.root.is_visible();
        if entering || !was_visible {
            let start = if entering {
                geom.enter_from_below(target_pose, geom.viewfinder_triptych.y)
            } else {
                target_pose
            };
            stage.set_pose(&slot.card.root, start);
            slot.card.root.set_visible(true);
            if animate && entering {
                stage.animate_to(&slot.card.root, target_pose);
            }
        } else if animate {
            stage.animate_to(&slot.card.root, target_pose);
        } else {
            stage.set_pose(&slot.card.root, target_pose);
        }
    }

    // Hide unused physical slots and drop their pictures.
    for (i, slot) in inner.slots.iter().enumerate() {
        if !used_slots[i] {
            slot.card.root.set_visible(false);
            clear_slot_picture(slot);
        }
    }

    // Swap live picture registry and update shared `jump::feed::Feed`
    // subscription (zero duplicate compositor captures).
    let scale = card::device_scale(&stage);
    let mut wants = new_live.wants(None, scale);
    wants.sort_by(|a, b| a.id.cmp(&b.id));
    *inner.live.borrow_mut() = new_live;

    {
        let mut s = inner.state.borrow_mut();
        let same = s.feed.is_some() && s.feed_wants == wants;
        if !same {
            s.feed = None;
            s.feed_wants = wants.clone();
            if !wants.is_empty() {
                let fps = swaypplet_jump::jump::view::fps();
                s.feed = feed::subscribe(wants, fps, &inner.live);
            }
        }
    }

    // Aim Focus Reticle onto the centered active CinemaScope card.
    if active_slot_idx.is_some() {
        inner.reticle.set_radius(ReticleRadius::Card);
        if animate {
            inner.reticle.aim_at(&stage, active_pose);
        } else {
            inner.reticle.snap_to(&stage, active_pose);
        }
    } else {
        inner.reticle.hide();
    }
}

fn clear_slot_picture(slot: &SlotCard) {
    if let Some(old) = slot.picture.borrow_mut().take() {
        slot.card.frame.remove_overlay(&old);
    }
    slot.card.frame.remove_css_class("live");
}

fn resolve_icon_name(app_id: &str) -> String {
    let lower = app_id.to_lowercase();
    let known = gtk4::gdk::Display::default()
        .map(|d| gtk4::IconTheme::for_display(&d).has_icon(&lower))
        .unwrap_or(false);
    if known {
        lower
    } else {
        "application-x-executable".to_string()
    }
}

fn recompute_visible(s: &mut State) {
    let words = query_words(&s.extra_filter);
    s.visible = s
        .all_windows
        .iter()
        .enumerate()
        .filter(|(_, w)| {
            let ws_ok = s.ws_filter.as_deref().is_none_or(|ws| w.workspace == ws);
            ws_ok && window_matches_words(w, &words)
        })
        .map(|(i, _)| i)
        .collect();
    if s.active >= s.visible.len() {
        s.active = 0;
    }
}

// ── Pure helpers (unit-tested) ────────────────────────────────────────────────

/// Format a Sway workspace name for compact Workspace Rail & card badges
/// (`"1"` -> `"WS 1"`, `"3:dev"` -> `"WS 3:dev"`).
pub fn format_ws_label(ws: &str) -> String {
    let trimmed = ws.trim();
    if trimmed.is_empty() {
        "WS".to_string()
    } else {
        format!("WS {trimmed}")
    }
}

/// Extract extra filter text typed after `base_query` inside CinemaScope, or
/// `None` if the user replaced the query completely (signaling exit back to
/// `Triptych`).
pub fn extract_extra_filter(base_query: &str, current_query: &str) -> Option<String> {
    let base = base_query.trim();
    let cur = current_query.trim();
    if base.is_empty() {
        return Some(cur.to_string());
    }
    let base_low = base.to_lowercase();
    let cur_low = cur.to_lowercase();
    if cur_low.starts_with(&base_low) {
        let tail = cur.get(base.len()..).unwrap_or("").trim();
        Some(tail.to_string())
    } else {
        None
    }
}

fn query_words(text: &str) -> Vec<String> {
    text.trim()
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn window_matches_words(w: &WindowEntry, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let title = w.title.to_lowercase();
    let app = w.app_id.to_lowercase();
    let name = w.app_name.to_lowercase();
    let ws = w.workspace.to_lowercase();
    words.iter().all(|q| {
        title.contains(q.as_str())
            || app.contains(q.as_str())
            || name.contains(q.as_str())
            || ws.contains(q.as_str())
    })
}

fn filter_by_query<'a>(all: &'a [WindowEntry], extra_filter: &str) -> Vec<&'a WindowEntry> {
    let words = query_words(extra_filter);
    all.iter()
        .filter(|w| window_matches_words(w, &words))
        .collect()
}

/// Live match counts per workspace for the top Workspace Rail, preserving
/// Sway's workspace order and including any workspace referenced by `matched`.
pub fn workspace_counts(workspaces: &[String], matched: &[&WindowEntry]) -> Vec<(String, usize)> {
    let mut order: Vec<String> = workspaces.to_vec();
    for w in matched {
        if !order.iter().any(|ws| ws == &w.workspace) {
            order.push(w.workspace.clone());
        }
    }
    order
        .into_iter()
        .map(|ws| {
            let count = matched.iter().filter(|w| w.workspace == ws).count();
            (ws, count)
        })
        .collect()
}

/// Which indices of the filtered list occupy `[left_flank, center_active, right_flank]`.
pub fn visible_indices(len: usize, active: usize, wide: bool) -> [Option<usize>; 3] {
    if len == 0 {
        return [None, None, None];
    }
    let active = active.min(len - 1);
    if len == 1 || !wide {
        return [None, Some(active), None];
    }
    if len == 2 {
        return if active == 0 {
            [None, Some(0), Some(1)]
        } else {
            [Some(0), Some(1), None]
        };
    }
    let left = (active + len - 1) % len;
    let right = (active + 1) % len;
    [Some(left), Some(active), Some(right)]
}

/// Assign physical card slots `0..3` to `[left, center, right]` while keeping
/// any slot that already displays a desired `con_id` bound to it so cards
/// glide physically across the stage on `←`/`→`.
pub fn assign_slots(
    prev_slot_con_ids: [Option<i64>; 3],
    desired_con_ids: [Option<i64>; 3],
) -> [Option<usize>; 3] {
    let mut out = [None; 3];
    let mut taken = [false; 3];

    // Pass 1: keep any physical slot already holding the desired window.
    for pos in 0..3 {
        let Some(cid) = desired_con_ids[pos] else {
            continue;
        };
        if let Some(slot_idx) = (0..3).find(|&s| !taken[s] && prev_slot_con_ids[s] == Some(cid)) {
            out[pos] = Some(slot_idx);
            taken[slot_idx] = true;
        }
    }

    // Pass 2: assign free physical slots to newly entering windows (prefer
    // `slot_idx == pos` when free so initial layout is tidy).
    for pos in 0..3 {
        if out[pos].is_some() || desired_con_ids[pos].is_none() {
            continue;
        }
        let pick = if !taken[pos] {
            pos
        } else {
            (0..3).find(|&s| !taken[s]).unwrap()
        };
        out[pos] = Some(pick);
        taken[pick] = true;
    }

    out
}

/// Map a window's output-local Sway rectangle into `SpatialStage` coordinates
/// for 1:1 Spatial Zoom (`1:1` exact when `output_size == stage_size`, and
/// proportionally mapped when targeting a window on a differently sized output).
pub fn map_target_rect(
    local_rect: (i32, i32, i32, i32),
    output_size: (i32, i32),
    stage_size: (f64, f64),
) -> (f64, f64, f64, f64) {
    let (sx, sy) = if output_size.0 > 0 && output_size.1 > 0 {
        (
            stage_size.0 / f64::from(output_size.0),
            stage_size.1 / f64::from(output_size.1),
        )
    } else {
        (1.0, 1.0)
    };
    (
        f64::from(local_rect.0) * sx,
        f64::from(local_rect.1) * sy,
        (f64::from(local_rect.2) * sx).max(24.0),
        (f64::from(local_rect.3) * sy).max(24.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(con_id: i64, ws: &str, app: &str, title: &str) -> WindowEntry {
        WindowEntry {
            con_id,
            toplevel_id: Some(format!("id-{con_id}")),
            app_id: app.into(),
            app_name: app.into(),
            title: title.into(),
            workspace: ws.into(),
            output: "eDP-1".into(),
            local_rect: (0, 30, 720, 870),
            output_size: (1440, 900),
        }
    }

    #[test]
    fn workspace_rail_counts_reflect_live_filter_and_preserve_order() {
        let workspaces = vec!["1".into(), "2".into(), "3".into()];
        let windows = vec![
            win(10, "1", "firefox", "GitHub - Pull Requests"),
            win(11, "1", "firefox", "YouTube"),
            win(12, "3", "firefox", "GitHub - Issues"),
        ];
        let all_refs: Vec<&WindowEntry> = windows.iter().collect();
        assert_eq!(
            workspace_counts(&workspaces, &all_refs),
            vec![("1".into(), 2), ("2".into(), 0), ("3".into(), 1)]
        );

        let gh = filter_by_query(&windows, "github");
        assert_eq!(
            workspace_counts(&workspaces, &gh),
            vec![("1".into(), 1), ("2".into(), 0), ("3".into(), 1)]
        );
    }

    #[test]
    fn extra_filter_narrows_in_place_and_exits_when_query_replaced() {
        assert_eq!(extract_extra_filter("fire", "fire"), Some(String::new()));
        assert_eq!(
            extract_extra_filter("fire", "fire youtube"),
            Some("youtube".into())
        );
        assert_eq!(extract_extra_filter("fire", "alacritty"), None);
        assert_eq!(extract_extra_filter("", "term"), Some("term".into()));
    }

    #[test]
    fn visible_indices_handles_empty_solo_pair_carousel_and_narrow() {
        assert_eq!(visible_indices(0, 0, true), [None, None, None]);
        assert_eq!(visible_indices(1, 0, true), [None, Some(0), None]);
        assert_eq!(visible_indices(2, 0, true), [None, Some(0), Some(1)]);
        assert_eq!(visible_indices(2, 1, true), [Some(0), Some(1), None]);
        assert_eq!(visible_indices(4, 0, true), [Some(3), Some(0), Some(1)]);
        assert_eq!(visible_indices(4, 2, true), [Some(1), Some(2), Some(3)]);
        assert_eq!(visible_indices(4, 2, false), [None, Some(2), None]);
    }

    #[test]
    fn assign_slots_preserves_existing_physical_cards_when_gliding() {
        // Initial layout: slot 0 = win 10, slot 1 = win 20, slot 2 = win 30.
        let prev = [Some(10), Some(20), Some(30)];
        // Step right -> desired [left=20, center=30, right=40].
        // Slot 1 (win 20) glides to left, slot 2 (win 30) glides to center,
        // freed slot 0 takes incoming win 40 on the right!
        let assigned = assign_slots(prev, [Some(20), Some(30), Some(40)]);
        assert_eq!(assigned, [Some(1), Some(2), Some(0)]);
    }

    #[test]
    fn map_target_rect_is_exact_1_to_1_on_matching_output_and_scales_otherwise() {
        assert_eq!(
            map_target_rect((0, 30, 720, 870), (1440, 900), (1440.0, 900.0)),
            (0.0, 30.0, 720.0, 870.0)
        );
        assert_eq!(
            map_target_rect((0, 30, 960, 1050), (1920, 1080), (1440.0, 810.0)),
            (0.0, 22.5, 720.0, 787.5)
        );
    }

    #[test]
    fn focus_command_quotes_safe_workspaces_and_guards_injection() {
        assert_eq!(
            focus_command(42, Some("3:dev")),
            "workspace \"3:dev\"; [con_id=42] focus"
        );
        assert_eq!(focus_command(42, None), "[con_id=42] focus");
        assert_eq!(focus_command(42, Some("")), "[con_id=42] focus");
        assert_eq!(
            focus_command(42, Some("bad\"; exec x")),
            "[con_id=42] focus"
        );
    }
}
