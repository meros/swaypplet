//! Aperture Phase V3 state machine (`PhaseController`), Two-Tier Anchor Latch,
//! and responsive `SpatialStage` pose geometry.
//!
//! Two-Tier Anchor Latch (spec §3.3):
//! 1. **Tier 1 — Explicit Prefixes (`=`, `>`, `:`, `!`, `@`, `/`):** Commit at
//!    `0 ms` because the user consciously invoked a mode.
//! 2. **Tier 2 — Natural-Language Queries (`blur`, `dark`, `night light`, `2*21`):**
//!    Keep typing echo at `0 ms` inside `Triptych` (`9vh`); migrate into
//!    `GradingRail` or `Monolith` only when top-intent confidence is
//!    unambiguous AND [`NATURAL_DWELL_MS`] (`160 ms`) has elapsed since the
//!    last keystroke (or immediately on `Down`/`Tab` via [`PhaseController::commit_pending`]).
//! 3. **Sticky Reverse-Hysteresis:** Once latched into `GradingRail` or
//!    `Monolith`, backspacing 1–2 characters never yanks the viewfinder back up
//!    to `9vh` until the query is cleared to empty or flips decisively to a
//!    non-matching domain.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use swaypplet_ui::ui::Pose;

/// Natural-language dwell duration before migrating off `Triptych` (`9vh`)
/// into a task-specific phase (`GradingRail` or `Monolith`).
pub const NATURAL_DWELL_MS: u64 = 160;

/// How many backspaced characters remain sticky inside a Tier-2 latched phase
/// before releasing back to `Triptych` if domain confidence has faded.
const STICKY_BACKSPACE_CHARS: usize = 2;

/// Hero viewfinder pill height in logical pixels: exact `2 × --radius-card`
/// (`66 px`) true capsule, concentric with the `40 px` (`--row-height`) cog at
/// `--space-4` (`12 px`) padding + `1 px` border (`20 + 12 + 1 = 33`). Kept
/// uniform across phases so `Rest <-> Triptych / SpatialPage` is a pure GPU
/// vertical glide with zero per-frame `SearchEntry` re-layout.
pub const VIEWFINDER_H: f64 = 66.0;

/// The seven polymorphic Aperture Phase V3 stages plus `Rest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Rest,
    Triptych,
    CinemaScope,
    GradingRail,
    Monolith,
    QuakeCurtain,
    SpatialPage,
    LightTable,
}

impl Phase {
    /// Atmospheric backdrop veil opacity (`StageVeil`) behind Helm's Liquid
    /// Glass slabs for `mode`.
    ///
    /// Separates foreground glass planes cleanly without shifting or zooming
    /// desktop geometry, avoiding typing startle, wallpaper edge-slivers, and
    /// alpha-bleed through opaque windows:
    /// - Live-desktop-clear stages (`Rest`, `GradingRail`, `QuakeCurtain`): `0.0`
    ///   (unmapped, zero overhead, 100% true-color desktop).
    /// - Single-slab stages (`Monolith`, `SpatialPage`): whisper-light veil so
    ///   text and numbers behind the slab stay razor-sharp.
    /// - Broad multi-slab search (`Triptych`, `LightTable`): calm focus veil
    ///   lifting the 3 air-gapped glass lanes forward.
    /// - Panoramic window overview (`CinemaScope`, entered explicitly via `Tab`):
    ///   deeper theatrical veil framing the live 16:9 window cards while
    ///   keeping the desktop at `1 1 0 0` so 1:1 Spatial Zoom lands pixel-exact.
    pub const fn veil_alpha(self, mode: swaypplet_tokens::Mode) -> f64 {
        match (self, mode) {
            (Phase::Rest | Phase::GradingRail | Phase::QuakeCurtain, _) => 0.0,
            (Phase::Monolith | Phase::SpatialPage, swaypplet_tokens::Mode::Dark) => 0.10,
            (Phase::Monolith | Phase::SpatialPage, swaypplet_tokens::Mode::Light) => 0.05,
            (Phase::Triptych | Phase::LightTable, swaypplet_tokens::Mode::Dark) => 0.22,
            (Phase::Triptych | Phase::LightTable, swaypplet_tokens::Mode::Light) => 0.12,
            (Phase::CinemaScope, swaypplet_tokens::Mode::Dark) => 0.38,
            (Phase::CinemaScope, swaypplet_tokens::Mode::Light) => 0.22,
        }
    }

    /// Leading morphing aperture glyph for `#viewfinder`.
    pub const fn glyph(self) -> &'static str {
        match self {
            Phase::Rest | Phase::Triptych => "󰍉",
            Phase::CinemaScope => "󰖯",
            Phase::GradingRail => "󰒓",
            Phase::Monolith => "󰃬",
            Phase::QuakeCurtain => swaypplet_ui::ui::icons::TERMINAL,
            Phase::SpatialPage => "󰀻",
            Phase::LightTable => "󰅍",
        }
    }

    /// Compact mode chip label shown inside `#viewfinder`, if any.
    pub const fn chip(self) -> Option<&'static str> {
        match self {
            Phase::Rest | Phase::Triptych => None,
            Phase::CinemaScope => Some("Windows"),
            Phase::GradingRail => Some("Settings"),
            Phase::Monolith => Some("Calc"),
            Phase::QuakeCurtain => Some("Run"),
            Phase::SpatialPage => None,
            Phase::LightTable => Some("Browse"),
        }
    }
}

/// Top-intent classification for a plain (non-prefixed) query, supplied from
/// `LauncherView`'s instant local pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuerySignals {
    /// Unambiguous setting match (whole-word title/keyword hit).
    pub clear_setting: bool,
    /// Any partial/fuzzy setting match still present (for sticky hysteresis).
    pub any_setting: bool,
    /// Natural arithmetic expression (`calc::looks_like_arithmetic`).
    pub natural_calc: bool,
    /// Still contains numeric/operator characters (for sticky hysteresis in
    /// `Monolith` when backspacing `"2*21"` -> `"2*"`).
    pub calc_like: bool,
    /// The query routes directly to a Helm deck page (`:wifi`, `:audio`, `:`).
    pub routes_page: bool,
    /// Non-setting app/window matches exist (for decisive domain flip check).
    pub has_app_match: bool,
}

/// Pure, timer-agnostic Two-Tier Anchor Latch state machine.
///
/// Driving this synchronously from tests verifies every timing, dwell, and
/// hysteresis edge case without sleeping on a GLib main loop.
#[derive(Clone, Debug)]
pub struct PhaseMachine {
    phase: Phase,
    /// Candidate Tier-2 phase awaiting the 160 ms dwell timer.
    pending: Option<(Phase, String)>,
    /// Query snapshot at the moment a Tier-2 phase latched, for sticky
    /// reverse-hysteresis on backspace.
    latched_query: Option<String>,
    /// Whether the current phase was entered via a Tier-1 explicit prefix
    /// (which does not use Tier-2 sticky hysteresis).
    explicit: bool,
}

/// Action the host should take after [`PhaseMachine::on_query`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatchAction {
    /// Phase stayed the same and no dwell timer needs arming.
    Stay(Phase),
    /// Phase changed immediately (`0 ms`). Cancel any running dwell timer.
    Commit(Phase),
    /// Stay in `current` for now, and arm (or reset) the `160 ms` dwell timer
    /// to transition to `pending` when it fires.
    ArmDwell { current: Phase, pending: Phase },
}

impl PhaseMachine {
    pub fn new() -> Self {
        Self {
            phase: Phase::Rest,
            pending: None,
            latched_query: None,
            explicit: false,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    #[cfg(test)]
    pub fn pending(&self) -> Option<Phase> {
        self.pending.as_ref().map(|(p, _)| *p)
    }

    /// Reset to `Phase::Rest` (on open or query clear).
    pub fn reset(&mut self) -> Phase {
        self.phase = Phase::Rest;
        self.pending = None;
        self.latched_query = None;
        self.explicit = false;
        Phase::Rest
    }

    /// Force a direct phase transition (e.g. outside door `open_page`,
    /// `Tab` into `CinemaScope`, or `Esc` unwind).
    pub fn force(&mut self, phase: Phase) -> Phase {
        self.phase = phase;
        self.pending = None;
        self.latched_query = None;
        self.explicit = matches!(
            phase,
            Phase::SpatialPage | Phase::QuakeCurtain | Phase::LightTable | Phase::CinemaScope
        );
        phase
    }

    /// Classify an explicit Tier-1 prefix (`0 ms` commit).
    pub fn explicit_prefix(text: &str, _routes_page: bool) -> Option<Phase> {
        let trimmed = text.trim_start();
        if trimmed.is_empty() {
            return Some(Phase::Rest);
        }
        let first = trimmed.chars().next()?;
        match first {
            '=' => Some(Phase::Monolith),
            '>' => Some(Phase::QuakeCurtain),
            '!' | '@' | '/' => Some(Phase::LightTable),
            ':' => Some(Phase::SpatialPage),
            _ => None,
        }
    }

    /// Process a query update and return what the host should commit or arm.
    pub fn on_query(&mut self, text: &str, signals: QuerySignals) -> LatchAction {
        let trimmed = text.trim();

        // Empty query always returns cleanly to Rest at 0 ms.
        if trimmed.is_empty() {
            let changed = self.phase != Phase::Rest || self.pending.is_some();
            self.reset();
            return if changed {
                LatchAction::Commit(Phase::Rest)
            } else {
                LatchAction::Stay(Phase::Rest)
            };
        }

        // Tier 1: Explicit prefixes commit at 0 ms.
        if let Some(target) = Self::explicit_prefix(trimmed, signals.routes_page) {
            self.pending = None;
            self.latched_query = None;
            self.explicit = target != Phase::Rest;
            let changed = self.phase != target;
            self.phase = target;
            return if changed {
                LatchAction::Commit(target)
            } else {
                LatchAction::Stay(target)
            };
        }

        // Plain natural-language query.
        // While inside CinemaScope, stay in CinemaScope so typing additional
        // filter words narrows the panoramic window deck in place (CinemaScope
        // itself calls `force(Phase::Triptych)` if the user replaces the query
        // completely).
        if self.phase == Phase::CinemaScope {
            self.pending = None;
            return LatchAction::Stay(Phase::CinemaScope);
        }

        // Determine unambiguous Tier-2 candidate intent.
        let candidate = if signals.natural_calc {
            Some(Phase::Monolith)
        } else if signals.clear_setting && !signals.has_app_match {
            // An app or window match outranks a setting: stay in the
            // Triptych so the Apps lane keeps focus.
            Some(Phase::GradingRail)
        } else {
            None
        };

        // Sticky reverse-hysteresis: if we are already latched in a Tier-2
        // phase (`GradingRail` or `Monolith`), resist yanking the viewfinder
        // back to `Triptych` on 1–2 backspaced characters unless the query
        // flipped decisively to a non-matching domain.
        if !self.explicit && matches!(self.phase, Phase::GradingRail | Phase::Monolith) {
            let keep = self.should_stay_latched(trimmed, signals, candidate);
            if keep {
                // Keep latched query updated if the user extended the matching
                // query further inside the same domain.
                if candidate == Some(self.phase) {
                    self.latched_query = Some(trimmed.to_string());
                }
                self.pending = None;
                return LatchAction::Stay(self.phase);
            }
            // Decisive flip away from latched domain: release to Triptych (or
            // arm a new dwell if the other Tier-2 intent is clear).
            self.latched_query = None;
            self.phase = Phase::Triptych;
            if let Some(next) = candidate {
                self.pending = Some((next, trimmed.to_string()));
                return LatchAction::ArmDwell {
                    current: Phase::Triptych,
                    pending: next,
                };
            }
            self.pending = None;
            return LatchAction::Commit(Phase::Triptych);
        }

        // Coming from Rest or an explicit prefix phase -> move immediately to
        // Triptych at 0 ms so typing echo happens immediately inside the anchor.
        let prev = self.phase;
        self.explicit = false;
        self.latched_query = None;
        self.phase = Phase::Triptych;

        if let Some(next) = candidate {
            self.pending = Some((next, trimmed.to_string()));
            return LatchAction::ArmDwell {
                current: Phase::Triptych,
                pending: next,
            };
        }

        self.pending = None;
        if prev != Phase::Triptych {
            LatchAction::Commit(Phase::Triptych)
        } else {
            LatchAction::Stay(Phase::Triptych)
        }
    }

    /// Commit any pending Tier-2 dwell transition (called when the `160 ms`
    /// timer fires, or immediately on `Down`/`Tab`).
    pub fn commit_pending(&mut self) -> Option<Phase> {
        let (target, query) = self.pending.take()?;
        self.phase = target;
        self.latched_query = Some(query);
        self.explicit = false;
        Some(target)
    }

    fn should_stay_latched(
        &self,
        trimmed: &str,
        signals: QuerySignals,
        candidate: Option<Phase>,
    ) -> bool {
        // Still cleanly matches the latched phase.
        if candidate == Some(self.phase) {
            return true;
        }
        // Decisive flip to the *other* unambiguous Tier-2 intent.
        if candidate.is_some() {
            return false;
        }

        let is_short_backspace = self.latched_query.as_deref().is_some_and(|latched| {
            let l_chars = latched.chars().count();
            let t_chars = trimmed.chars().count();
            latched.starts_with(trimmed)
                && t_chars < l_chars
                && l_chars.saturating_sub(t_chars) <= STICKY_BACKSPACE_CHARS
        });

        match self.phase {
            Phase::GradingRail => {
                // Keep latched on 1–2 char backspace, OR while partial setting
                // matches remain without an overriding app-only flip.
                is_short_backspace || (signals.any_setting && !signals.has_app_match)
            }
            Phase::Monolith => {
                // Keep latched on 1–2 char backspace (e.g. "2*21" -> "2*"), or
                // while the input is still arithmetic-shaped.
                is_short_backspace || signals.calc_like
            }
            _ => false,
        }
    }
}

type OnPhase = Rc<dyn Fn(Phase)>;

/// GLib-wired `PhaseController` wrapping [`PhaseMachine`] with a `160 ms`
/// cancellable dwell timer (`swaypplet_base::spawn::Timeout`).
#[derive(Clone)]
pub struct PhaseController {
    machine: Rc<RefCell<PhaseMachine>>,
    dwell: Rc<swaypplet_base::spawn::Timeout>,
    on_phase: Rc<RefCell<Option<OnPhase>>>,
}

impl PhaseController {
    pub fn new() -> Self {
        Self {
            machine: Rc::new(RefCell::new(PhaseMachine::new())),
            dwell: Rc::new(swaypplet_base::spawn::Timeout::new()),
            on_phase: Rc::new(RefCell::new(None)),
        }
    }

    pub fn phase(&self) -> Phase {
        self.machine.borrow().phase()
    }

    /// Register the single callback fired whenever the committed [`Phase`]
    /// changes (either at `0 ms` or after the `160 ms` dwell).
    pub fn set_on_phase(&self, f: impl Fn(Phase) + 'static) {
        *self.on_phase.borrow_mut() = Some(Rc::new(f));
    }

    /// Cancel any pending dwell timer and return to `Phase::Rest`.
    pub fn reset(&self) {
        self.dwell.cancel();
        let prev = self.machine.borrow().phase();
        let now = self.machine.borrow_mut().reset();
        if prev != now {
            self.emit(now);
        }
    }

    /// Cancel any pending dwell timer (e.g. on window unmap).
    pub fn cancel_pending(&self) {
        self.dwell.cancel();
        self.machine.borrow_mut().pending = None;
    }

    /// Force an immediate phase transition (e.g. `open_page` or `Esc` unwind).
    pub fn force(&self, phase: Phase) {
        self.dwell.cancel();
        let prev = self.machine.borrow().phase();
        let now = self.machine.borrow_mut().force(phase);
        if prev != now {
            self.emit(now);
        }
    }

    /// Update the state machine with the current query and local signals.
    pub fn on_query(&self, text: &str, signals: QuerySignals) {
        self.dwell.cancel();
        let prev = self.machine.borrow().phase();
        let action = self.machine.borrow_mut().on_query(text, signals);
        match action {
            LatchAction::Stay(_) => {}
            LatchAction::Commit(next) => {
                if next != prev {
                    self.emit(next);
                }
            }
            LatchAction::ArmDwell { current, .. } => {
                if current != prev {
                    self.emit(current);
                }
                let machine = Rc::downgrade(&self.machine);
                let on_phase = Rc::downgrade(&self.on_phase);
                self.dwell
                    .arm(Duration::from_millis(NATURAL_DWELL_MS), move || {
                        let Some(machine) = machine.upgrade() else {
                            return;
                        };
                        let committed = machine.borrow_mut().commit_pending();
                        if let (Some(next), Some(cb_cell)) = (committed, on_phase.upgrade())
                            && let Some(cb) = cb_cell.borrow().clone()
                        {
                            cb(next);
                        }
                    });
            }
        }
    }

    /// Commit any pending Tier-2 dwell immediately (e.g. user pressed `Down`
    /// or `Tab` before `160 ms` elapsed).
    pub fn commit_pending(&self) -> bool {
        self.dwell.cancel();
        let committed = self.machine.borrow_mut().commit_pending();
        if let Some(next) = committed {
            self.emit(next);
            true
        } else {
            false
        }
    }

    fn emit(&self, phase: Phase) {
        let cb = self.on_phase.borrow().clone();
        if let Some(cb) = cb {
            cb(phase);
        }
    }
}

/// Whether `text` still looks arithmetic-shaped while backspacing inside
/// `Monolith` (contains digits and an operator or function token, e.g. `"2*"`).
pub fn looks_calc_like(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    let has_digit = t.chars().any(|c| c.is_ascii_digit());
    let has_op = t
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | '×' | '÷' | '−'));
    has_digit
        && has_op
        && t.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    ' ' | '.'
                        | ','
                        | '_'
                        | '+'
                        | '-'
                        | '*'
                        | '/'
                        | '%'
                        | '^'
                        | '('
                        | ')'
                        | '×'
                        | '÷'
                        | '−'
                        | '·'
                )
        })
}

// ── Responsive SpatialStage Pose Geometry ────────────────────────────────────

/// Responsive column count for the 3-Lane Triptych (spec §3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriptychCols {
    /// `width >= 960 px`: Left (26%), Center (46%), Right (28%).
    Three,
    /// `700 px <= width < 960 px`: Left (34%), Center (66%); Right hidden.
    Two,
    /// `width < 700 px`: Center (100% unified); Left & Right hidden.
    One,
}

/// Flanking scale factor for CinemaScope side cards (`1.0×` center, `0.88×`
/// flanking — spec §3.4 #2).
pub const CINEMA_FLANK_SCALE: f64 = 0.88;

/// Bottom margin for the DaVinci Grading Rail in logical pixels (spec §3.4 #3).
pub const GRADING_BOTTOM_MARGIN: f64 = 16.0;

/// Height of the DaVinci Grading Rail glass slab in logical pixels (spec §3.4 #3).
pub const GRADING_RAIL_H: f64 = 96.0;

/// Target width & height of the centered Braun Calculator Monolith (spec §3.4 #4).
pub const MONOLITH_W: f64 = 460.0;
pub const MONOLITH_H: f64 = 260.0;

/// Maximum viewport height ratio for the flush-top QuakeCurtain (spec §3.4 #5).
pub const QUAKE_MAX_VH: f64 = 0.40;

/// All slab target poses for a given `(stage_w, stage_h)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageGeometry {
    pub stage_w: f64,
    pub stage_h: f64,
    pub cols: TriptychCols,
    pub viewfinder_rest: Pose,
    pub viewfinder_triptych: Pose,
    pub viewfinder_page: Pose,
    pub viewfinder_cinema: Pose,
    pub viewfinder_grading: Pose,
    pub viewfinder_monolith: Pose,
    pub viewfinder_quake: Pose,
    pub workspace_rail: Pose,
    pub triptych_left: Pose,
    pub triptych_center: Pose,
    pub triptych_right: Pose,
    pub page_slab: Pose,
    pub grading_rail: Pose,
    pub monolith_slab: Pose,
    pub quake_curtain: Pose,
    /// Width of the right `28%` history/runner rail inside `QuakeCurtain`.
    pub quake_rail_w: i32,
    /// Maximum number of live pods in the DaVinci Grading Rail (`4` on wide
    /// screens, `3` on narrower outputs so sliders stay wide and tactile).
    pub grading_max_pods: usize,
    /// Whether the stage is wide enough (`>= 860 px`) for the 3-card
    /// panoramic CinemaScope deck; narrow outputs display the centered solo
    /// card cleanly without clipping or overlap.
    pub cinema_wide: bool,
    /// `[left_flank (0.88x), center_active (1.0x), right_flank (0.88x)]`
    /// panoramic glass card poses.
    pub cinema_slots: [Pose; 3],
    /// Centered panoramic solo card pose (used when 1 window matches or on
    /// narrow outputs).
    pub cinema_solo: Pose,
    /// 16:9 `LivePicture` box inside each 3-card deck slot (logical pixels).
    pub cinema_pic_size: (i32, i32),
    /// 16:9 `LivePicture` box inside the solo panoramic card (logical pixels).
    pub cinema_solo_pic_size: (i32, i32),
}

impl StageGeometry {
    /// Compute non-overlapping slab poses for `stage_w × stage_h`.
    pub fn compute(stage_w: f64, stage_h: f64) -> Self {
        let w = stage_w.max(320.0);
        let h = stage_h.max(240.0);
        let margin_x = f64::from(swaypplet_tokens::space(4)); // 12 px outer safety
        let gutter = f64::from(swaypplet_tokens::space(4)); // 12 px air gap (--space-4)
        let max_w = (w - margin_x * 2.0).max(280.0);

        // ── Rest pill: hero standalone command bar, centered at 24vh ──
        let rest_w = (w * 0.48).clamp(540.0, 740.0).min(max_w);
        let rest_x = ((w - rest_w) * 0.5).round();
        let rest_floor = 160.0_f64.min((h * 0.20).max(16.0));
        let rest_y = (h * 0.24).clamp(rest_floor, 300.0).round();
        let viewfinder_rest = Pose::rect(rest_x, rest_y, rest_w.round(), VIEWFINDER_H);

        // ── Triptych viewfinder: top 9vh, matching Rest width for smooth glide ──
        let tri_vf_w = rest_w;
        let tri_vf_x = ((w - tri_vf_w) * 0.5).round();
        let tri_vf_y = (h * 0.09).clamp(16.0, 120.0).round();
        let viewfinder_triptych = Pose::rect(tri_vf_x, tri_vf_y, tri_vf_w.round(), VIEWFINDER_H);

        // ── Triptych 3-Lane slabs: width min(1260, 92vw), responsive 3 -> 2 -> 1 ──
        let cols = if w >= 960.0 {
            TriptychCols::Three
        } else if w >= 700.0 {
            TriptychCols::Two
        } else {
            TriptychCols::One
        };
        let slab_y = (tri_vf_y + VIEWFINDER_H + gutter).round();
        let bottom_pad = (h * 0.06).clamp(16.0, 48.0).round();
        let slab_h = (h - slab_y - bottom_pad).clamp(160.0, 560.0).round();
        let total_w = (w * 0.92).min(1260.0).min(max_w).round();
        let start_x = ((w - total_w) * 0.5).round();

        let (triptych_left, triptych_center, triptych_right) = match cols {
            TriptychCols::Three => {
                let inner_w = (total_w - gutter * 2.0).max(240.0);
                let lw = (inner_w * 0.26).round();
                let cw = (inner_w * 0.46).round();
                let rw = (inner_w - lw - cw).max(120.0);
                let lx = start_x;
                let cx = lx + lw + gutter;
                let rx = cx + cw + gutter;
                (
                    Pose::rect(lx, slab_y, lw, slab_h),
                    Pose::rect(cx, slab_y, cw, slab_h),
                    Pose::rect(rx, slab_y, rw, slab_h),
                )
            }
            TriptychCols::Two => {
                let inner_w = (total_w - gutter).max(240.0);
                let lw = (inner_w * 0.34).round();
                let cw = (inner_w - lw).max(160.0);
                let lx = start_x;
                let cx = lx + lw + gutter;
                (
                    Pose::rect(lx, slab_y, lw, slab_h),
                    Pose::rect(cx, slab_y, cw, slab_h),
                    Pose::rect(cx + cw + gutter, slab_y, 0.0, 0.0),
                )
            }
            TriptychCols::One => (
                Pose::rect(start_x, slab_y, 0.0, 0.0),
                Pose::rect(start_x, slab_y, total_w, slab_h),
                Pose::rect(start_x, slab_y, 0.0, 0.0),
            ),
        };

        // ── SpatialPage: top-docked viewfinder + centered 780px glass page slab ──
        // Keep the Rest pill's width so Rest <-> SpatialPage is a pure vertical
        // glide without per-frame SearchEntry width re-layout.
        let page_vf_w = rest_w;
        let page_vf_x = ((w - page_vf_w) * 0.5).round();
        let page_vf_y = (h * 0.05).clamp(18.0, 64.0).round();
        let viewfinder_page = Pose::rect(page_vf_x, page_vf_y, page_vf_w.round(), VIEWFINDER_H);

        let page_w = (w * 0.72).clamp(440.0, 780.0).min(max_w).round();
        let page_x = ((w - page_w) * 0.5).round();
        let page_y = (page_vf_y + VIEWFINDER_H + gutter).round();
        let page_h = (h - page_y - bottom_pad).clamp(180.0, 620.0).round();
        let page_slab = Pose::rect(page_x, page_y, page_w, page_h);

        // ── CinemaScope: top: 18px viewfinder + Workspace Rail + 94vw 16:9 deck ──
        let cinema_top_y = 18.0;
        let cinema_total_w = (w * 0.94).min(1680.0).min(max_w).floor();
        let cinema_start_x = ((w - cinema_total_w) * 0.5).round();
        let (viewfinder_cinema, workspace_rail, deck_top_y) = if cinema_total_w >= 720.0 {
            let vf_w = (cinema_total_w * 0.40).clamp(320.0, 480.0).round();
            let rail_w = (cinema_total_w - vf_w - gutter).max(200.0).floor();
            let vf = Pose::rect(cinema_start_x, cinema_top_y, vf_w, VIEWFINDER_H);
            let rail = Pose::rect(
                cinema_start_x + vf_w + gutter,
                cinema_top_y,
                rail_w,
                VIEWFINDER_H,
            );
            (vf, rail, cinema_top_y + VIEWFINDER_H + gutter * 1.5)
        } else {
            let vf = Pose::rect(cinema_start_x, cinema_top_y, cinema_total_w, VIEWFINDER_H);
            let rail_h = 44.0;
            let rail_y = cinema_top_y + VIEWFINDER_H + gutter;
            let rail = Pose::rect(cinema_start_x, rail_y, cinema_total_w, rail_h);
            (vf, rail, rail_y + rail_h + gutter)
        };

        let deck_gutter = f64::from(swaypplet_tokens::space(5)); // 16 px panoramic air gap
        let deck_avail_h = (h - deck_top_y - bottom_pad).max(160.0);
        // Card padding (space-3 * 2 = 16 px) + footer (~56 px) = 72 px vertical chrome,
        // 16 px horizontal padding.
        let card_pad_x = f64::from(swaypplet_tokens::space(3)) * 2.0;
        let card_chrome_h = 74.0;
        let cinema_wide = w >= 860.0;

        // 3-card panoramic deck: center (1.0x) + two flanks (0.88x) inside 94vw.
        let max_slot_w = ((cinema_total_w - deck_gutter * 2.0) / (1.0 + 2.0 * CINEMA_FLANK_SCALE))
            .floor()
            .clamp(240.0, 620.0);
        let max_slot_h = deck_avail_h.min(480.0);
        let (slot_w, slot_h, cinema_pic_size) =
            fit_cinema_card(max_slot_w, max_slot_h, card_pad_x, card_chrome_h);

        let slot_y = (deck_top_y + ((deck_avail_h - slot_h) * 0.5).max(0.0)).round();
        let center_x = ((w - slot_w) * 0.5).round();
        let flank_vis_w = slot_w * CINEMA_FLANK_SCALE;
        // Centered scale shrinks each side by `(slot_w - flank_vis_w) / 2`.
        // Compute unscaled `pose.x` so the scaled visual rects sit exactly
        // `deck_gutter` apart from the center card with zero overlap.
        let scale_inset = (slot_w - flank_vis_w) * 0.5;
        let left_vis_x = (center_x - deck_gutter - flank_vis_w).floor();
        let right_vis_x = (center_x + slot_w + deck_gutter).ceil();
        let left_x = (left_vis_x - scale_inset).floor();
        let right_x = (right_vis_x - scale_inset).ceil();

        let cinema_slots = [
            Pose::rect(left_x, slot_y, slot_w, slot_h).with_scale(CINEMA_FLANK_SCALE),
            Pose::rect(center_x, slot_y, slot_w, slot_h),
            Pose::rect(right_x, slot_y, slot_w, slot_h).with_scale(CINEMA_FLANK_SCALE),
        ];

        // Solo panoramic card: generous 16:9 focal stage when 1 window matches
        // or on narrow screens.
        let solo_max_w = (cinema_total_w * 0.72)
            .clamp(280.0, 880.0)
            .min(cinema_total_w);
        let solo_max_h = deck_avail_h.min(560.0);
        let (solo_w, solo_h, cinema_solo_pic_size) =
            fit_cinema_card(solo_max_w, solo_max_h, card_pad_x, card_chrome_h);
        let solo_x = ((w - solo_w) * 0.5).round();
        let solo_y = (deck_top_y + ((deck_avail_h - solo_h) * 0.5).max(0.0)).round();
        let cinema_solo = Pose::rect(solo_x, solo_y, solo_w, solo_h);

        // ── DaVinci Grading Rail: bottom 16 px above the bar, min(1320, 94vw) × 96 px ──
        // Keeping `#viewfinder` centered directly above the rail at `rest_w`
        // keeps ≥85% of the live desktop crystal clear, avoids overlapping the
        // bottom bar's glass, avoids horizontal SearchEntry re-layout, and
        // guarantees zero mid-spring overlap from every prior phase.
        let bar_inset = f64::from(swaypplet_tokens::BAR_HEIGHT) + 4.0;
        let rail_w = (w * 0.94).min(1320.0).min(max_w).floor();
        let rail_x = ((w - rail_w) * 0.5).round();
        let rail_y = (h - bar_inset - GRADING_BOTTOM_MARGIN - GRADING_RAIL_H)
            .max(VIEWFINDER_H + gutter + 16.0)
            .round();
        let grading_rail = Pose::rect(rail_x, rail_y, rail_w, GRADING_RAIL_H);
        let grading_vf_w = rest_w.min(rail_w);
        let grading_vf_x = ((w - grading_vf_w) * 0.5).round();
        let grading_vf_y = (rail_y - gutter - VIEWFINDER_H).max(16.0).round();
        let viewfinder_grading = Pose::rect(
            grading_vf_x,
            grading_vf_y,
            grading_vf_w.round(),
            VIEWFINDER_H,
        );
        let grading_max_pods = if rail_w >= 960.0 { 4 } else { 3 };

        // ── Braun Calculator Monolith: centered y ≈ 36vh viewfinder + 460×260 slab ──
        let mono_gap = f64::from(swaypplet_tokens::space(3)); // 8 px (--space-3)
        let mono_w = MONOLITH_W.min(max_w).round();
        let mono_x = ((w - mono_w) * 0.5).round();
        let mono_avail_h = (h - bar_inset - 32.0 - VIEWFINDER_H - mono_gap).max(160.0);
        let mono_h = MONOLITH_H.min(mono_avail_h).round();
        let mono_max_vf_y = (h - bar_inset - 16.0 - VIEWFINDER_H - mono_gap - mono_h).max(16.0);
        let mono_vf_y = (h * 0.36).clamp(16.0, mono_max_vf_y).round();
        let viewfinder_monolith = Pose::rect(mono_x, mono_vf_y, mono_w, VIEWFINDER_H);
        let monolith_slab = Pose::rect(
            mono_x,
            (mono_vf_y + VIEWFINDER_H + mono_gap).round(),
            mono_w,
            mono_h,
        );

        // ── Flush-top QuakeCurtain: top 0, 100vw, <= 40vh, [0, 0, R, R] radii ──
        let quake_h = (h * QUAKE_MAX_VH)
            .clamp(180.0, 440.0)
            .min((h * QUAKE_MAX_VH).floor().max(160.0))
            .round();
        let quake_curtain = Pose::rect(0.0, 0.0, w.round(), quake_h);
        let viewfinder_quake = Pose::rect(0.0, 0.0, w.round(), VIEWFINDER_H);
        let quake_rail_w = (w * 0.28).clamp(180.0, 420.0).round() as i32;

        Self {
            stage_w: w,
            stage_h: h,
            cols,
            viewfinder_rest,
            viewfinder_triptych,
            viewfinder_page,
            viewfinder_cinema,
            viewfinder_grading,
            viewfinder_monolith,
            viewfinder_quake,
            workspace_rail,
            triptych_left,
            triptych_center,
            triptych_right,
            page_slab,
            grading_rail,
            monolith_slab,
            quake_curtain,
            quake_rail_w,
            grading_max_pods,
            cinema_wide,
            cinema_slots,
            cinema_solo,
            cinema_pic_size,
            cinema_solo_pic_size,
        }
    }

    /// Starting pose for the centered Monolith slab entering from below its
    /// target so it never overlaps `#viewfinder` during the spring glide.
    pub fn enter_monolith(&self, from_vf_y: f64) -> Pose {
        let gap = f64::from(swaypplet_tokens::space(3));
        let min_y = (from_vf_y + VIEWFINDER_H + gap)
            .max(self.monolith_slab.y + 18.0)
            .round();
        Pose::rect(
            self.monolith_slab.x,
            min_y,
            self.monolith_slab.width,
            self.monolith_slab.height,
        )
    }

    /// Starting pose for the DaVinci Grading Rail entering from below its
    /// settled bottom-16 px dock so it rises cleanly without ever overlapping
    /// `#viewfinder`.
    pub fn enter_grading_rail(&self) -> Pose {
        Pose::rect(
            self.grading_rail.x,
            (self.grading_rail.y + 28.0).round(),
            self.grading_rail.width,
            self.grading_rail.height,
        )
    }

    /// Starting pose for slabs entering from `Rest` so they glide upward in
    /// lockstep beneath `#viewfinder` with zero mid-spring overlap.
    ///
    /// Keeps `scale = 1.0` so GTK4's glyph atlas and `ScrollFade` offscreen
    /// render targets stay cached across every frame of the glide.
    pub fn enter_from_below(&self, target: Pose, from_vf_y: f64) -> Pose {
        let gutter = f64::from(swaypplet_tokens::space(4));
        let min_y = (from_vf_y + VIEWFINDER_H + gutter).max(target.y);
        Pose::rect(target.x, min_y, target.width, target.height).with_scale(target.scale)
    }
}

/// Size a 16:9 CinemaScope card within `(max_w, max_h)` so its live picture
/// stays exact 16:9 without overflowing either dimension.
fn fit_cinema_card(max_w: f64, max_h: f64, pad_x: f64, chrome_h: f64) -> (f64, f64, (i32, i32)) {
    let max_pic_w = (max_w - pad_x).max(160.0);
    let max_pic_h = (max_h - chrome_h).max(90.0);
    let (pic_w, pic_h) = if max_pic_w * 9.0 / 16.0 <= max_pic_h {
        (max_pic_w, max_pic_w * 9.0 / 16.0)
    } else {
        (max_pic_h * 16.0 / 9.0, max_pic_h)
    };
    let pic_w = pic_w.floor().max(160.0);
    let pic_h = pic_h.floor().max(90.0);
    let card_w = (pic_w + pad_x).round().min(max_w);
    let card_h = (pic_h + chrome_h).round().min(max_h);
    (card_w, card_h, (pic_w as i32, pic_h as i32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use swaypplet_ui::ui::spatial::check_non_overlapping;

    #[test]
    fn tier1_explicit_prefixes_commit_at_0ms() {
        let mut m = PhaseMachine::new();
        assert_eq!(m.phase(), Phase::Rest);

        assert_eq!(
            m.on_query("=2*21", QuerySignals::default()),
            LatchAction::Commit(Phase::Monolith)
        );
        assert_eq!(m.phase(), Phase::Monolith);
        assert_eq!(m.pending(), None);

        assert_eq!(
            m.on_query(">git status", QuerySignals::default()),
            LatchAction::Commit(Phase::QuakeCurtain)
        );
        assert_eq!(m.phase(), Phase::QuakeCurtain);

        assert_eq!(
            m.on_query(
                ":wifi",
                QuerySignals {
                    routes_page: true,
                    ..Default::default()
                }
            ),
            LatchAction::Commit(Phase::SpatialPage)
        );
        assert_eq!(m.phase(), Phase::SpatialPage);

        for q in ["!clip", "@arrow", "/readme"] {
            assert_eq!(
                m.on_query(q, QuerySignals::default()),
                LatchAction::Commit(Phase::LightTable),
                "prefix query {q}"
            );
            assert_eq!(m.phase(), Phase::LightTable);
            assert_eq!(
                m.on_query("", QuerySignals::default()),
                LatchAction::Commit(Phase::Rest)
            );
        }
    }

    #[test]
    fn tier2_natural_dwell_and_sticky_reverse_hysteresis() {
        let mut m = PhaseMachine::new();

        // Typing "b", "bl", "blu" stays in Triptych with no pending latch.
        assert_eq!(
            m.on_query("b", QuerySignals::default()),
            LatchAction::Commit(Phase::Triptych)
        );
        assert_eq!(
            m.on_query("bl", QuerySignals::default()),
            LatchAction::Stay(Phase::Triptych)
        );

        // Typing "blur" (clear setting match) stays in Triptych and arms 160 ms dwell.
        assert_eq!(
            m.on_query(
                "blur",
                QuerySignals {
                    clear_setting: true,
                    any_setting: true,
                    ..Default::default()
                }
            ),
            LatchAction::ArmDwell {
                current: Phase::Triptych,
                pending: Phase::GradingRail,
            }
        );
        assert_eq!(m.phase(), Phase::Triptych);

        // Dwell fires -> latches into GradingRail.
        assert_eq!(m.commit_pending(), Some(Phase::GradingRail));
        assert_eq!(m.phase(), Phase::GradingRail);

        // Sticky reverse-hysteresis: backspacing 1-2 chars ("blu", "bl") must
        // NOT yank the viewfinder back to Triptych!
        assert_eq!(
            m.on_query(
                "blu",
                QuerySignals {
                    any_setting: true,
                    ..Default::default()
                }
            ),
            LatchAction::Stay(Phase::GradingRail)
        );
        assert_eq!(
            m.on_query("bl", QuerySignals::default()),
            LatchAction::Stay(Phase::GradingRail)
        );

        // Decisive flip to an unrelated app query releases back to Triptych.
        assert_eq!(
            m.on_query(
                "firefox",
                QuerySignals {
                    has_app_match: true,
                    ..Default::default()
                }
            ),
            LatchAction::Commit(Phase::Triptych)
        );
        assert_eq!(m.phase(), Phase::Triptych);

        // Clearing query returns immediately to Rest.
        assert_eq!(
            m.on_query("", QuerySignals::default()),
            LatchAction::Commit(Phase::Rest)
        );
        assert_eq!(m.phase(), Phase::Rest);
    }

    #[test]
    fn natural_arithmetic_arms_monolith_and_survives_backspace() {
        let mut m = PhaseMachine::new();
        assert_eq!(
            m.on_query(
                "2*21",
                QuerySignals {
                    natural_calc: true,
                    calc_like: true,
                    ..Default::default()
                }
            ),
            LatchAction::ArmDwell {
                current: Phase::Triptych,
                pending: Phase::Monolith,
            }
        );
        assert_eq!(m.commit_pending(), Some(Phase::Monolith));

        // Backspace "2*21" -> "2*": still sticky in Monolith.
        assert_eq!(
            m.on_query(
                "2*",
                QuerySignals {
                    calc_like: true,
                    ..Default::default()
                }
            ),
            LatchAction::Stay(Phase::Monolith)
        );

        // Clear -> Rest.
        assert_eq!(
            m.on_query("   ", QuerySignals::default()),
            LatchAction::Commit(Phase::Rest)
        );
    }

    #[test]
    fn veil_hierarchy_orders_stages_smoothly_in_both_modes() {
        use swaypplet_tokens::Mode;

        // Atmospheric veil hierarchy in both modes:
        // Rest/GradingRail/Quake (0) < Monolith/SpatialPage < Triptych/LightTable < CinemaScope.
        for mode in Mode::ALL {
            assert_eq!(Phase::Rest.veil_alpha(mode), 0.0);
            assert_eq!(Phase::GradingRail.veil_alpha(mode), 0.0);
            assert_eq!(Phase::QuakeCurtain.veil_alpha(mode), 0.0);
            let single = Phase::Monolith.veil_alpha(mode);
            let broad = Phase::Triptych.veil_alpha(mode);
            let cinema = Phase::CinemaScope.veil_alpha(mode);
            assert_eq!(Phase::SpatialPage.veil_alpha(mode), single);
            assert_eq!(Phase::LightTable.veil_alpha(mode), broad);
            assert!(0.0 < single && single < broad && broad < cinema && cinema < 0.5);
        }
        // Light mode uses a lighter touch than dark mode across every veiled tier.
        for phase in [Phase::Monolith, Phase::Triptych, Phase::CinemaScope] {
            assert!(phase.veil_alpha(Mode::Light) < phase.veil_alpha(Mode::Dark));
        }
    }

    #[test]
    fn stage_geometry_never_overlaps_across_resolutions() {
        for (w, h) in [
            (2560.0, 1440.0),
            (1920.0, 1080.0),
            (1440.0, 900.0),
            (1200.0, 800.0),
            (1200.0, 480.0),
            (900.0, 700.0),
            (640.0, 480.0),
        ] {
            let g = StageGeometry::compute(w, h);
            let mut visible = vec![g.viewfinder_triptych, g.triptych_center];
            if g.cols != TriptychCols::One {
                visible.push(g.triptych_left);
            }
            if g.cols == TriptychCols::Three {
                visible.push(g.triptych_right);
            }
            assert_eq!(
                check_non_overlapping(&visible),
                Ok(()),
                "triptych overlap at {w}x{h}: {visible:?}"
            );

            // Check entering poses from Rest never overlap viewfinder_rest.
            let mut entering = vec![
                g.viewfinder_rest,
                g.enter_from_below(g.triptych_center, g.viewfinder_rest.y),
            ];
            if g.cols != TriptychCols::One {
                entering.push(g.enter_from_below(g.triptych_left, g.viewfinder_rest.y));
            }
            if g.cols == TriptychCols::Three {
                entering.push(g.enter_from_below(g.triptych_right, g.viewfinder_rest.y));
            }
            assert_eq!(
                check_non_overlapping(&entering),
                Ok(()),
                "entering overlap at {w}x{h}: {entering:?}"
            );

            // SpatialPage viewfinder + page slab never overlap.
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_page, g.page_slab]),
                Ok(()),
                "page overlap at {w}x{h}"
            );

            // CinemaScope viewfinder + Workspace Rail + solo card never overlap.
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_cinema, g.workspace_rail, g.cinema_solo]),
                Ok(()),
                "cinemascope solo overlap at {w}x{h}"
            );

            // CinemaScope viewfinder + Workspace Rail + all 3 panoramic cards never overlap.
            if g.cinema_wide {
                let cinema_all = [
                    g.viewfinder_cinema,
                    g.workspace_rail,
                    g.cinema_slots[0],
                    g.cinema_slots[1],
                    g.cinema_slots[2],
                ];
                assert_eq!(
                    check_non_overlapping(&cinema_all),
                    Ok(()),
                    "cinemascope 3-card overlap at {w}x{h}: {cinema_all:?}"
                );
            }

            // DaVinci Grading Rail + viewfinder never overlap (settled or entering).
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_grading, g.grading_rail]),
                Ok(()),
                "grading rail settled overlap at {w}x{h}"
            );
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_grading, g.enter_grading_rail()]),
                Ok(()),
                "grading rail entry overlap at {w}x{h}"
            );
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_triptych, g.enter_grading_rail()]),
                Ok(()),
                "grading rail entry vs triptych vf overlap at {w}x{h}"
            );
            if w >= 1280.0 && h >= 800.0 {
                let covered = g.grading_rail.width * g.grading_rail.height
                    + g.viewfinder_grading.width * g.viewfinder_grading.height;
                let clear_ratio = 1.0 - covered / (w * h);
                assert!(
                    clear_ratio >= 0.85,
                    "grading rail must leave >= 85% desktop clear at {w}x{h}, got {:.1}%",
                    clear_ratio * 100.0
                );
            }

            // Braun Calculator Monolith + viewfinder never overlap (settled or entering).
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_monolith, g.monolith_slab]),
                Ok(()),
                "monolith settled overlap at {w}x{h}"
            );
            assert_eq!(
                check_non_overlapping(&[g.viewfinder_rest, g.enter_monolith(g.viewfinder_rest.y)]),
                Ok(()),
                "monolith entry from Rest overlap at {w}x{h}"
            );
            assert_eq!(
                check_non_overlapping(&[
                    g.viewfinder_triptych,
                    g.enter_monolith(g.viewfinder_triptych.y),
                ]),
                Ok(()),
                "monolith entry from Triptych overlap at {w}x{h}"
            );
            if w >= 600.0 && h >= 600.0 {
                assert_eq!(g.monolith_slab.width, MONOLITH_W);
                assert_eq!(g.monolith_slab.height, MONOLITH_H);
            }

            // Flush-top QuakeCurtain: top 0, 100vw, <= 40vh.
            assert_eq!(g.quake_curtain.x, 0.0);
            assert_eq!(g.quake_curtain.y, 0.0);
            assert_eq!(g.quake_curtain.width, w);
            assert!(
                g.quake_curtain.height <= h * QUAKE_MAX_VH + 1.0,
                "quake curtain height {} exceeds 40vh at {w}x{h}",
                g.quake_curtain.height
            );
            assert_eq!(g.viewfinder_quake.x, 0.0);
            assert_eq!(g.viewfinder_quake.y, 0.0);
            assert_eq!(g.viewfinder_quake.width, w);
        }
        assert_eq!(
            Phase::GradingRail.veil_alpha(swaypplet_tokens::Mode::Dark),
            0.0,
            "GradingRail must keep desktop 100% clear and true-color"
        );
        assert_eq!(
            Phase::QuakeCurtain.veil_alpha(swaypplet_tokens::Mode::Dark),
            0.0,
            "QuakeCurtain must keep desktop below clear"
        );
    }

    #[test]
    fn cinemascope_stays_latched_during_filter_typing_and_exits_on_clear_or_prefix() {
        let mut m = PhaseMachine::new();
        m.force(Phase::CinemaScope);
        assert_eq!(
            m.on_query("fire youtube", QuerySignals::default()),
            LatchAction::Stay(Phase::CinemaScope)
        );
        assert_eq!(
            m.on_query(
                ":wifi",
                QuerySignals {
                    routes_page: true,
                    ..Default::default()
                }
            ),
            LatchAction::Commit(Phase::SpatialPage)
        );
        m.force(Phase::CinemaScope);
        assert_eq!(
            m.on_query("", QuerySignals::default()),
            LatchAction::Commit(Phase::Rest)
        );
    }

    #[test]
    fn app_match_outranks_clear_setting() {
        let mut m = PhaseMachine::new();
        let both = QuerySignals {
            clear_setting: true,
            any_setting: true,
            has_app_match: true,
            ..Default::default()
        };
        // "fyr" names both an app and a setting: no GradingRail dwell.
        assert_eq!(
            m.on_query("fyr", both),
            LatchAction::Commit(Phase::Triptych)
        );
        assert_eq!(m.commit_pending(), None);

        // Latched on the setting alone, then the app rows arrive: release.
        let mut m = PhaseMachine::new();
        let setting_only = QuerySignals {
            clear_setting: true,
            any_setting: true,
            ..Default::default()
        };
        m.on_query("fyr", setting_only);
        assert_eq!(m.commit_pending(), Some(Phase::GradingRail));
        assert_eq!(
            m.on_query("fyr", both),
            LatchAction::Commit(Phase::Triptych)
        );
    }

    #[test]
    fn responsive_triptych_breakpoints() {
        assert_eq!(
            StageGeometry::compute(1440.0, 900.0).cols,
            TriptychCols::Three
        );
        assert_eq!(
            StageGeometry::compute(960.0, 720.0).cols,
            TriptychCols::Three
        );
        assert_eq!(StageGeometry::compute(959.0, 720.0).cols, TriptychCols::Two);
        assert_eq!(StageGeometry::compute(700.0, 720.0).cols, TriptychCols::Two);
        assert_eq!(StageGeometry::compute(699.0, 720.0).cols, TriptychCols::One);
    }

    #[test]
    fn rest_viewfinder_is_concentric_hero_capsule() {
        // Exact 2 × --radius-card (66 px) so #viewfinder is a true capsule
        // concentric with the 40 px (--row-height) cog at --space-4 (12 px) +
        // 1 px border across every phase.
        assert_eq!(
            VIEWFINDER_H,
            f64::from(swaypplet_tokens::radius("card")) * 2.0
        );

        let g = StageGeometry::compute(1440.0, 900.0);
        assert_eq!(g.viewfinder_rest.height, VIEWFINDER_H);
        assert!(g.viewfinder_rest.width >= 640.0);
        // Same width & height across Rest, Triptych, and SpatialPage so
        // vertical glides avoid per-frame SearchEntry re-layout.
        assert_eq!(g.viewfinder_triptych.width, g.viewfinder_rest.width);
        assert_eq!(g.viewfinder_triptych.height, g.viewfinder_rest.height);
        assert_eq!(g.viewfinder_page.width, g.viewfinder_rest.width);
        assert_eq!(g.viewfinder_page.height, g.viewfinder_rest.height);
    }
}
