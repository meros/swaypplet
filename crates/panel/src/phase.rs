//! Aperture Phase V3 state machine (`PhaseController`) and its Two-Tier Anchor
//! Latch.
//!
//! Two-Tier Anchor Latch:
//! 1. **Tier 1 — Explicit Prefixes (`=`, `>`, `:`):** Commit at `0 ms` because
//!    the user consciously invoked a mode.
//! 2. **Tier 2 — Natural-Language Queries (`blur`, `dark`, `night light`, `2*21`):**
//!    Keep typing echo at `0 ms` inside `Search` (`9vh`); migrate into
//!    `GradingRail` (visual controls only) or `Monolith` only when top-intent
//!    confidence is unambiguous AND [`NATURAL_DWELL_MS`] (`160 ms`) has elapsed
//!    since the last keystroke (or immediately on `Down`/`Tab` via
//!    [`PhaseController::commit_pending`]).
//! 3. **Sticky Reverse-Hysteresis:** Once latched into `GradingRail` or
//!    `Monolith`, backspacing 1–2 characters never yanks the viewfinder back up
//!    to `9vh` until the query is cleared to empty or flips decisively to a
//!    non-matching domain.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// Natural-language dwell duration before migrating off `Search` (`9vh`)
/// into a task-specific phase (`GradingRail` or `Monolith`).
pub const NATURAL_DWELL_MS: u64 = 160;

/// How many backspaced characters remain sticky inside a Tier-2 latched phase
/// before releasing back to `Search` if domain confidence has faded.
const STICKY_BACKSPACE_CHARS: usize = 2;

/// The polymorphic Aperture Phase V3 stages plus `Rest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Rest,
    Search,
    CinemaScope,
    GradingRail,
    Monolith,
    QuakeCurtain,
    SpatialPage,
}

impl Phase {
    /// Atmospheric backdrop veil opacity (`StageVeil`) behind Helm's Liquid
    /// Glass slabs for `mode`.
    ///
    /// Separates foreground glass planes cleanly without shifting or zooming
    /// desktop geometry:
    /// - Live-desktop-clear stages (`GradingRail`, `QuakeCurtain`): `0.0`
    ///   (unmapped, zero overhead, 100% true-color desktop).
    /// - Compact single-slab stages (`Monolith`, `SpatialPage`): whisper-light
    ///   veil (`0.10` dark / `0.05` light).
    /// - Idle pill and single-slab inline search (`Rest`, `Search`): calm
    ///   separation (`0.16` dark / `0.09` light). The veil, not a ring around
    ///   the pill, gives the empty pill its focus, and typing the first
    ///   character changes nothing behind it.
    /// - Panoramic window overview (`CinemaScope`, entered explicitly via `Tab`):
    ///   deeper theatrical veil framing the live 16:9 window cards while
    ///   keeping the desktop at `1 1 0 0` so 1:1 Spatial Zoom lands pixel-exact.
    pub const fn veil_alpha(self, mode: posture_tokens::Mode) -> f64 {
        match (self, mode) {
            (Phase::GradingRail | Phase::QuakeCurtain, _) => 0.0,
            (Phase::Monolith | Phase::SpatialPage, posture_tokens::Mode::Dark) => 0.10,
            (Phase::Monolith | Phase::SpatialPage, posture_tokens::Mode::Light) => 0.05,
            (Phase::Rest | Phase::Search, posture_tokens::Mode::Dark) => 0.16,
            (Phase::Rest | Phase::Search, posture_tokens::Mode::Light) => 0.09,
            (Phase::CinemaScope, posture_tokens::Mode::Dark) => 0.38,
            (Phase::CinemaScope, posture_tokens::Mode::Light) => 0.22,
        }
    }

    /// Leading morphing aperture glyph for `#viewfinder`.
    pub const fn glyph(self) -> &'static str {
        match self {
            Phase::Rest | Phase::Search => "󰍉",
            Phase::CinemaScope => "󰖯",
            Phase::GradingRail => "󰒓",
            Phase::Monolith => "󰃬",
            Phase::QuakeCurtain => posture_ui::ui::icons::TERMINAL,
            Phase::SpatialPage => "󰀻",
        }
    }

    /// Compact mode chip label shown inside `#viewfinder`, if any.
    pub const fn chip(self) -> Option<&'static str> {
        match self {
            Phase::Rest | Phase::Search => None,
            Phase::CinemaScope => Some("Windows"),
            Phase::GradingRail => Some("Settings"),
            Phase::Monolith => Some("Calc"),
            Phase::QuakeCurtain => Some("Run"),
            Phase::SpatialPage => None,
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
            Phase::SpatialPage | Phase::QuakeCurtain | Phase::CinemaScope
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
        // itself calls `force(Phase::Search)` if the user replaces the query
        // completely).
        if self.phase == Phase::CinemaScope {
            self.pending = None;
            return LatchAction::Stay(Phase::CinemaScope);
        }

        // Determine unambiguous Tier-2 candidate intent.
        let candidate = if signals.natural_calc {
            Some(Phase::Monolith)
        } else if signals.clear_setting && !signals.has_app_match {
            // An app or window match outranks a setting: stay in Search so the
            // ranked list keeps focus.
            Some(Phase::GradingRail)
        } else {
            None
        };

        // Sticky reverse-hysteresis: if we are already latched in a Tier-2
        // phase (`GradingRail` or `Monolith`), resist yanking the viewfinder
        // back to `Search` on 1–2 backspaced characters unless the query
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
            // Decisive flip away from latched domain: release to Search (or
            // arm a new dwell if the other Tier-2 intent is clear).
            self.latched_query = None;
            self.phase = Phase::Search;
            if let Some(next) = candidate {
                self.pending = Some((next, trimmed.to_string()));
                return LatchAction::ArmDwell {
                    current: Phase::Search,
                    pending: next,
                };
            }
            self.pending = None;
            return LatchAction::Commit(Phase::Search);
        }

        // Coming from Rest or an explicit prefix phase -> move immediately to
        // Search at 0 ms so typing echo happens immediately inside the anchor.
        let prev = self.phase;
        self.explicit = false;
        self.latched_query = None;
        self.phase = Phase::Search;

        if let Some(next) = candidate {
            self.pending = Some((next, trimmed.to_string()));
            return LatchAction::ArmDwell {
                current: Phase::Search,
                pending: next,
            };
        }

        self.pending = None;
        if prev != Phase::Search {
            LatchAction::Commit(Phase::Search)
        } else {
            LatchAction::Stay(Phase::Search)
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
/// cancellable dwell timer (`posture_base_core::spawn::Timeout`).
#[derive(Clone)]
pub struct PhaseController {
    machine: Rc<RefCell<PhaseMachine>>,
    dwell: Rc<posture_base_core::spawn::Timeout>,
    on_phase: Rc<RefCell<Option<OnPhase>>>,
}

impl PhaseController {
    pub fn new() -> Self {
        Self {
            machine: Rc::new(RefCell::new(PhaseMachine::new())),
            dwell: Rc::new(posture_base_core::spawn::Timeout::new()),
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

#[cfg(test)]
mod tests {
    use super::*;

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

        // Former LightTable prefixes (!, @, /) now stay in unified Search.
        for q in ["!clip", "@arrow", "/readme"] {
            assert_eq!(
                m.on_query(q, QuerySignals::default()),
                LatchAction::Commit(Phase::Search),
                "query {q} stays in Search"
            );
            assert_eq!(m.phase(), Phase::Search);
            assert_eq!(
                m.on_query("", QuerySignals::default()),
                LatchAction::Commit(Phase::Rest)
            );
        }
    }

    #[test]
    fn tier2_natural_dwell_and_sticky_reverse_hysteresis() {
        let mut m = PhaseMachine::new();

        // Typing "b", "bl", "blu" stays in Search with no pending latch.
        assert_eq!(
            m.on_query("b", QuerySignals::default()),
            LatchAction::Commit(Phase::Search)
        );
        assert_eq!(
            m.on_query("bl", QuerySignals::default()),
            LatchAction::Stay(Phase::Search)
        );

        // Typing "blur" (clear visual setting match) stays in Search and arms 160 ms dwell.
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
                current: Phase::Search,
                pending: Phase::GradingRail,
            }
        );
        assert_eq!(m.phase(), Phase::Search);

        // Dwell fires -> latches into GradingRail.
        assert_eq!(m.commit_pending(), Some(Phase::GradingRail));
        assert_eq!(m.phase(), Phase::GradingRail);

        // Sticky reverse-hysteresis: backspacing 1-2 chars ("blu", "bl") must
        // NOT yank the viewfinder back to Search!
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

        // Decisive flip to an unrelated app query releases back to Search.
        assert_eq!(
            m.on_query(
                "firefox",
                QuerySignals {
                    has_app_match: true,
                    ..Default::default()
                }
            ),
            LatchAction::Commit(Phase::Search)
        );
        assert_eq!(m.phase(), Phase::Search);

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
                current: Phase::Search,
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
        use posture_tokens::Mode;

        // Atmospheric veil hierarchy in both modes:
        // GradingRail/Quake (0) < Monolith/SpatialPage < Rest = Search < CinemaScope.
        for mode in Mode::ALL {
            assert_eq!(Phase::Rest.veil_alpha(mode), Phase::Search.veil_alpha(mode));
            assert_eq!(Phase::GradingRail.veil_alpha(mode), 0.0);
            assert_eq!(Phase::QuakeCurtain.veil_alpha(mode), 0.0);
            let compact = Phase::Monolith.veil_alpha(mode);
            let search = Phase::Search.veil_alpha(mode);
            let cinema = Phase::CinemaScope.veil_alpha(mode);
            assert_eq!(Phase::SpatialPage.veil_alpha(mode), compact);
            assert!(0.0 < compact && compact < search && search < cinema && cinema < 0.5);
        }
        // Light mode uses a lighter touch than dark mode across every veiled tier.
        for phase in [
            Phase::Rest,
            Phase::Monolith,
            Phase::Search,
            Phase::CinemaScope,
        ] {
            assert!(phase.veil_alpha(Mode::Light) < phase.veil_alpha(Mode::Dark));
        }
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
        assert_eq!(m.on_query("fyr", both), LatchAction::Commit(Phase::Search));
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
        assert_eq!(m.on_query("fyr", both), LatchAction::Commit(Phase::Search));
    }
}
