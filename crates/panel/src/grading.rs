//! DaVinci Pro Grading Rail & `PreviewGuard` (Aperture Phase V3, Phase 3).
//!
//! When the user types a clear setting query (`blur`, `frost`, `dark`,
//! `night light`, `kelvin`, `24h`, …), Helm latches after the 160 ms Tier-2
//! dwell into `Phase::GradingRail`:
//! - `StageVeil` clears immediately to `0.0` (leaving 85%+ of the live desktop
//!   crystal clear, true-color, and unscaled).
//! - A single floating Liquid Glass rail docks at `bottom: 16 px`
//!   (`min(1320 px, 94vw) × 96 px`) beneath `#viewfinder`, hosting 3–4 live
//!   interactive `InlineControl` pods (`Slider`, `Toggle`, `Segmented`) plus
//!   a **Compare (Before)** hold/toggle control.
//! - [`PreviewGuard`] enables instant-mode bypass across all three backends
//!   (`theme::preview_instant`, `gamma::preview_kelvin`, `glass_fade::direct`
//!   and deferred GSettings/disk persistence), restores the pre-rail snapshot
//!   cleanly during Compare (Before), and guarantees clean commit/teardown on
//!   rail exit, hide, unmap, or `Drop`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;

use swaypplet_base_core::spawn::Timeout;
use swaypplet_launcher::{SearchSnapshot, sources};
use swaypplet_model::store::{self, Settings};
use swaypplet_settings::Open;
use swaypplet_settings_kit::search::{self, Choice, ControlKind, ControlTarget, ResolvedControl};
use swaypplet_ui::glass::{self, System, Tuning, TuningField};
use swaypplet_ui::ui::{self, GradingPod, GradingRailCard, SpatialStage};

use crate::OnSettings;
use crate::phase::StageGeometry;

/// Coalesce glass IPC pushes during rapid slider scrubbing (matching
/// `settings-glass`).
const GLASS_APPLY_DEBOUNCE_MS: u64 = 40;

/// Press duration threshold separating a quick click (toggle Compare Before)
/// from a press-and-hold peek (release returns to graded values).
const COMPARE_HOLD_MS: u64 = 250;

/// Whether a release after `elapsed` when Compare was `was_active_on_press`
/// should exit Compare mode (`true` = exit Compare, `false` = stay latched).
pub fn compare_release_should_exit(was_active_on_press: bool, elapsed: Duration) -> bool {
    was_active_on_press || elapsed >= Duration::from_millis(COMPARE_HOLD_MS)
}

/// Format a numeric slider value with its precision and optional unit suffix.
pub fn format_slider_value(value: f64, decimals: usize, unit: &str) -> String {
    if decimals == 0 {
        format!("{}{unit}", value.round() as i64)
    } else {
        format!("{value:.decimals$}{unit}")
    }
}

/// Whether `target` is a live desktop/visual grading control that belongs on
/// the unobstructed bottom `GradingRail` (0% veil + Compare Before).
///
/// All other `InlineControl` settings (`bar.*`, `alerts.*`, `capture.*`,
/// `launcher.*`, `look.motion`, `look.launch_zoom`, `daylight.fixed_times`)
/// edit directly inside the `680 px` Single-Slab Search sheet instead.
pub fn is_visual_control(target: ControlTarget) -> bool {
    match target {
        ControlTarget::Glass(_) => true,
        ControlTarget::Store(key) => matches!(
            key,
            "look.mode"
                | "look.accent"
                | "look.neutral"
                | "look.contrast"
                | "look.tint"
                | "look.apps_follow"
                | "look.video_speed"
                | "look.wallpaper_on_battery"
                | "night_light.enabled"
                | "night_light.night_k"
        ),
    }
}

/// Extract setting target IDs from `snap` (clear matches first, then other
/// setting matches).
fn setting_ids(snap: &SearchSnapshot) -> Vec<&str> {
    snap.clear_settings
        .iter()
        .chain(snap.other_settings.iter())
        .filter(|r| r.provider == sources::SETTING)
        .map(|r| r.identifier.as_str())
        .collect()
}

/// Whether `snap.clear_settings` contains at least one setting row that carries
/// a visual/desktop-grading `InlineControl` (so `Phase::GradingRail` only
/// latches for visual controls).
pub fn has_clear_control(snap: &SearchSnapshot) -> bool {
    snap.clear_settings
        .iter()
        .filter(|r| r.provider == sources::SETTING)
        .any(|r| {
            search::entry_for_id(&r.identifier)
                .and_then(|(_, entry)| entry.control)
                .is_some_and(|c| is_visual_control(c.target))
        })
}

/// Whether any matched setting in `snap` carries a visual/desktop-grading
/// `InlineControl` (for sticky reverse-hysteresis while backspacing inside
/// `Phase::GradingRail`).
pub fn has_any_control(snap: &SearchSnapshot) -> bool {
    setting_ids(snap).into_iter().any(|id| {
        search::entry_for_id(id)
            .and_then(|(_, entry)| entry.control)
            .is_some_and(|c| is_visual_control(c.target))
    })
}

/// Resolve 3–4 live visual [`ResolvedControl`] pods for `snap`.
pub fn resolve_pods(snap: &SearchSnapshot, max_pods: usize) -> Vec<ResolvedControl> {
    let ids: Vec<&str> = setting_ids(snap)
        .into_iter()
        .filter(|id| {
            search::entry_for_id(id)
                .and_then(|(_, entry)| entry.control)
                .is_some_and(|c| is_visual_control(c.target))
        })
        .collect();
    let mut resolved = search::resolve_grading_controls(&ids, max_pods * 2);
    resolved.retain(|p| is_visual_control(p.control.target));
    resolved.truncate(max_pods);
    resolved
}

// ── PreviewGuard ─────────────────────────────────────────────────────────────

struct GlassBaseline {
    system: System,
    before: Tuning,
    current: Tuning,
    after: Option<Tuning>,
    dirty: bool,
}

/// RAII instant-preview guard for live Grading Rail scrubbing and Compare
/// (Before) peeking across `model::store`, `theme`, `gamma`, and `glass.json`.
///
/// Guarantees that leaving the rail, hiding Helm, or dropping `Panel` always
/// restores normal theme/gamma transitions and cleans up every preview handle.
pub struct PreviewGuard {
    active: bool,
    comparing: bool,
    before_settings: Option<Settings>,
    after_settings: Option<Settings>,
    glass: Option<GlassBaseline>,
    glass_apply_timer: Timeout,
    /// When `true` (unit tests), skips writing `~/.config/swaypplet/glass.json`
    /// while still exercising the full state machine and instant-mode bypasses.
    skip_glass_disk_write: bool,
}

impl PreviewGuard {
    pub fn new() -> Self {
        Self {
            active: false,
            comparing: false,
            before_settings: None,
            after_settings: None,
            glass: None,
            glass_apply_timer: Timeout::new(),
            skip_glass_disk_write: cfg!(test),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn is_comparing(&self) -> bool {
        self.comparing
    }

    /// Snapshot pre-rail settings & glass tuning and enable instant-mode
    /// bypasses (`theme::preview_instant(true)` + deferred disk/portal writes).
    /// Idempotent while already active so minor query refinements inside the
    /// rail preserve the original "Before" snapshot.
    pub fn enter(&mut self) {
        if self.active {
            return;
        }
        self.active = true;
        self.comparing = false;
        self.before_settings = Some(store::current());
        self.after_settings = None;
        self.glass = System::load().map(|system| {
            let baseline = glass::active_tuning(&system);
            GlassBaseline {
                system,
                before: baseline.clone(),
                current: baseline,
                after: None,
                dirty: false,
            }
        });
        swaypplet_ui::theme::preview_instant(true);
    }

    /// Read the current glass tuning (from the active session if entered, else
    /// from `System::load` / override).
    pub fn current_glass(&self) -> Option<Tuning> {
        if let Some(g) = &self.glass {
            return Some(g.current.clone());
        }
        let system = System::load()?;
        Some(glass::active_tuning(&system))
    }

    /// Apply a live edit to a dotted `model::store` key.
    pub fn apply_store_value(&mut self, key: &str, value: serde_json::Value) {
        if !self.active {
            self.enter();
        }
        if self.comparing {
            self.comparing = false;
            self.after_settings = None;
            if let Some(g) = &mut self.glass {
                g.after = None;
            }
        }
        if key == "night_light.night_k"
            && let Some(k) = value
                .as_u64()
                .or_else(|| value.as_f64().map(|f| f.round() as u64))
        {
            swaypplet_ambient::gamma::preview_kelvin(Some(k as u32));
        }
        if let Err(err) = store::set_key(key, value) {
            log::warn!("grading: failed to set `{key}`: {err}");
        }
    }

    /// Apply a live edit to a `glass.json` [`TuningField`], debouncing
    /// compositor IPC at 40 ms via `glass_fade::direct` and deferring disk
    /// persistence until [`Self::commit_and_exit`].
    pub fn apply_glass_value(&mut self, field: TuningField, value: f64) {
        if !self.active {
            self.enter();
        }
        if self.comparing {
            self.comparing = false;
            self.after_settings = None;
            if let Some(g) = &mut self.glass {
                g.after = None;
            }
        }
        let Some(g) = &mut self.glass else {
            return;
        };
        field.set(&mut g.current, value);
        g.dirty = true;
        let tuning = g.current.clone();
        glass::set_preview_tuning(Some(tuning.clone()));
        let system = g.system.clone();
        self.glass_apply_timer
            .arm(Duration::from_millis(GLASS_APPLY_DEBOUNCE_MS), move || {
                let resolved = glass::for_mode(tuning.clone(), swaypplet_ui::theme::shown());
                system.apply(&resolved);
            });
    }

    /// Enter or exit Compare (Before) preview mode. Returns the new comparing
    /// state.
    pub fn set_comparing(&mut self, compare: bool) -> bool {
        if !self.active || self.comparing == compare {
            return self.comparing;
        }
        self.comparing = compare;
        if compare {
            self.after_settings = Some(store::current());
            swaypplet_ambient::gamma::preview_kelvin(None);
            if let Some(before) = self.before_settings.clone() {
                store::update(|s| *s = before);
            }
            self.glass_apply_timer.cancel();
            if let Some(g) = &mut self.glass
                && g.dirty
            {
                g.after = Some(g.current.clone());
                g.current = g.before.clone();
                glass::set_preview_tuning(Some(g.before.clone()));
                let resolved = glass::for_mode(g.before.clone(), swaypplet_ui::theme::shown());
                g.system.apply(&resolved);
            }
        } else {
            swaypplet_ambient::gamma::preview_kelvin(None);
            if let Some(after) = self.after_settings.take() {
                store::update(|s| *s = after);
            }
            self.glass_apply_timer.cancel();
            if let Some(g) = &mut self.glass
                && let Some(after_glass) = g.after.take()
            {
                g.current = after_glass.clone();
                glass::set_preview_tuning(Some(after_glass.clone()));
                let resolved = glass::for_mode(after_glass, swaypplet_ui::theme::shown());
                g.system.apply(&resolved);
            }
        }
        self.comparing
    }

    /// Commit any graded edits and cleanly release all instant-mode bypasses.
    /// Idempotent.
    pub fn commit_and_exit(&mut self) {
        if !self.active {
            return;
        }
        if self.comparing {
            self.set_comparing(false);
        }
        self.glass_apply_timer.cancel();
        if let Some(g) = self.glass.take()
            && g.dirty
            && g.current != g.before
        {
            let resolved = glass::for_mode(g.current.clone(), swaypplet_ui::theme::shown());
            g.system.apply(&resolved);
            if !self.skip_glass_disk_write {
                glass::save_override(&g.current);
            }
        }
        glass::set_preview_tuning(None);
        swaypplet_ambient::gamma::preview_kelvin(None);
        swaypplet_ui::theme::preview_instant(false);
        self.before_settings = None;
        self.after_settings = None;
        self.comparing = false;
        self.active = false;
    }
}

impl Drop for PreviewGuard {
    fn drop(&mut self) {
        self.commit_and_exit();
    }
}

// ── Live Pod Widget Bindings ─────────────────────────────────────────────────

enum PodWidget {
    Toggle {
        switch: gtk4::Switch,
        state_lbl: gtk4::Label,
    },
    Slider {
        scale: gtk4::Scale,
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        unit: &'static str,
    },
    Segmented {
        buttons: Vec<gtk4::Button>,
        choices: &'static [Choice],
    },
}

struct PodBinding {
    resolved: ResolvedControl,
    pod: GradingPod,
    widget: PodWidget,
}

struct GradingState {
    guard: PreviewGuard,
    pods: Vec<PodBinding>,
    active_pod: usize,
    visible: bool,
    alt_held: bool,
    /// Re-entrancy guard while programmatically syncing pod widgets from
    /// `store::current()` / `PreviewGuard`.
    syncing: Cell<bool>,
    compare_press_at: Cell<Option<Instant>>,
    compare_was_active_on_press: Cell<bool>,
}

struct GradingInner {
    card: GradingRailCard,
    state: RefCell<GradingState>,
    stage: gtk4::glib::WeakRef<SpatialStage>,
    on_settings: OnSettings,
}

/// Controller for the bottom `16 px` DaVinci Grading Rail (`Phase::GradingRail`).
#[derive(Clone)]
pub struct GradingRail {
    inner: Rc<GradingInner>,
}

impl GradingRail {
    pub fn new(stage: &SpatialStage, on_settings: OnSettings) -> Self {
        let card = ui::grading_rail();
        card.root.set_visible(false);

        let inner = Rc::new(GradingInner {
            card: card.clone(),
            state: RefCell::new(GradingState {
                guard: PreviewGuard::new(),
                pods: Vec::new(),
                active_pod: 0,
                visible: false,
                alt_held: false,
                syncing: Cell::new(false),
                compare_press_at: Cell::new(None),
                compare_was_active_on_press: Cell::new(false),
            }),
            stage: stage.downgrade(),
            on_settings,
        });

        // Compare (Before) press-and-hold / quick-click toggle gesture.
        {
            let gesture = gtk4::GestureClick::new();
            gesture.set_button(gtk4::gdk::BUTTON_PRIMARY);
            let weak = Rc::downgrade(&inner);
            gesture.connect_pressed(move |_, _, _, _| {
                let Some(inner) = weak.upgrade() else { return };
                on_compare_pressed(&inner);
            });
            let weak = Rc::downgrade(&inner);
            gesture.connect_released(move |_, _, _, _| {
                let Some(inner) = weak.upgrade() else { return };
                on_compare_released(&inner);
            });
            let weak = Rc::downgrade(&inner);
            gesture.connect_unpaired_release(move |_, _, _, _, _| {
                let Some(inner) = weak.upgrade() else { return };
                on_compare_released(&inner);
            });
            inner.card.compare_btn.add_controller(gesture);
        }

        // Open full Settings pane button.
        {
            let weak = Rc::downgrade(&inner);
            inner.card.open_btn.connect_clicked(move |_| {
                if let Some(inner) = weak.upgrade() {
                    open_active_row(&inner);
                }
            });
        }

        // Keep pod controls in sync when store changes (bound to `card.root`
        // so it drops cleanly with Panel).
        {
            let weak = Rc::downgrade(&inner);
            store::watch(&inner.card.root, move |_| {
                let Some(inner) = weak.upgrade() else { return };
                // The store notifies synchronously, and the guard writes it
                // while `state` is borrowed mutably (a pod edit, compare,
                // commit or revert): borrowing here then would panic, so
                // sync once that borrow is released.
                if inner.state.try_borrow().is_err() {
                    let weak = Rc::downgrade(&inner);
                    glib::idle_add_local_once(move || {
                        if let Some(inner) = weak.upgrade() {
                            sync_if_visible(&inner);
                        }
                    });
                    return;
                }
                sync_if_visible(&inner);
            });
        }

        Self { inner }
    }

    pub fn mount(&self, stage: &SpatialStage) {
        let initial = StageGeometry::compute(1440.0, 900.0);
        stage.add(&self.inner.card.root, initial.grading_rail);
        self.inner.card.root.set_visible(false);
    }

    /// Update the 3–4 live pods from a fresh `SearchSnapshot`. Skips widget
    /// rebuild when the resolved target set is unchanged so sliders never
    /// flicker while scrubbing or refining a query.
    pub fn update(&self, snap: &SearchSnapshot, max_pods: usize) {
        let resolved = resolve_pods(snap, max_pods);
        if resolved.is_empty() {
            return;
        }
        let same_targets = {
            let s = self.inner.state.borrow();
            s.pods.len() == resolved.len()
                && s.pods
                    .iter()
                    .zip(resolved.iter())
                    .all(|(a, b)| a.resolved.control.target == b.control.target)
        };
        if same_targets {
            sync_all_pods(&self.inner);
            return;
        }
        rebuild_pods(&self.inner, resolved);
    }

    /// Show or hide the Grading Rail for the active phase, entering or
    /// committing [`PreviewGuard`] cleanly.
    pub fn set_visible(&self, visible: bool, g: StageGeometry, animate: bool) {
        let Some(stage) = self.inner.stage.upgrade() else {
            return;
        };
        let was_visible = self.inner.card.root.is_visible();
        if visible {
            {
                let mut s = self.inner.state.borrow_mut();
                s.visible = true;
                s.guard.enter();
            }
            ui::set_grading_comparing(&self.inner.card, self.is_comparing());
            sync_all_pods(&self.inner);
            if !was_visible && animate {
                stage.set_pose(&self.inner.card.root, g.enter_grading_rail());
            }
            self.inner.card.root.set_visible(true);
            if animate {
                stage.animate_to(&self.inner.card.root, g.grading_rail);
            } else {
                stage.set_pose(&self.inner.card.root, g.grading_rail);
            }
        } else if was_visible
            || self.inner.state.borrow().visible
            || self.inner.state.borrow().guard.is_active()
        {
            self.commit_and_exit();
            self.inner.card.root.set_visible(false);
        }
    }

    /// Step the keyboard-focused pod (`Tab` / `Shift+Tab` / `↓` / `↑`).
    pub fn step_pod(&self, delta: i32) {
        {
            let mut s = self.inner.state.borrow_mut();
            let len = s.pods.len();
            if len == 0 {
                return;
            }
            let cur = s.active_pod.min(len - 1) as i32;
            s.active_pod = (cur + delta).rem_euclid(len as i32) as usize;
        }
        sync_active_pod_styles(&self.inner);
    }

    /// Adjust the active pod via `←`/`→` (`dir = -1 | 1`, `coarse = Shift`).
    pub fn adjust_active(&self, dir: i32, coarse: bool) -> bool {
        let action = {
            let s = self.inner.state.borrow();
            let Some(binding) = s.pods.get(s.active_pod) else {
                return false;
            };
            match &binding.widget {
                PodWidget::Slider { min, max, step, .. } => {
                    let cur = read_numeric(binding.resolved.control.target, &s.guard);
                    let mult = if coarse { 5.0 } else { 1.0 };
                    let next = (cur + f64::from(dir) * step * mult).clamp(*min, *max);
                    Some(PodEdit::Numeric(binding.resolved.control.target, next))
                }
                PodWidget::Toggle { .. } => {
                    Some(PodEdit::Bool(binding.resolved.control.target, dir > 0))
                }
                PodWidget::Segmented { choices, .. } => {
                    let cur_idx =
                        read_choice_index(binding.resolved.control.target, choices).unwrap_or(0);
                    let next_idx = (cur_idx as i32 + dir).rem_euclid(choices.len() as i32) as usize;
                    Some(PodEdit::Choice(
                        binding.resolved.control.target,
                        choices[next_idx].value,
                    ))
                }
            }
        };
        if let Some(edit) = action {
            apply_pod_edit(&self.inner, edit);
            true
        } else {
            false
        }
    }

    /// Activate the active pod on `Enter` (flips Toggle or cycles Segmented).
    pub fn activate_active(&self) -> bool {
        let action = {
            let s = self.inner.state.borrow();
            let Some(binding) = s.pods.get(s.active_pod) else {
                return false;
            };
            match &binding.widget {
                PodWidget::Toggle { .. } => {
                    let cur = read_bool(binding.resolved.control.target);
                    Some(PodEdit::Bool(binding.resolved.control.target, !cur))
                }
                PodWidget::Segmented { choices, .. } => {
                    let cur_idx =
                        read_choice_index(binding.resolved.control.target, choices).unwrap_or(0);
                    let next_idx = (cur_idx + 1) % choices.len();
                    Some(PodEdit::Choice(
                        binding.resolved.control.target,
                        choices[next_idx].value,
                    ))
                }
                PodWidget::Slider { .. } => None,
            }
        };
        if let Some(edit) = action {
            apply_pod_edit(&self.inner, edit);
            true
        } else {
            false
        }
    }

    /// `Alt+1..4`: focus pod `idx` and activate if Toggle or Segmented.
    pub fn activate_index(&self, idx: usize) -> bool {
        let valid = {
            let mut s = self.inner.state.borrow_mut();
            if idx >= s.pods.len() {
                false
            } else {
                s.active_pod = idx;
                true
            }
        };
        if !valid {
            return false;
        }
        sync_active_pod_styles(&self.inner);
        self.activate_active();
        true
    }

    /// Toggle Compare (Before) from keyboard (`Alt+B`).
    pub fn toggle_compare(&self) {
        let comparing = {
            let mut s = self.inner.state.borrow_mut();
            let next = !s.guard.is_comparing();
            s.guard.set_comparing(next)
        };
        ui::set_grading_comparing(&self.inner.card, comparing);
        sync_all_pods(&self.inner);
    }

    /// Whether Compare (Before) is currently showing the pre-rail snapshot.
    pub fn is_comparing(&self) -> bool {
        self.inner.state.borrow().guard.is_comparing()
    }

    /// Open the active pod's full settings row in `SettingsWindow`.
    pub fn open_active_in_settings(&self) {
        open_active_row(&self.inner);
    }

    /// Illuminate or dim `Alt+1..4` keycaps inside the Grading Rail.
    pub fn set_alt_hints(&self, held: bool) {
        let mut s = self.inner.state.borrow_mut();
        if s.alt_held == held {
            return;
        }
        s.alt_held = held;
        drop(s);
        ui::set_alt_hints(&self.inner.card.root, held);
    }

    /// Commit graded edits and release [`PreviewGuard`] (called on leaving
    /// `Phase::GradingRail`, hiding Helm, unmap, or Drop).
    pub fn commit_and_exit(&self) {
        let was_active = {
            let mut s = self.inner.state.borrow_mut();
            let active = s.visible || s.guard.is_active();
            s.visible = false;
            s.compare_press_at.set(None);
            s.compare_was_active_on_press.set(false);
            s.guard.commit_and_exit();
            active
        };
        if was_active {
            ui::set_grading_comparing(&self.inner.card, false);
        }
    }

    /// Full reset on Helm open.
    pub fn reset(&self) {
        self.commit_and_exit();
        self.set_alt_hints(false);
        {
            let mut s = self.inner.state.borrow_mut();
            s.pods.clear();
            s.active_pod = 0;
        }
        ui::clear_children(&self.inner.card.pods);
        self.inner.card.root.set_visible(false);
    }

    #[cfg(test)]
    pub fn pod_count_for_test(&self) -> usize {
        self.inner.state.borrow().pods.len()
    }
}

// ── Internal Wiring ──────────────────────────────────────────────────────────

enum PodEdit {
    Bool(ControlTarget, bool),
    Numeric(ControlTarget, f64),
    Choice(ControlTarget, &'static str),
}

fn on_compare_pressed(inner: &Rc<GradingInner>) {
    let comparing = {
        let mut s = inner.state.borrow_mut();
        let was_active = s.guard.is_comparing();
        s.compare_press_at.set(Some(Instant::now()));
        s.compare_was_active_on_press.set(was_active);
        if !was_active {
            s.guard.set_comparing(true)
        } else {
            was_active
        }
    };
    ui::set_grading_comparing(&inner.card, comparing);
    sync_all_pods(inner);
}

fn on_compare_released(inner: &Rc<GradingInner>) {
    let comparing = {
        let mut s = inner.state.borrow_mut();
        let Some(pressed_at) = s.compare_press_at.take() else {
            return;
        };
        let was_active = s.compare_was_active_on_press.replace(false);
        if compare_release_should_exit(was_active, pressed_at.elapsed()) {
            s.guard.set_comparing(false)
        } else {
            s.guard.is_comparing()
        }
    };
    ui::set_grading_comparing(&inner.card, comparing);
    sync_all_pods(inner);
}

fn open_active_row(inner: &Rc<GradingInner>) {
    let target_id = {
        let mut s = inner.state.borrow_mut();
        let id = s
            .pods
            .get(s.active_pod)
            .or_else(|| s.pods.first())
            .map(|p| p.resolved.id.clone());
        s.visible = false;
        s.guard.commit_and_exit();
        id
    };
    ui::set_grading_comparing(&inner.card, false);
    match target_id {
        Some(id) => (inner.on_settings)(Open::Row(id)),
        None => (inner.on_settings)(Open::Last),
    }
}

fn apply_pod_edit(inner: &Rc<GradingInner>, edit: PodEdit) {
    {
        let mut s = inner.state.borrow_mut();
        match edit {
            PodEdit::Bool(ControlTarget::Store(key), val) => {
                s.guard.apply_store_value(key, serde_json::Value::Bool(val));
            }
            PodEdit::Bool(ControlTarget::Glass(_), _) => {}
            PodEdit::Numeric(ControlTarget::Store(key), val) => {
                let json = store_numeric_value(key, val);
                s.guard.apply_store_value(key, json);
            }
            PodEdit::Numeric(ControlTarget::Glass(field), val) => {
                s.guard.apply_glass_value(field, val);
            }
            PodEdit::Choice(ControlTarget::Store(key), val) => {
                s.guard
                    .apply_store_value(key, serde_json::Value::String(val.to_string()));
            }
            PodEdit::Choice(ControlTarget::Glass(_), _) => {}
        }
    }
    ui::set_grading_comparing(&inner.card, inner.state.borrow().guard.is_comparing());
    sync_all_pods(inner);
}

/// Convert `val` to an integer JSON number when the store field is integer-typed
/// (e.g. `night_light.night_k`, `alerts.stack`) or float when float-typed
/// (`look.video_speed`).
fn store_numeric_value(key: &str, val: f64) -> serde_json::Value {
    let cur = store::with(|s| s.get(key));
    if cur.as_ref().is_some_and(|v| v.is_u64() || v.is_i64()) {
        serde_json::json!(val.round() as i64)
    } else {
        serde_json::json!(val)
    }
}

fn read_bool(target: ControlTarget) -> bool {
    match target {
        ControlTarget::Store(key) => store::with(|s| s.get(key))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        ControlTarget::Glass(_) => false,
    }
}

fn read_numeric(target: ControlTarget, guard: &PreviewGuard) -> f64 {
    match target {
        ControlTarget::Store(key) => store::with(|s| s.get(key))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0),
        ControlTarget::Glass(field) => guard
            .current_glass()
            .map(|t| field.get(&t))
            .unwrap_or_else(|| field.range().0),
    }
}

fn read_choice_index(target: ControlTarget, choices: &[Choice]) -> Option<usize> {
    let ControlTarget::Store(key) = target else {
        return None;
    };
    let val = store::with(|s| s.get(key))?;
    let current = val.as_str()?;
    choices.iter().position(|c| c.value == current)
}

fn rebuild_pods(inner: &Rc<GradingInner>, resolved: Vec<ResolvedControl>) {
    ui::clear_children(&inner.card.pods);
    let mut bindings = Vec::with_capacity(resolved.len());

    for (idx, item) in resolved.into_iter().enumerate() {
        let pod = ui::grading_pod(item.label, idx + 1);
        pod.root.set_tooltip_text(Some(item.subtitle));
        let target = item.control.target;

        // Clicking anywhere on a pod focuses it as the active pod.
        {
            let click = gtk4::GestureClick::new();
            let weak = Rc::downgrade(inner);
            click.connect_pressed(move |_, _, _, _| {
                let Some(inner) = weak.upgrade() else { return };
                focus_pod(&inner, idx);
            });
            pod.root.add_controller(click);
        }

        let widget = match item.control.kind {
            ControlKind::Toggle => {
                let on = read_bool(target);
                let state_lbl = ui::grading_toggle_state(on);
                let switch = ui::switch();
                switch.set_active(on);
                switch.set_focusable(false);
                switch.set_halign(gtk4::Align::End);

                let weak = Rc::downgrade(inner);
                switch.connect_state_set(move |_, active| {
                    if let Some(inner) = weak.upgrade() {
                        if inner.state.borrow().syncing.get() {
                            return glib::Propagation::Proceed;
                        }
                        focus_pod(&inner, idx);
                        apply_pod_edit(&inner, PodEdit::Bool(target, active));
                    }
                    glib::Propagation::Proceed
                });

                pod.body.append(&state_lbl);
                pod.body.append(&switch);
                PodWidget::Toggle { switch, state_lbl }
            }
            ControlKind::Slider {
                min,
                max,
                step,
                decimals,
                unit,
            } => {
                let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, min, max, step);
                ui::slider::adopt(&scale, ui::Density::Normal, ui::Arrows::Sideways);
                scale.set_draw_value(false);
                scale.set_hexpand(true);
                scale.set_valign(gtk4::Align::Center);
                scale.set_focusable(false);

                let weak = Rc::downgrade(inner);
                scale.connect_value_changed(move |s| {
                    let Some(inner) = weak.upgrade() else { return };
                    if inner.state.borrow().syncing.get() {
                        return;
                    }
                    let snapped = ((s.value() / step).round() * step).clamp(min, max);
                    focus_pod(&inner, idx);
                    apply_pod_edit(&inner, PodEdit::Numeric(target, snapped));
                });

                pod.body.append(&scale);
                PodWidget::Slider {
                    scale,
                    min,
                    max,
                    step,
                    decimals,
                    unit,
                }
            }
            ControlKind::Segmented { choices } => {
                let labels: Vec<&str> = choices.iter().map(|c| c.label).collect();
                let (container, buttons) = ui::grading_segmented(&labels);
                for (c_idx, btn) in buttons.iter().enumerate() {
                    let val = choices[c_idx].value;
                    let weak = Rc::downgrade(inner);
                    btn.connect_clicked(move |_| {
                        let Some(inner) = weak.upgrade() else { return };
                        focus_pod(&inner, idx);
                        apply_pod_edit(&inner, PodEdit::Choice(target, val));
                    });
                }
                pod.body.append(&container);
                PodWidget::Segmented { buttons, choices }
            }
        };

        inner.card.pods.append(&pod.root);
        bindings.push(PodBinding {
            resolved: item,
            pod,
            widget,
        });
    }

    {
        let mut s = inner.state.borrow_mut();
        s.pods = bindings;
        s.active_pod = 0;
    }
    sync_all_pods(inner);
    sync_active_pod_styles(inner);
}

fn focus_pod(inner: &Rc<GradingInner>, idx: usize) {
    let changed = {
        let mut s = inner.state.borrow_mut();
        if idx >= s.pods.len() || s.active_pod == idx {
            false
        } else {
            s.active_pod = idx;
            true
        }
    };
    if changed {
        sync_active_pod_styles(inner);
    }
}

fn sync_active_pod_styles(inner: &Rc<GradingInner>) {
    let s = inner.state.borrow();
    for (i, binding) in s.pods.iter().enumerate() {
        ui::set_grading_pod_active(&binding.pod, i == s.active_pod);
    }
}

fn sync_if_visible(inner: &Rc<GradingInner>) {
    let visible = inner.state.borrow().visible;
    if visible {
        sync_all_pods(inner);
    }
}

fn sync_all_pods(inner: &Rc<GradingInner>) {
    let s = inner.state.borrow();
    if s.syncing.replace(true) {
        return;
    }
    for binding in &s.pods {
        let target = binding.resolved.control.target;
        match &binding.widget {
            PodWidget::Toggle { switch, state_lbl } => {
                let on = read_bool(target);
                if switch.is_active() != on {
                    switch.set_active(on);
                }
                ui::set_grading_toggle_state(state_lbl, on);
                binding.pod.value.set_text("");
            }
            PodWidget::Slider {
                scale,
                decimals,
                unit,
                ..
            } => {
                let val = read_numeric(target, &s.guard);
                if (scale.value() - val).abs() > 1e-6 {
                    scale.set_value(val);
                }
                binding
                    .pod
                    .value
                    .set_text(&format_slider_value(val, *decimals, unit));
            }
            PodWidget::Segmented { buttons, choices } => {
                let active_idx = read_choice_index(target, choices).unwrap_or(0);
                ui::set_grading_segment_active(buttons, active_idx);
                if let Some(ch) = choices.get(active_idx) {
                    binding.pod.value.set_text(ch.label);
                }
            }
        }
    }
    s.syncing.set(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use swaypplet_model::store::ThemeMode;

    // Both `preview_guard_*` tests mutate process-global `store`,
    // `preview_instant` and `gamma`, and arm timers on the default main
    // context, as the Helm's test does: all on the one GTK thread. On their
    // own threads they failed when that thread had the context.

    #[test]
    fn preview_guard_restores_before_on_compare_and_reapplies_on_release() {
        swaypplet_ui::gtk_test::run("preview guard compare", || {
            let initial = store::current();
            let mut guard = PreviewGuard::new();
            guard.enter();
            assert!(guard.is_active());
            assert!(swaypplet_ui::theme::is_preview_instant());
            assert!(store::is_save_deferred());

            // Edit mode + night warmth live inside the rail.
            let target_mode = if initial.look().mode == ThemeMode::Light {
                "dark"
            } else {
                "light"
            };
            guard.apply_store_value("look.mode", serde_json::json!(target_mode));
            guard.apply_store_value("night_light.night_k", serde_json::json!(2800));
            assert_eq!(store::with(|s| s.night_light().night_k), 2800);
            assert_eq!(
                swaypplet_ambient::gamma::active_preview_kelvin(),
                Some(2800)
            );

            // Compare (Before) restores the pre-rail snapshot cleanly.
            assert!(guard.set_comparing(true));
            assert_eq!(store::current(), initial);
            assert_eq!(swaypplet_ambient::gamma::active_preview_kelvin(), None);

            // Releasing Compare re-applies the graded state.
            assert!(!guard.set_comparing(false));
            assert_eq!(store::with(|s| s.night_light().night_k), 2800);

            // Restore original settings before committing so tests leave store clean.
            store::update(|s| *s = initial.clone());
            guard.commit_and_exit();
            assert!(!guard.is_active());
            assert!(!swaypplet_ui::theme::is_preview_instant());
            assert!(!store::is_save_deferred());
            assert_eq!(swaypplet_ambient::gamma::active_preview_kelvin(), None);
        });
    }

    #[test]
    fn preview_guard_drop_always_clears_instant_mode_and_gamma_preview() {
        swaypplet_ui::gtk_test::run("preview guard drop", || {
            let initial = store::current();
            {
                let mut guard = PreviewGuard::new();
                guard.enter();
                guard.apply_store_value("night_light.night_k", serde_json::json!(2500));
                assert!(swaypplet_ui::theme::is_preview_instant());
                assert_eq!(
                    swaypplet_ambient::gamma::active_preview_kelvin(),
                    Some(2500)
                );
                // Put back initial before drop so store stays untouched.
                store::update(|s| *s = initial.clone());
            }
            assert!(!swaypplet_ui::theme::is_preview_instant());
            assert!(!store::is_save_deferred());
            assert_eq!(swaypplet_ambient::gamma::active_preview_kelvin(), None);
        });
    }

    #[test]
    fn hold_vs_toggle_compare_release_logic() {
        // Quick click (< 250 ms) while inactive stays latched (toggle on).
        assert!(!compare_release_should_exit(
            false,
            Duration::from_millis(80)
        ));
        // Hold (>= 250 ms) while inactive exits on release.
        assert!(compare_release_should_exit(
            false,
            Duration::from_millis(250)
        ));
        assert!(compare_release_should_exit(
            false,
            Duration::from_millis(600)
        ));
        // Clicking while already latched always toggles off.
        assert!(compare_release_should_exit(true, Duration::from_millis(50)));
    }

    #[test]
    fn format_slider_value_formats_precision_and_units() {
        assert_eq!(format_slider_value(3500.0, 0, " K"), "3500 K");
        assert_eq!(format_slider_value(1.25, 2, "×"), "1.25×");
        assert_eq!(format_slider_value(0.015, 3, ""), "0.015");
    }

    #[test]
    fn visual_vs_inline_grading_rail_classification() {
        // Glass fields + visual Look + Night Light trigger GradingRail.
        assert!(is_visual_control(ControlTarget::Glass(TuningField::Frost)));
        assert!(is_visual_control(ControlTarget::Glass(
            TuningField::Clarity
        )));
        for key in [
            "look.mode",
            "look.accent",
            "look.neutral",
            "look.contrast",
            "look.tint",
            "look.apps_follow",
            "look.video_speed",
            "look.wallpaper_on_battery",
            "night_light.enabled",
            "night_light.night_k",
        ] {
            assert!(
                is_visual_control(ControlTarget::Store(key)),
                "expected visual: {key}"
            );
        }

        // Non-visual controls stay inline in the 680 px Search slab.
        for key in [
            "bar.clock_24h",
            "bar.clock_date",
            "alerts.linger",
            "alerts.corner",
            "alerts.stack",
            "alerts.quiet",
            "capture.annotate",
            "launcher.frecency",
            "look.motion",
            "look.launch_zoom",
            "daylight.fixed_times",
        ] {
            assert!(
                !is_visual_control(ControlTarget::Store(key)),
                "expected inline-only: {key}"
            );
        }
    }
}
