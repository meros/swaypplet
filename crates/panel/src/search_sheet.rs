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
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;

use swaypplet_jump::jump::card::{Live, LivePicture};
use swaypplet_jump::jump::feed::{self, Feed};
use swaypplet_jump::jump::live::Want;
use swaypplet_launcher::elephant::SearchResult;
use swaypplet_launcher::{LauncherView, SearchSnapshot, WINDOW_PROVIDER, sources};
use swaypplet_model::store;
use swaypplet_settings::Open;
use swaypplet_settings_kit::search::{self, Choice, ControlKind, ControlTarget, InlineControl};
use swaypplet_ui::anim;
use swaypplet_ui::ui::{self, MedallionTone, SearchPillTone, SearchSheetCard, Text, Tone};

use crate::OnSettings;
use crate::grading::{self, PreviewGuard};
use crate::phase::StageGeometry;

/// Minimum pointer travel (px) after a list rebuild before hover may steal
/// keyboard selection (R1-15).
pub const POINTER_SLOP: f64 = 2.0;

/// Live thumbnail dimensions for `WINDOW_PROVIDER` rows (`100×56`, exact 16:9).
const WINDOW_THUMB_W: i32 = 100;
const WINDOW_THUMB_H: i32 = 56;

/// Longest a keystroke's local pass waits for elephant's answer before it is
/// drawn anyway. Each keystroke draws twice: the local rows at once, then
/// elephant's ranked list ~40 ms+ later, usually with other rows in another
/// order and another height. Drawing both made the list jump on every key;
/// holding the first lets the second replace the old list in one step. The
/// wait does not restart per key, so fast typing still updates the list
/// every `LOCAL_HOLD_MS` from the newest local pass.
const LOCAL_HOLD_MS: u64 = 140;

/// Scroll margin so the selected row never sits flush against the edge fade.
const SCROLL_MARGIN: f64 = ui::SCROLL_FADE as f64;

/// Duration chips shown in the Docked Context Tray for `No Sleep` / `No Lock`.
pub const INHIBITOR_DURATIONS: [(&str, Option<u32>); 5] = [
    ("30 min", Some(30)),
    ("1 hour", Some(60)),
    ("2 hours", Some(120)),
    ("4 hours", Some(240)),
    ("Until off", None),
];

/// Inline `Night warmth` slider descriptor shown in the Docked Context Tray
/// when the `Night Light` quick switch is highlighted.
const NIGHT_WARMTH_CONTROL: InlineControl =
    InlineControl::slider("night_light.night_k", 1700.0, 6500.0, 100.0, 0, " K")
        .with_label("Night warmth");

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

/// Whether `choices` fits cleanly as an on-row compact segmented pill strip
/// (`<= 3` short choices, e.g. `Short | Normal | Long`, `Full | Half | Off`).
pub fn is_compact_segmented(choices: &[Choice]) -> bool {
    !choices.is_empty()
        && choices.len() <= 3
        && choices.iter().all(|c| c.label.chars().count() <= 10)
}

/// `(x, y)` in `list`'s coordinates, in `viewport`'s (which does not scroll).
fn viewport_point(list: &gtk4::Box, viewport: &gtk4::ScrolledWindow, x: f64, y: f64) -> (f64, f64) {
    list.compute_point(viewport, &gtk4::graphene::Point::new(x as f32, y as f32))
        .map_or((x, y), |p| (f64::from(p.x()), f64::from(p.y())))
}

/// Pointer slop helper shared for hover protection.
pub fn moved_enough(from: (f64, f64), to: (f64, f64)) -> bool {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    dx * dx + dy * dy > POINTER_SLOP * POINTER_SLOP
}

/// Parse a standalone single-line `#hex` (`#RGB`, `#RGBA`, `#RRGGBB`,
/// `#RRGGBBAA`) or `rgb(r, g, b)` / `rgba(r, g, b, a)` colour literal.
pub fn parse_color(raw: &str) -> Option<(u8, u8, u8)> {
    let s = raw.trim();
    if s.is_empty() || s.contains('\n') || s.contains('\r') {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        let bytes = hex.as_bytes();
        if !bytes.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        return match hex.len() {
            3 | 4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some((r, g, b))
            }
            6 | 8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some((r, g, b))
            }
            _ => None,
        };
    }
    let lower = s.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))?
        .strip_suffix(')')?
        .trim();
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let r: u8 = parts[0].parse().ok()?;
    let g: u8 = parts[1].parse().ok()?;
    let b: u8 = parts[2].parse().ok()?;
    if parts.len() == 4 {
        let a_str = parts[3].trim_end_matches('%');
        let a: f64 = a_str.parse().ok()?;
        if !a.is_finite() || a < 0.0 {
            return None;
        }
    }
    Some((r, g, b))
}

/// Convert sRGB `(r, g, b)` to rounded `(hue_deg 0..360, sat_pct 0..=100, light_pct 0..=100)`.
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-9 {
        return (0, 0, (l * 100.0).round() as u8);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - rf).abs() < 1e-9 {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < 1e-9 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    let h_deg = (h.round() as i32).rem_euclid(360) as u16;
    (
        h_deg,
        (s * 100.0).round().clamp(0.0, 100.0) as u8,
        (l * 100.0).round().clamp(0.0, 100.0) as u8,
    )
}

/// Format a readable value badge for a setting without an `InlineControl`,
/// reading from `store::Settings` via its first dotted key.
pub fn format_store_badge(key: &str, val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::Bool(b) => Some(if *b { "On" } else { "Off" }.to_string()),
        serde_json::Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                if key.ends_with("_after_s") || key.ends_with("_s") {
                    return Some(if u == 0 {
                        "Off".to_string()
                    } else if u.is_multiple_of(3600) {
                        format!("{} h", u / 3600)
                    } else if u.is_multiple_of(60) {
                        format!("{} min", u / 60)
                    } else {
                        format!("{u} s")
                    });
                }
                if key.ends_with("_min") {
                    return Some(if u == 0 {
                        "Off".to_string()
                    } else {
                        format!("{u} min")
                    });
                }
                if key.ends_with("_level") || key.ends_with("_pct") {
                    return Some(format!("{u}%"));
                }
                if key.ends_with("_k") {
                    return Some(format!("{u} K"));
                }
                Some(u.to_string())
            } else {
                let f = n.as_f64()?;
                Some(format!("{f:.2}"))
            }
        }
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed.len() > 18 || trimmed.contains('/') {
                None
            } else {
                let mut chars = trimmed.chars();
                let first = chars.next()?.to_uppercase().to_string();
                Some(format!("{first}{}", chars.as_str().replace('_', " ")))
            }
        }
        _ => None,
    }
}

/// Format open-window counts for the destructive session safety tray.
pub fn format_open_windows_warning(counts: &[(String, usize)]) -> String {
    let total: usize = counts.iter().map(|(_, n)| *n).sum();
    if total == 0 {
        return "No open windows will close".to_string();
    }
    let noun = if total == 1 { "window" } else { "windows" };
    let shown: Vec<String> = counts
        .iter()
        .take(5)
        .map(|(app, n)| format!("{app} ({n})"))
        .collect();
    let extra = counts.len().saturating_sub(5);
    let list = if extra > 0 {
        format!("{}, +{extra} more", shown.join(", "))
    } else {
        shown.join(", ")
    };
    format!("⚠ {total} open {noun} will close: {list}")
}

/// Build a compact `"WS {ws} · {title}"` chip label from a `WINDOW_PROVIDER`
/// `SearchResult`.
pub fn format_window_chip(result: &SearchResult) -> String {
    let title = result
        .text
        .strip_prefix("Go to ")
        .unwrap_or(&result.text)
        .trim();
    let short_title = if title.chars().count() > 24 {
        let head: String = title.chars().take(23).collect();
        format!("{head}…")
    } else {
        title.to_string()
    };
    if let Some((_, ws)) = result.subtext.rsplit_once("workspace ") {
        format!("WS {} · {short_title}", ws.trim())
    } else {
        short_title
    }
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

fn is_destructive_action(id: &str) -> bool {
    matches!(id, "session:logout" | "session:reboot" | "session:poweroff")
}

fn inhibitor_label_for(id: &str) -> Option<&'static str> {
    match id {
        "tile:No Sleep" => Some("No Sleep"),
        "tile:No Lock" => Some("No Lock"),
        _ => None,
    }
}

/// Query Sway's tree off-main-thread for open non-swaypplet window counts by
/// application name (sorted by count descending, then name ascending).
fn query_open_window_counts() -> Vec<(String, usize)> {
    let Ok(tree) = swaypplet_base_core::sway::ipc::connect().and_then(|mut c| c.get_tree()) else {
        return Vec::new();
    };
    let mut map: BTreeMap<String, usize> = BTreeMap::new();
    swaypplet_base_core::sway::tree::for_each(&tree, |n, _| {
        let raw = n.app_id.as_deref().or_else(|| {
            n.window_properties
                .as_ref()
                .and_then(|p| p.class.as_deref())
        });
        if let Some(raw) = raw
            && n.pid.is_some()
            && !raw.starts_with("swaypplet")
        {
            let tail = raw.rsplit('.').next().unwrap_or(raw).trim();
            if !tail.is_empty() {
                let mut chars = tail.chars();
                let pretty = match chars.next() {
                    Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
                    None => tail.to_string(),
                };
                *map.entry(pretty).or_insert(0) += 1;
            }
        }
    });
    let mut counts: Vec<(String, usize)> = map.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counts
}

// ── Per-row live bindings ────────────────────────────────────────────────────

enum RowControl {
    QuickSwitch {
        id: String,
        switch: gtk4::Switch,
        medallion: gtk4::Overlay,
    },
    SettingToggle {
        target: ControlTarget,
        switch: gtk4::Switch,
    },
    SettingSegmented {
        target: ControlTarget,
        choices: &'static [Choice],
        buttons: Vec<gtk4::Button>,
    },
    SettingValueBadge {
        control: InlineControl,
        pill: gtk4::Label,
    },
}

struct RowBinding {
    root: gtk4::Box,
    alt_cap: gtk4::Label,
    control: Option<RowControl>,
    /// What the row draws ([`row_signature`]): a row of the next list with
    /// the same one is this widget, kept, instead of a new one.
    sig: String,
    /// The window and picture of an open-window row, registered again in
    /// `Live` whenever the list changes.
    live: Option<(String, LivePicture)>,
}

// ── Docked Context Tray bindings ─────────────────────────────────────────────

enum TrayWidget {
    None,
    Inhibitor {
        label: &'static str,
        chips: Vec<gtk4::Button>,
    },
    AppWindows {
        windows: Vec<SearchResult>,
        chips: Vec<gtk4::Button>,
    },
    Slider {
        control: InlineControl,
        scale: gtk4::Scale,
        value_pill: gtk4::Label,
        min: f64,
        max: f64,
        step: f64,
        decimals: usize,
        unit: &'static str,
    },
    Segmented {
        control: InlineControl,
        choices: &'static [Choice],
        chips: Vec<gtk4::Button>,
    },
    Clipboard,
    Destructive,
}

impl TrayWidget {
    fn is_interactive(&self) -> bool {
        match self {
            TrayWidget::Inhibitor { chips, .. } => !chips.is_empty(),
            TrayWidget::AppWindows { chips, .. } => !chips.is_empty(),
            TrayWidget::Slider { .. } => true,
            TrayWidget::Segmented { chips, .. } => !chips.is_empty(),
            TrayWidget::None | TrayWidget::Clipboard | TrayWidget::Destructive => false,
        }
    }

    fn chip_count(&self) -> usize {
        match self {
            TrayWidget::Inhibitor { chips, .. }
            | TrayWidget::AppWindows { chips, .. }
            | TrayWidget::Segmented { chips, .. } => chips.len(),
            _ => 0,
        }
    }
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
    hold: swaypplet_base_core::spawn::Timeout,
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
            hold: swaypplet_base_core::spawn::Timeout::new(),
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

impl SearchSheet {
    /// Move selection up or down in the unified list; exits `tray_focus`.
    pub fn move_selection(&self, delta: i32) {
        self.flush();
        let row_to_scroll = {
            let mut s = self.inner.state.borrow_mut();
            if s.items.is_empty() {
                return;
            }
            s.tray_focus = false;
            // The keyboard has the selection now: the pointer takes it back
            // only once it moves again.
            s.pointer_live = false;
            let len = s.items.len();
            let old = s.selected;
            let new = if delta < 0 {
                old.saturating_sub((-delta) as usize)
            } else {
                (old + delta as usize).min(len - 1)
            };
            if new == old {
                // Still clear tray focus visual if it was active.
                drop(s);
                sync_tray_focus_visuals(&self.inner);
                sync_footer(&self.inner);
                return;
            }
            s.selected = new;
            s.rows.get(new).map(|r| r.root.clone())
        };

        sync_selection_and_tray(&self.inner, false);
        if let Some(row) = row_to_scroll {
            scroll_row_into_view(
                &self.inner.card.scroller,
                &self.inner.card.list,
                row.upcast_ref(),
            );
        }
    }

    /// Whether keyboard focus is currently inside the Docked Context Tray.
    pub fn is_tray_focused(&self) -> bool {
        self.inner.state.borrow().tray_focus
    }

    /// Exit or enter `tray_focus` explicitly.
    pub fn set_tray_focus(&self, focused: bool) {
        let changed = {
            let mut s = self.inner.state.borrow_mut();
            let next = focused && s.tray.is_interactive();
            if s.tray_focus == next {
                false
            } else {
                s.tray_focus = next;
                true
            }
        };
        if changed {
            sync_tray_focus_visuals(&self.inner);
            sync_footer(&self.inner);
        }
    }

    /// Enter the Docked Context Tray on `→` (when caret is at end of entry).
    /// Returns `true` if the tray is interactive and accepted focus.
    pub fn enter_tray(&self) -> bool {
        self.flush();
        let entered = {
            let mut s = self.inner.state.borrow_mut();
            if !s.tray.is_interactive() {
                false
            } else {
                s.tray_focus = true;
                if let TrayWidget::Segmented {
                    control, choices, ..
                } = &s.tray
                {
                    s.tray_chip_idx = read_choice_index(control.target, choices).unwrap_or(0);
                } else {
                    s.tray_chip_idx = s.tray_chip_idx.min(s.tray.chip_count().saturating_sub(1));
                }
                true
            }
        };
        if entered {
            sync_tray_focus_visuals(&self.inner);
            sync_footer(&self.inner);
        }
        entered
    }

    /// Step chips or scrub a slider while `tray_focus` is active (`←` / `→`).
    /// Pressing `←` from chip 0 exits `tray_focus` cleanly back to the entry.
    pub fn step_tray(&self, dir: i32, coarse: bool) -> bool {
        let action = {
            let mut s = self.inner.state.borrow_mut();
            if !s.tray_focus {
                return false;
            }
            match &s.tray {
                TrayWidget::Slider {
                    control,
                    min,
                    max,
                    step,
                    ..
                } => {
                    let cur = read_numeric(control.target, &self.inner.preview.borrow());
                    let mult = if coarse { 5.0 } else { 1.0 };
                    let next = (cur + f64::from(dir) * *step * mult).clamp(*min, *max);
                    Some(TrayStepAction::Slider(control.target, next))
                }
                TrayWidget::Inhibitor { chips, .. } | TrayWidget::AppWindows { chips, .. } => {
                    if chips.is_empty() {
                        s.tray_focus = false;
                        return false;
                    }
                    if dir < 0 && s.tray_chip_idx == 0 {
                        s.tray_focus = false;
                        Some(TrayStepAction::FocusChanged)
                    } else {
                        let next = (s.tray_chip_idx as i32 + dir).clamp(0, chips.len() as i32 - 1)
                            as usize;
                        s.tray_chip_idx = next;
                        Some(TrayStepAction::FocusChanged)
                    }
                }
                TrayWidget::Segmented {
                    control,
                    choices,
                    chips,
                } => {
                    if chips.is_empty() {
                        s.tray_focus = false;
                        return false;
                    }
                    if dir < 0 && s.tray_chip_idx == 0 {
                        s.tray_focus = false;
                        Some(TrayStepAction::FocusChanged)
                    } else {
                        let target = control.target;
                        let next = (s.tray_chip_idx as i32 + dir).clamp(0, chips.len() as i32 - 1)
                            as usize;
                        let val = choices[next].value;
                        s.tray_chip_idx = next;
                        Some(TrayStepAction::Choice(target, val))
                    }
                }
                _ => {
                    s.tray_focus = false;
                    None
                }
            }
        };

        match action {
            Some(TrayStepAction::Slider(target, val)) => {
                apply_numeric_edit(&self.inner, target, val);
                true
            }
            Some(TrayStepAction::Choice(target, val)) => {
                apply_choice_edit(&self.inner, target, val);
                sync_tray_focus_visuals(&self.inner);
                sync_footer(&self.inner);
                true
            }
            Some(TrayStepAction::FocusChanged) => {
                sync_tray_focus_visuals(&self.inner);
                sync_footer(&self.inner);
                true
            }
            None => false,
        }
    }

    /// Direct `Alt+←/→` adjustment of a live slider or >3-choice segmented
    /// setting in the Docked Context Tray without requiring `→` first.
    pub fn adjust_tray_alt(&self, dir: i32, coarse: bool) -> bool {
        let action = {
            let mut s = self.inner.state.borrow_mut();
            match &s.tray {
                TrayWidget::Slider {
                    control,
                    min,
                    max,
                    step,
                    ..
                } => {
                    let cur = read_numeric(control.target, &self.inner.preview.borrow());
                    let mult = if coarse { 5.0 } else { 1.0 };
                    let next = (cur + f64::from(dir) * *step * mult).clamp(*min, *max);
                    Some(TrayStepAction::Slider(control.target, next))
                }
                TrayWidget::Segmented {
                    control, choices, ..
                } if !choices.is_empty() => {
                    let target = control.target;
                    let cur = read_choice_index(target, choices).unwrap_or(0);
                    let next = (cur as i32 + dir).rem_euclid(choices.len() as i32) as usize;
                    let val = choices[next].value;
                    s.tray_chip_idx = next;
                    Some(TrayStepAction::Choice(target, val))
                }
                _ => None,
            }
        };
        match action {
            Some(TrayStepAction::Slider(target, val)) => {
                apply_numeric_edit(&self.inner, target, val);
                true
            }
            Some(TrayStepAction::Choice(target, val)) => {
                apply_choice_edit(&self.inner, target, val);
                true
            }
            _ => false,
        }
    }

    /// `Shift+Enter`: open the currently selected setting row in `SettingsWindow`,
    /// even when it carries an inline control.
    pub fn open_selected_setting(&self) -> bool {
        self.flush();
        let id = {
            let s = self.inner.state.borrow();
            s.items
                .get(s.selected)
                .filter(|r| r.provider == sources::SETTING)
                .map(|r| r.identifier.clone())
        };
        let Some(id) = id else {
            return false;
        };
        self.commit_preview();
        (self.inner.host.on_settings)(Open::Row(id));
        true
    }

    /// Activate the currently focused tray chip (if `tray_focus`) or the
    /// selected row (`Enter`).
    pub fn activate_selected(&self) -> bool {
        self.flush();
        let tray_action = {
            let s = self.inner.state.borrow();
            if s.tray_focus {
                match &s.tray {
                    TrayWidget::Inhibitor { label, .. } => INHIBITOR_DURATIONS
                        .get(s.tray_chip_idx)
                        .map(|(_, mins)| TrayActivate::Inhibitor(label, *mins)),
                    TrayWidget::AppWindows { windows, .. } => windows
                        .get(s.tray_chip_idx)
                        .cloned()
                        .map(TrayActivate::Window),
                    TrayWidget::Segmented {
                        control, choices, ..
                    } => choices
                        .get(s.tray_chip_idx)
                        .map(|c| TrayActivate::Choice(control.target, c.value)),
                    TrayWidget::Slider { .. } => Some(TrayActivate::ExitTray),
                    _ => None,
                }
            } else {
                None
            }
        };

        if let Some(act) = tray_action {
            match act {
                TrayActivate::Inhibitor(label, mins) => {
                    (self.inner.host.arm_inhibitor)(label, mins);
                }
                TrayActivate::Window(win) => {
                    if let Some(launcher) = self.inner.launcher.upgrade() {
                        launcher.activate_result(&win, None);
                    }
                }
                TrayActivate::Choice(target, val) => {
                    apply_choice_edit(&self.inner, target, val);
                }
                TrayActivate::ExitTray => {
                    self.set_tray_focus(false);
                }
            }
            return true;
        }

        let idx = self.inner.state.borrow().selected;
        self.activate_index(idx)
    }

    /// Direct-fire row `index` (`0..9` via `Alt+1..9`, or `selected` on `Enter`).
    /// Inline toggle & compact segmented settings edit in place and keep Helm
    /// open; quick actions, apps, windows, pages, clipboard, and plain settings
    /// run/open via `LauncherView::activate_result`.
    pub fn activate_index(&self, index: usize) -> bool {
        self.flush();
        enum RowAction {
            Toggle(ControlTarget),
            CycleChoice(ControlTarget, &'static [Choice]),
            EnterTray,
            Launcher(SearchResult, Option<gtk4::Widget>),
        }

        let action = {
            let s = self.inner.state.borrow();
            let Some(item) = s.items.get(index).cloned() else {
                return false;
            };
            let row_widget = s.rows.get(index).map(|r| r.root.clone().upcast());
            if item.provider == sources::SETTING
                && let Some((_, entry)) = search::entry_for_id(&item.identifier)
                && let Some(ctrl) = entry.control
            {
                match ctrl.kind {
                    ControlKind::Toggle => RowAction::Toggle(ctrl.target),
                    ControlKind::Segmented { choices } if !choices.is_empty() => {
                        RowAction::CycleChoice(ctrl.target, choices)
                    }
                    ControlKind::Slider { .. } => RowAction::EnterTray,
                    ControlKind::Segmented { .. } => RowAction::Launcher(item, row_widget),
                }
            } else {
                RowAction::Launcher(item, row_widget)
            }
        };

        match action {
            RowAction::Toggle(target) => {
                let next = !read_bool(target);
                apply_bool_edit(&self.inner, target, next);
                true
            }
            RowAction::CycleChoice(target, choices) => {
                let cur = read_choice_index(target, choices).unwrap_or(0);
                let next = (cur + 1) % choices.len();
                apply_choice_edit(&self.inner, target, choices[next].value);
                true
            }
            RowAction::EnterTray => {
                // Ensure that row is selected so its slider tray is mounted,
                // then focus the tray so ←/→ scrubs it immediately.
                {
                    let mut s = self.inner.state.borrow_mut();
                    if s.selected != index && index < s.items.len() {
                        s.selected = index;
                    }
                }
                sync_selection_and_tray(&self.inner, false);
                self.enter_tray();
                true
            }
            RowAction::Launcher(item, row) => {
                if let Some(launcher) = self.inner.launcher.upgrade() {
                    launcher.activate_result(&item, row.as_ref());
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Whether the currently selected row can drill into `Phase::CinemaScope`
    /// on `Tab` (running app or direct open-window match).
    pub fn cinema_trigger(&self) -> Option<CinemaTrigger> {
        self.flush();
        let s = self.inner.state.borrow();
        let item = s.items.get(s.selected)?;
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

    #[cfg(test)]
    pub fn is_tray_visible_for_test(&self) -> bool {
        self.inner.card.tray.is_visible()
    }
}

enum TrayStepAction {
    Slider(ControlTarget, f64),
    Choice(ControlTarget, &'static str),
    FocusChanged,
}

enum TrayActivate {
    Inhibitor(&'static str, Option<u32>),
    Window(SearchResult),
    Choice(ControlTarget, &'static str),
    ExitTray,
}

// ── Row Building ─────────────────────────────────────────────────────────────

/// Put the rows of `state.items` in the list. A row that draws the same
/// as one already there ([`row_signature`]) keeps its widget and moves to
/// its new place, so a keystroke changes only the rows that changed: no
/// row is torn down and drawn again, and an open window's picture never
/// starts over.
fn rebuild_rows(inner: &Rc<SearchSheetInner>) {
    let (items, open_apps, notice, selected, alt_held, old_rows) = {
        let mut s = inner.state.borrow_mut();
        (
            s.items.clone(),
            s.open_apps.clone(),
            s.notice.clone(),
            s.selected,
            s.alt_held,
            std::mem::take(&mut s.rows),
        )
    };

    if let Some(msg) = notice {
        inner.card.notice.set_label(&msg);
        inner.card.notice.set_visible(true);
    } else {
        inner.card.notice.set_visible(false);
    }

    let mut reusable: HashMap<String, Vec<RowBinding>> = HashMap::new();
    for row in old_rows.into_iter().rev() {
        reusable.entry(row.sig.clone()).or_default().push(row);
    }

    let mut rows = Vec::with_capacity(items.len());
    let mut built = 0;
    for (i, item) in items.iter().enumerate() {
        let sig = row_signature(inner, item, &open_apps);
        let binding = match reusable.get_mut(&sig).and_then(Vec::pop) {
            Some(kept) => kept,
            None => {
                built += 1;
                build_row(inner, item, sig, alt_held, &open_apps)
            }
        };
        ui::set_selected(&binding.root, i == selected);
        binding.alt_cap.set_label(&(i + 1).to_string());
        binding.alt_cap.set_visible(alt_held && i < 9);
        rows.push(binding);
    }

    log::debug!(
        "search sheet: {} rows, {} built, {} kept",
        rows.len(),
        built,
        rows.len() - built
    );

    // Rows no longer in the results leave; the rest take their order.
    for row in reusable.into_values().flatten() {
        inner.card.list.remove(&row.root);
    }
    let mut prev: Option<gtk4::Widget> = None;
    for row in &rows {
        if row.root.parent().is_some() {
            inner
                .card
                .list
                .reorder_child_after(&row.root, prev.as_ref());
        } else {
            inner.card.list.insert_child_after(&row.root, prev.as_ref());
        }
        prev = Some(row.root.clone().upcast());
    }

    // The window pictures of the rows now shown; a kept one keeps its frame.
    {
        let mut live = inner.live.borrow_mut();
        *live = Live::default();
        for (id, picture) in rows.iter().filter_map(|r| r.live.as_ref()) {
            live.add(id.clone(), picture.clone());
        }
    }

    inner.state.borrow_mut().rows = rows;
    inner.card.scroller.vadjustment().set_value(0.0);
    sync_live_feed(inner);
}

/// Everything `build_row` draws from: the result and the live states it
/// reads (a switch's state, an armed action, a running app's windows, a
/// setting's stored value). Equal signatures draw equal rows.
fn row_signature(
    inner: &Rc<SearchSheetInner>,
    result: &SearchResult,
    open_apps: &[String],
) -> String {
    let switch = if result.provider == sources::ACTION {
        (inner.host.switch_state)(&result.identifier)
            .map(|(on, glyph, sub)| format!("{on}{glyph}{sub}"))
    } else {
        None
    };
    let armed = result.provider == sources::ACTION
        && is_destructive_action(&result.identifier)
        && (inner.host.is_armed)(&result.identifier);
    let running = if result.provider == "desktopapplications" {
        swaypplet_launcher::open_window_count(result, open_apps)
    } else {
        0
    };
    let badge = if result.provider == sources::SETTING {
        setting_badge(&result.identifier)
    } else {
        None
    };
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{:?}\u{1f}{armed}\u{1f}{running}\u{1f}{:?}",
        result.provider, result.identifier, result.text, result.subtext, result.icon, switch, badge,
    )
}

/// The stored-value pill of a setting row without an inline control.
fn setting_badge(id: &str) -> Option<String> {
    let (_, entry) = search::entry_for_id(id)?;
    if entry.control.is_some() {
        return None;
    }
    let key = entry.keys.first()?;
    let val = store::with(|s| s.get(key))?;
    format_store_badge(key, &val)
}

fn build_row(
    inner: &Rc<SearchSheetInner>,
    result: &SearchResult,
    sig: String,
    alt_held: bool,
    open_apps: &[String],
) -> RowBinding {
    let is_window = result.provider == WINDOW_PROVIDER;
    let is_clipboard = result.provider == "clipboard";
    let (raw_title, crumb) = split_setting_title(result);
    let title_owned: String;
    let title = if is_clipboard {
        title_owned = result
            .text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if title_owned.is_empty() {
            result.text.as_str()
        } else {
            title_owned.as_str()
        }
    } else {
        raw_title
    };

    // Determine quick-switch / destructive / running-app status first so the
    // subtitle always reflects the live switch state.
    let switch_info = if result.provider == sources::ACTION {
        (inner.host.switch_state)(&result.identifier)
    } else {
        None
    };

    let subtitle_owned: String;
    let subtitle = if let Some((_, _, ref live_sub)) = switch_info {
        live_sub.as_str()
    } else if is_clipboard && result.subtext.is_empty() {
        "Clipboard"
    } else if result.provider == sources::PAGE {
        "Open page"
    } else if !result.subtext.is_empty() {
        result.subtext.as_str()
    } else {
        subtitle_owned = String::new();
        subtitle_owned.as_str()
    };

    // Build base ui::row with empty icon glyph (we prepend a styled medallion).
    let r = ui::row("", title, subtitle);
    let row_root = r.root.clone();
    ui::search_row_adopt(&row_root, is_window);
    ui::set_instant(&row_root, true);

    let is_destructive =
        result.provider == sources::ACTION && is_destructive_action(&result.identifier);
    let armed = is_destructive && (inner.host.is_armed)(&result.identifier);
    let running_count = if result.provider == "desktopapplications" {
        swaypplet_launcher::open_window_count(result, open_apps)
    } else {
        0
    };

    if armed {
        ui::set_search_row_armed(&row_root, true);
        ui::set_tone(&r.subtitle, Tone::Danger);
    }

    // ── Leading 28×28 medallion (or 24 px app theme icon + running dot) ──
    let mut app_image: Option<gtk4::Image> = None;
    if !result.icon.is_empty()
        && !result.icon.contains('/')
        && let Some(display) = gtk4::gdk::Display::default()
    {
        let theme = gtk4::IconTheme::for_display(&display);
        if theme.has_icon(&result.icon) {
            app_image = Some(
                gtk4::Image::builder()
                    .icon_name(&result.icon)
                    .pixel_size(24)
                    .build(),
            );
        }
    }

    let medallion = if let Some(img) = app_image {
        ui::search_medallion(&img, MedallionTone::AppIcon, running_count > 0)
    } else {
        let (glyph_str, med_tone) = if let Some((on, glyph, _)) = switch_info {
            (
                glyph,
                if on {
                    MedallionTone::Active
                } else {
                    MedallionTone::Neutral
                },
            )
        } else if is_destructive {
            (
                swaypplet_launcher::provider_icon_for(result),
                MedallionTone::Danger,
            )
        } else {
            (
                swaypplet_launcher::provider_icon_for(result),
                MedallionTone::Neutral,
            )
        };
        let glyph_lbl = gtk4::Label::new(Some(glyph_str));
        ui::search_medallion(&glyph_lbl, med_tone, running_count > 0)
    };
    row_root.prepend(&medallion);

    // ── Trailing edge per archetype ──
    let mut control: Option<RowControl> = None;
    let mut live: Option<(String, LivePicture)> = None;

    if is_window {
        // 100×56 live LivePicture thumbnail via shared jump::feed::Feed.
        let picture = LivePicture::new();
        picture.set_size_request(WINDOW_THUMB_W, WINDOW_THUMB_H);
        picture.set_valign(gtk4::Align::Center);
        ui::thumb::adopt(&picture);
        if let Some(id) = result.identifier.split_whitespace().nth(1)
            && !id.is_empty()
        {
            live = Some((id.to_string(), picture.clone()));
        }
        r.end.append(&picture);
    } else if running_count > 0 {
        r.end.append(&ui::search_pill(
            &format!("Tab ▸ {running_count}"),
            SearchPillTone::Accent,
        ));
    } else if let Some((on, _, _)) = switch_info {
        // Quick Switch / Inhibitor live on-row Switch.
        let sw = ui::switch();
        sw.set_active(on);
        sw.set_focusable(false);
        sw.set_valign(gtk4::Align::Center);
        let weak = Rc::downgrade(inner);
        let action_id = result.identifier.clone();
        let sub_lbl = r.subtitle.clone();
        let med_c = medallion.clone();
        sw.connect_state_set(move |_, _| {
            let Some(inner) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if inner.syncing.get() {
                return glib::Propagation::Proceed;
            }
            if let Some((new_on, new_sub)) = (inner.host.toggle_switch)(&action_id) {
                sub_lbl.set_label(&new_sub);
                sub_lbl.set_visible(!new_sub.is_empty());
                ui::set_search_medallion_tone(
                    &med_c,
                    if new_on {
                        MedallionTone::Active
                    } else {
                        MedallionTone::Neutral
                    },
                );
            }
            glib::Propagation::Proceed
        });
        r.end.append(&sw);
        control = Some(RowControl::QuickSwitch {
            id: result.identifier.clone(),
            switch: sw,
            medallion,
        });
    } else if result.provider == sources::SETTING {
        let entry_opt = search::entry_for_id(&result.identifier);
        if let Some((_, entry)) = entry_opt
            && let Some(ctrl) = entry.control
        {
            match ctrl.kind {
                ControlKind::Toggle => {
                    if let Some(place) = crumb {
                        r.end.append(&ui::text(place, Text::Caption, Tone::Faint));
                    }
                    let on = read_bool(ctrl.target);
                    let sw = ui::switch();
                    sw.set_active(on);
                    sw.set_focusable(false);
                    sw.set_valign(gtk4::Align::Center);
                    let weak = Rc::downgrade(inner);
                    let target = ctrl.target;
                    sw.connect_state_set(move |_, active| {
                        let Some(inner) = weak.upgrade() else {
                            return glib::Propagation::Proceed;
                        };
                        if inner.syncing.get() {
                            return glib::Propagation::Proceed;
                        }
                        apply_bool_edit(&inner, target, active);
                        glib::Propagation::Proceed
                    });
                    r.end.append(&sw);
                    control = Some(RowControl::SettingToggle {
                        target: ctrl.target,
                        switch: sw,
                    });
                }
                ControlKind::Segmented { choices } if is_compact_segmented(choices) => {
                    let labels: Vec<&str> = choices.iter().map(|c| c.label).collect();
                    let (seg_box, buttons) = ui::grading_segmented(&labels);
                    seg_box.set_hexpand(false);
                    let active_idx = read_choice_index(ctrl.target, choices).unwrap_or(0);
                    ui::set_grading_segment_active(&buttons, active_idx);
                    for (c_idx, btn) in buttons.iter().enumerate() {
                        let weak = Rc::downgrade(inner);
                        let target = ctrl.target;
                        let val = choices[c_idx].value;
                        btn.connect_clicked(move |_| {
                            if let Some(inner) = weak.upgrade() {
                                apply_choice_edit(&inner, target, val);
                            }
                        });
                    }
                    r.end.append(&seg_box);
                    control = Some(RowControl::SettingSegmented {
                        target: ctrl.target,
                        choices,
                        buttons,
                    });
                }
                ControlKind::Slider { .. } | ControlKind::Segmented { .. } => {
                    if let Some(place) = crumb {
                        r.end.append(&ui::text(place, Text::Caption, Tone::Faint));
                    }
                    let val_text = format_inline_control_value(ctrl, &inner.preview.borrow());
                    let tone = if matches!(ctrl.kind, ControlKind::Slider { .. }) {
                        SearchPillTone::Accent
                    } else {
                        SearchPillTone::Neutral
                    };
                    let pill = ui::search_pill(&val_text, tone);
                    r.end.append(&pill);
                    control = Some(RowControl::SettingValueBadge {
                        control: ctrl,
                        pill,
                    });
                }
            }
        } else {
            // Setting without InlineControl: faint Place crumb + readable store badge.
            if let Some(place) = crumb {
                r.end.append(&ui::text(place, Text::Caption, Tone::Faint));
            }
            if let Some(badge_text) = setting_badge(&result.identifier) {
                r.end
                    .append(&ui::search_pill(&badge_text, SearchPillTone::Neutral));
            }
        }
    } else if result.provider == sources::PAGE {
        let prefix = if result.identifier.is_empty() {
            ":".to_string()
        } else {
            format!("{} ›", result.identifier)
        };
        r.end
            .append(&ui::search_pill(&prefix, SearchPillTone::Neutral));
    } else if is_clipboard {
        if let Some(rgb) = parse_color(&result.text) {
            r.end.append(&ui::search_swatch(rgb, 20, 20));
        } else {
            let line_count = result.text.lines().count();
            if line_count > 1 {
                r.end.append(&ui::text(
                    &format!("{line_count} lines"),
                    Text::Caption,
                    Tone::Faint,
                ));
            }
        }
    } else if armed {
        r.end
            .append(&ui::search_pill("Armed", SearchPillTone::Danger));
    } else if result.provider != "desktopapplications"
        && result.provider != sources::FORWARD
        && result.provider != sources::ACTION
    {
        let label = match result.provider.as_str() {
            "websearch" => "Web",
            "files" => "Files",
            "bookmarks" => "Bookmark",
            "symbols" | "unicode" => "Symbol",
            "runner" => "Run",
            other => swaypplet_launcher::provider_badge(other),
        };
        if !label.is_empty() {
            r.end.append(&ui::text(label, Text::Caption, Tone::Faint));
        }
    }

    // Direct-fire Alt+1..9 keycap (hidden at rest, illuminates on Alt hold).
    // Its number and visibility follow the row's place in `rebuild_rows`.
    let alt_cap = ui::alt_keycap(1);
    alt_cap.set_visible(alt_held);
    r.end.append(&alt_cap);

    wire_row_click(inner, &row_root);

    RowBinding {
        root: row_root,
        alt_cap,
        control,
        sig,
        live,
    }
}

fn wire_row_click(inner: &Rc<SearchSheetInner>, row: &gtk4::Box) {
    let gesture = gtk4::GestureClick::new();
    gesture.set_button(gtk4::gdk::BUTTON_PRIMARY);
    let weak = Rc::downgrade(inner);
    let row_w = row.downgrade();
    gesture.connect_released(move |_, _, x, y| {
        let (Some(inner), Some(row)) = (weak.upgrade(), row_w.upgrade()) else {
            return;
        };
        // Ignore clicks that landed on an interactive on-row Switch or segmented
        // button so they never double-trigger row activation.
        if let Some(hit) = row.pick(x, y, gtk4::PickFlags::DEFAULT)
            && is_inside_interactive_child(&hit, row.upcast_ref())
        {
            return;
        }
        // A kept row moves between result sets: its place is where it is now.
        let index = {
            let mut s = inner.state.borrow_mut();
            let Some(index) = s.rows.iter().position(|r| r.root == row) else {
                return;
            };
            if index < s.items.len() {
                s.selected = index;
                s.tray_focus = false;
            }
            index
        };
        SearchSheet { inner }.activate_index(index);
    });
    row.add_controller(gesture);
}

fn is_inside_interactive_child(hit: &gtk4::Widget, stop_at: &gtk4::Widget) -> bool {
    let mut cur = Some(hit.clone());
    while let Some(w) = cur {
        if &w == stop_at {
            return false;
        }
        if w.is::<gtk4::Switch>() || w.is::<gtk4::Button>() || w.is::<gtk4::Scale>() {
            return true;
        }
        cur = w.parent();
    }
    false
}

// ── Live Feed Management (shared jump::feed::Feed hub) ───────────────────────

fn sync_live_feed(inner: &Rc<SearchSheetInner>) {
    if !inner.state.borrow().visible {
        inner.feed.replace(None);
        inner.feed_wants.borrow_mut().clear();
        return;
    }
    let mut wants = {
        let live = inner.live.borrow();
        live.wants(None, live.device_scale())
    };
    wants.sort_by(|a, b| a.id.cmp(&b.id));
    if inner.feed.borrow().is_some() && *inner.feed_wants.borrow() == wants {
        return;
    }
    inner.feed.replace(None);
    *inner.feed_wants.borrow_mut() = wants.clone();
    if wants.is_empty() {
        return;
    }
    let fps = swaypplet_jump::jump::view::fps();
    let sub = feed::subscribe(wants, fps, &inner.live);
    inner.feed.replace(sub);
}

// ── Selection & Docked Context Tray ──────────────────────────────────────────

fn sync_selection_and_tray(inner: &Rc<SearchSheetInner>, force_tray_rebuild: bool) {
    let (selected_item, open_apps, prev_tray_key) = {
        let s = inner.state.borrow();
        for (i, row) in s.rows.iter().enumerate() {
            ui::set_selected(&row.root, i == s.selected);
        }
        (
            s.items.get(s.selected).cloned(),
            s.open_apps.clone(),
            s.tray_key.clone(),
        )
    };

    let next_tray_key = selected_item
        .as_ref()
        .and_then(|item| tray_identity(item, &open_apps, inner));

    if force_tray_rebuild || next_tray_key != prev_tray_key {
        rebuild_tray(inner, selected_item.as_ref(), &open_apps, next_tray_key);
    } else {
        sync_tray_focus_visuals(inner);
    }
    sync_footer(inner);
    update_scroller_budget(inner);
}

/// Stable cache key identifying what Docked Context Tray belongs to `item`, or
/// `None` when the tray should be completely hidden.
fn tray_identity(
    item: &SearchResult,
    open_apps: &[String],
    inner: &Rc<SearchSheetInner>,
) -> Option<String> {
    if item.provider == sources::ACTION {
        if let Some(label) = inhibitor_label_for(&item.identifier) {
            return Some(format!("inhibitor:{label}"));
        }
        if item.identifier == "tile:Night Light" {
            return Some("slider:night_light.night_k".to_string());
        }
        if is_destructive_action(&item.identifier) {
            let armed = (inner.host.is_armed)(&item.identifier);
            return Some(format!("destructive:{}:{armed}", item.identifier));
        }
        return None;
    }
    if item.provider == "desktopapplications"
        && swaypplet_launcher::open_window_count(item, open_apps) > 0
    {
        return Some(format!("app_windows:{}", item.identifier));
    }
    if item.provider == sources::SETTING
        && let Some((_, entry)) = search::entry_for_id(&item.identifier)
        && let Some(ctrl) = entry.control
    {
        return match ctrl.kind {
            ControlKind::Slider { .. } => Some(format!("slider:{}", item.identifier)),
            ControlKind::Segmented { choices } if !is_compact_segmented(choices) => {
                Some(format!("segmented:{}", item.identifier))
            }
            _ => None,
        };
    }
    if item.provider == "clipboard" && !item.text.trim().is_empty() {
        return Some(format!("clip:{}", item.identifier));
    }
    None
}

fn rebuild_tray(
    inner: &Rc<SearchSheetInner>,
    item: Option<&SearchResult>,
    open_apps: &[String],
    tray_key: Option<String>,
) {
    ui::clear_children(&inner.card.tray);
    ui::set_search_tray_warn(&inner.card.tray, false);

    let Some(key) = tray_key else {
        // Leaving any previewable slider tray commits preview cleanly.
        if inner.preview.borrow().is_active() {
            inner.preview.borrow_mut().commit_and_exit();
        }
        {
            let mut s = inner.state.borrow_mut();
            s.tray = TrayWidget::None;
            s.tray_key = None;
            s.tray_focus = false;
            s.tray_chip_idx = 0;
        }
        inner.card.tray.set_visible(false);
        ui::set_search_tray_focused(&inner.card.tray, false);
        return;
    };

    let Some(item) = item else {
        inner.card.tray.set_visible(false);
        return;
    };

    // 1. Inhibitor duration chips (No Sleep / No Lock).
    if item.provider == sources::ACTION
        && let Some(label) = inhibitor_label_for(&item.identifier)
    {
        let heading = if label == "No Sleep" {
            "Keep awake for"
        } else {
            "Keep unlocked for"
        };
        let head = ui::hbox(2);
        let over = ui::overline(heading, Tone::Faint);
        over.set_hexpand(true);
        over.set_xalign(0.0);
        let hint = ui::text("→ pick · ↵ apply", Text::Caption, Tone::Faint);
        head.append(&over);
        head.append(&hint);
        inner.card.tray.append(&head);

        let chips_box = ui::hbox(2);
        let mut chips = Vec::with_capacity(INHIBITOR_DURATIONS.len());
        for (chip_lbl, mins) in INHIBITOR_DURATIONS {
            let btn = ui::search_chip(chip_lbl);
            let arm = inner.host.arm_inhibitor.clone();
            btn.connect_clicked(move |_| arm(label, mins));
            chips_box.append(&btn);
            chips.push(btn);
        }
        inner.card.tray.append(&chips_box);

        {
            let mut s = inner.state.borrow_mut();
            s.tray = TrayWidget::Inhibitor { label, chips };
            s.tray_key = Some(key);
            s.tray_chip_idx = 0;
        }
        inner.card.tray.set_visible(true);
        sync_tray_focus_visuals(inner);
        return;
    }

    // 2. Running app open-windows quick-jump chips (async off-main-thread).
    if item.provider == "desktopapplications"
        && swaypplet_launcher::open_window_count(item, open_apps) > 0
    {
        let cached = {
            let mut s = inner.state.borrow_mut();
            if s.app_windows_for.as_deref() == Some(item.identifier.as_str()) {
                Some(s.app_windows.clone())
            } else {
                s.app_windows.clear();
                s.app_windows_for = None;
                s.app_windows_gen = s.app_windows_gen.wrapping_add(1);
                None
            }
        };

        if let Some(windows) = cached {
            if windows.is_empty() {
                inner.card.tray.set_visible(false);
                let mut s = inner.state.borrow_mut();
                s.tray = TrayWidget::None;
                s.tray_key = Some(key);
                s.tray_focus = false;
                return;
            }
            populate_app_windows_tray(inner, windows, key);
            return;
        }

        // Hide tray until off-main-thread window list lands (avoids flicker).
        {
            let mut s = inner.state.borrow_mut();
            s.tray = TrayWidget::None;
            s.tray_key = Some(key.clone());
            s.tray_focus = false;
        }
        inner.card.tray.set_visible(false);

        let generation = inner.state.borrow().app_windows_gen;
        let app_id = item.identifier.clone();
        if let Some(launcher) = inner.launcher.upgrade() {
            let weak = Rc::downgrade(inner);
            launcher.query_windows_of_app(item.clone(), move |rows| {
                let Some(inner) = weak.upgrade() else { return };
                let matches = {
                    let mut s = inner.state.borrow_mut();
                    if s.app_windows_gen != generation {
                        return;
                    }
                    s.app_windows = rows.clone();
                    s.app_windows_for = Some(app_id);
                    s.tray_key.as_deref() == Some(key.as_str())
                };
                if matches {
                    if rows.is_empty() {
                        inner.card.tray.set_visible(false);
                    } else {
                        populate_app_windows_tray(&inner, rows, key);
                    }
                    sync_footer(&inner);
                    update_scroller_budget(&inner);
                }
            });
        }
        return;
    }

    // 3. Slider or >3-choice Inline Setting (and Night Light quick switch).
    let slider_or_seg: Option<(InlineControl, &str)> =
        if item.provider == sources::ACTION && item.identifier == "tile:Night Light" {
            Some((NIGHT_WARMTH_CONTROL, "Night warmth · Live gamma preview"))
        } else if item.provider == sources::SETTING
            && let Some((_, entry)) = search::entry_for_id(&item.identifier)
            && let Some(ctrl) = entry.control
        {
            let label = if !ctrl.label.is_empty() {
                ctrl.label
            } else if !entry.title.is_empty() {
                entry.title
            } else {
                entry.group
            };
            Some((ctrl, label))
        } else {
            None
        };

    if let Some((ctrl, heading)) = slider_or_seg {
        match ctrl.kind {
            ControlKind::Slider {
                min,
                max,
                step,
                decimals,
                unit,
            } => {
                let is_kelvin = ctrl.target == ControlTarget::Store("night_light.night_k");
                let head_text = if is_kelvin && !heading.contains("preview") {
                    format!("{heading} · Live gamma preview")
                } else {
                    heading.to_string()
                };
                let cur = read_numeric(ctrl.target, &inner.preview.borrow());
                let val_str = grading::format_slider_value(cur, decimals, unit);

                let head = ui::hbox(2);
                let over = ui::overline(&head_text, Tone::Faint);
                over.set_hexpand(true);
                over.set_xalign(0.0);
                let value_pill = ui::search_pill(&val_str, SearchPillTone::Accent);
                head.append(&over);
                head.append(&value_pill);
                inner.card.tray.append(&head);

                let slider_row = ui::hbox(3);
                let min_lbl = ui::text(
                    &grading::format_slider_value(min, decimals, unit),
                    Text::Caption,
                    Tone::Faint,
                );
                let max_lbl = ui::text(
                    &grading::format_slider_value(max, decimals, unit),
                    Text::Caption,
                    Tone::Faint,
                );
                let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, min, max, step);
                ui::slider::adopt(&scale, ui::Density::Normal, ui::Arrows::Sideways);
                scale.set_draw_value(false);
                scale.set_hexpand(true);
                scale.set_valign(gtk4::Align::Center);
                scale.set_focusable(false);
                scale.set_value(cur);

                let weak = Rc::downgrade(inner);
                let target = ctrl.target;
                scale.connect_value_changed(move |sc| {
                    let Some(inner) = weak.upgrade() else { return };
                    if inner.syncing.get() {
                        return;
                    }
                    let snapped = ((sc.value() / step).round() * step).clamp(min, max);
                    apply_numeric_edit(&inner, target, snapped);
                });

                slider_row.append(&min_lbl);
                slider_row.append(&scale);
                slider_row.append(&max_lbl);
                inner.card.tray.append(&slider_row);

                {
                    let mut s = inner.state.borrow_mut();
                    s.tray = TrayWidget::Slider {
                        control: ctrl,
                        scale,
                        value_pill,
                        min,
                        max,
                        step,
                        decimals,
                        unit,
                    };
                    s.tray_key = Some(key);
                }
                inner.card.tray.set_visible(true);
                sync_tray_focus_visuals(inner);
                return;
            }
            ControlKind::Segmented { choices } if !is_compact_segmented(choices) => {
                let active_idx = read_choice_index(ctrl.target, choices).unwrap_or(0);
                let head = ui::hbox(2);
                let over = ui::overline(heading, Tone::Faint);
                over.set_hexpand(true);
                over.set_xalign(0.0);
                let hint = ui::text("→ pick · ↵ apply", Text::Caption, Tone::Faint);
                head.append(&over);
                head.append(&hint);
                inner.card.tray.append(&head);

                let chips_box = ui::hbox(2);
                let mut chips = Vec::with_capacity(choices.len());
                for (i, ch) in choices.iter().enumerate() {
                    let btn = ui::search_chip(ch.label);
                    ui::set_search_chip_state(&btn, i == active_idx, false);
                    let weak = Rc::downgrade(inner);
                    let target = ctrl.target;
                    let val = ch.value;
                    btn.connect_clicked(move |_| {
                        if let Some(inner) = weak.upgrade() {
                            apply_choice_edit(&inner, target, val);
                        }
                    });
                    chips_box.append(&btn);
                    chips.push(btn);
                }
                inner.card.tray.append(&chips_box);

                {
                    let mut s = inner.state.borrow_mut();
                    s.tray = TrayWidget::Segmented {
                        control: ctrl,
                        choices,
                        chips,
                    };
                    s.tray_key = Some(key);
                    s.tray_chip_idx = active_idx;
                }
                inner.card.tray.set_visible(true);
                sync_tray_focus_visuals(inner);
                return;
            }
            _ => {}
        }
    }

    // 4. Clipboard hit: colour swatch breakdown OR wrapped monospace preview.
    if item.provider == "clipboard" {
        if let Some((r, g, b)) = parse_color(&item.text) {
            let (h, sat, l) = rgb_to_hsl(r, g, b);
            let row = ui::hbox(3);
            let swatch = ui::search_swatch((r, g, b), 46, 32);
            let info = ui::vbox(1);
            info.set_hexpand(true);
            info.set_valign(gtk4::Align::Center);
            let hex_lbl = ui::text(item.text.trim(), Text::Body, Tone::Fg);
            ui::set_mono(&hex_lbl, true);
            ui::set_weight(&hex_lbl, ui::Weight::Strong);
            hex_lbl.set_xalign(0.0);
            let breakdown = ui::text(
                &format!("rgb({r}, {g}, {b}) · hsl({h}°, {sat}%, {l}%)"),
                Text::Caption,
                Tone::Faint,
            );
            breakdown.set_xalign(0.0);
            info.append(&hex_lbl);
            info.append(&breakdown);
            let copy_pill = ui::search_pill("↵ Copy", SearchPillTone::Accent);
            row.append(&swatch);
            row.append(&info);
            row.append(&copy_pill);
            inner.card.tray.append(&row);
        } else {
            let char_count = item.text.chars().count();
            let line_count = item.text.lines().count().max(1);
            let meta = if line_count > 1 {
                format!("{char_count} chars · {line_count} lines")
            } else {
                format!("{char_count} chars")
            };
            let head = ui::hbox(2);
            let over = ui::overline("Clipboard entry", Tone::Faint);
            over.set_hexpand(true);
            over.set_xalign(0.0);
            let meta_lbl = ui::text(&meta, Text::Caption, Tone::Faint);
            head.append(&over);
            head.append(&meta_lbl);
            inner.card.tray.append(&head);

            // Cap to 6 lines so the tray stays compact and predictable.
            let preview_lines: Vec<&str> = item.text.lines().take(6).collect();
            let mut preview = preview_lines.join("\n");
            if item.text.lines().count() > 6 {
                preview.push('…');
            }
            inner.card.tray.append(&ui::search_code(&preview));
        }

        {
            let mut s = inner.state.borrow_mut();
            s.tray = TrayWidget::Clipboard;
            s.tray_key = Some(key);
            s.tray_focus = false;
        }
        inner.card.tray.set_visible(true);
        ui::set_search_tray_focused(&inner.card.tray, false);
        return;
    }

    // 5. Destructive session action: calm --warning-tint open-windows summary.
    if item.provider == sources::ACTION && is_destructive_action(&item.identifier) {
        let armed = (inner.host.is_armed)(&item.identifier);
        ui::set_search_tray_warn(&inner.card.tray, true);
        let cached = inner.state.borrow().destructive_counts.clone();

        let head = ui::hbox(3);
        let msg = cached
            .as_ref()
            .map(|c| format_open_windows_warning(c))
            .unwrap_or_else(|| "Checking open windows…".to_string());
        let lbl = ui::text(&msg, Text::Label, Tone::Fg);
        lbl.set_hexpand(true);
        lbl.set_xalign(0.0);
        lbl.set_wrap(true);
        head.append(&lbl);
        if armed {
            head.append(&ui::search_pill("Esc disarms", SearchPillTone::Warning));
        }
        inner.card.tray.append(&head);

        let generation = {
            let mut s = inner.state.borrow_mut();
            s.tray = TrayWidget::Destructive;
            s.tray_key = Some(key);
            s.tray_focus = false;
            s.destructive_gen = s.destructive_gen.wrapping_add(1);
            s.destructive_gen
        };
        inner.card.tray.set_visible(true);
        ui::set_search_tray_focused(&inner.card.tray, false);

        if cached.is_none() {
            let weak = Rc::downgrade(inner);
            let lbl_w = lbl.downgrade();
            swaypplet_base_core::spawn::spawn_work(query_open_window_counts, move |counts| {
                let Some(inner) = weak.upgrade() else { return };
                {
                    let mut s = inner.state.borrow_mut();
                    if s.destructive_gen != generation {
                        return;
                    }
                    s.destructive_counts = Some(counts.clone());
                }
                if let Some(lbl) = lbl_w.upgrade() {
                    lbl.set_label(&format_open_windows_warning(&counts));
                }
                update_scroller_budget(&inner);
            });
        }
    }
}

fn populate_app_windows_tray(
    inner: &Rc<SearchSheetInner>,
    windows: Vec<SearchResult>,
    key: String,
) {
    ui::clear_children(&inner.card.tray);
    let n = windows.len();
    let heading = if n == 1 {
        "1 Open Window".to_string()
    } else {
        format!("{n} Open Windows")
    };
    let head = ui::hbox(2);
    let over = ui::overline(&heading, Tone::Faint);
    over.set_hexpand(true);
    over.set_xalign(0.0);
    let hint = ui::text(
        "→ jump to one · Tab for 16:9 CinemaScope",
        Text::Caption,
        Tone::Faint,
    );
    head.append(&over);
    head.append(&hint);
    inner.card.tray.append(&head);

    let chips_box = ui::hbox(2);
    let mut chips = Vec::with_capacity(windows.len());
    for w in &windows {
        let btn = ui::search_chip(&format_window_chip(w));
        let launcher = inner.launcher.clone();
        let win = w.clone();
        btn.connect_clicked(move |_| {
            if let Some(launcher) = launcher.upgrade() {
                launcher.activate_result(&win, None);
            }
        });
        chips_box.append(&btn);
        chips.push(btn);
    }
    inner.card.tray.append(&chips_box);

    {
        let mut s = inner.state.borrow_mut();
        s.tray = TrayWidget::AppWindows { windows, chips };
        s.tray_key = Some(key);
        s.tray_chip_idx = 0;
    }
    inner.card.tray.set_visible(true);
    sync_tray_focus_visuals(inner);
}

fn sync_tray_focus_visuals(inner: &Rc<SearchSheetInner>) {
    let s = inner.state.borrow();
    ui::set_search_tray_focused(&inner.card.tray, s.tray_focus);
    match &s.tray {
        TrayWidget::Inhibitor { chips, .. } | TrayWidget::AppWindows { chips, .. } => {
            for (i, ch) in chips.iter().enumerate() {
                ui::set_search_chip_state(ch, false, s.tray_focus && i == s.tray_chip_idx);
            }
        }
        TrayWidget::Segmented {
            control,
            choices,
            chips,
        } => {
            let active_idx = read_choice_index(control.target, choices).unwrap_or(0);
            for (i, ch) in chips.iter().enumerate() {
                ui::set_search_chip_state(
                    ch,
                    i == active_idx,
                    s.tray_focus && i == s.tray_chip_idx,
                );
            }
        }
        _ => {}
    }
}

// ── Quiet Contextual Footer (Fixed Widget Pool) ──────────────────────────────

fn sync_footer(inner: &Rc<SearchSheetInner>) {
    let s = inner.state.borrow();
    if s.alt_held {
        ui::set_search_footer_hints(&inner.card, &[("Alt+1–9", "Direct fire")], "Alt held");
        return;
    }

    let count_str = match s.items.len() {
        0 => String::new(),
        1 => "1 result".to_string(),
        n => format!("{n} results"),
    };

    if s.tray_focus {
        match &s.tray {
            TrayWidget::Inhibitor { .. } => {
                let chip_name = INHIBITOR_DURATIONS
                    .get(s.tray_chip_idx)
                    .map_or("Apply", |(l, _)| *l);
                let apply_lbl = format!("Apply {chip_name}");
                ui::set_search_footer_hints(
                    &inner.card,
                    &[
                        ("↵", apply_lbl.as_str()),
                        ("←/→", "Duration"),
                        ("Esc", "Back"),
                    ],
                    &count_str,
                );
            }
            TrayWidget::AppWindows { .. } => {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[
                        ("↵", "Focus window"),
                        ("←/→", "Pick window"),
                        ("Esc", "Back"),
                    ],
                    &count_str,
                );
            }
            TrayWidget::Slider { .. } => {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[("←/→", "Adjust"), ("⇧←/→", "Coarse"), ("Esc", "Back")],
                    &count_str,
                );
            }
            TrayWidget::Segmented { .. } => {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[("←/→", "Select"), ("⇧↵", "Open Settings"), ("Esc", "Back")],
                    &count_str,
                );
            }
            _ => {}
        }
        return;
    }

    let Some(item) = s.items.get(s.selected) else {
        ui::set_search_footer_hints(&inner.card, &[], &count_str);
        return;
    };

    if item.provider == WINDOW_PROVIDER {
        ui::set_search_footer_hints(
            &inner.card,
            &[("↵", "Focus window"), ("Tab", "CinemaScope")],
            &count_str,
        );
    } else if item.provider == "desktopapplications" {
        if swaypplet_launcher::open_window_count(item, &s.open_apps) > 0 {
            ui::set_search_footer_hints(
                &inner.card,
                &[
                    ("↵", "Launch new"),
                    ("Tab", "CinemaScope"),
                    ("→", "Pick window"),
                ],
                &count_str,
            );
        } else {
            ui::set_search_footer_hints(&inner.card, &[("↵", "Launch")], &count_str);
        }
    } else if item.provider == sources::ACTION {
        if inhibitor_label_for(&item.identifier).is_some() {
            ui::set_search_footer_hints(
                &inner.card,
                &[("↵", "Toggle"), ("→", "Pick duration")],
                &count_str,
            );
        } else if item.identifier == "tile:Night Light" {
            ui::set_search_footer_hints(
                &inner.card,
                &[("↵", "Toggle"), ("→", "Warmth")],
                &count_str,
            );
        } else if is_destructive_action(&item.identifier) {
            if (inner.host.is_armed)(&item.identifier) {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[("↵", "Confirm now"), ("Esc", "Disarm")],
                    &count_str,
                );
            } else {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[("↵ ×2", "Confirm"), ("Esc", "Cancel")],
                    &count_str,
                );
            }
        } else if (inner.host.switch_state)(&item.identifier).is_some() {
            ui::set_search_footer_hints(&inner.card, &[("↵", "Toggle")], &count_str);
        } else {
            ui::set_search_footer_hints(&inner.card, &[("↵", "Run")], &count_str);
        }
    } else if item.provider == sources::SETTING {
        if let Some((_, entry)) = search::entry_for_id(&item.identifier)
            && let Some(ctrl) = entry.control
        {
            match ctrl.kind {
                ControlKind::Toggle => {
                    ui::set_search_footer_hints(
                        &inner.card,
                        &[("↵", "Toggle in place"), ("⇧↵", "Open Settings")],
                        &count_str,
                    );
                }
                ControlKind::Segmented { choices } if is_compact_segmented(choices) => {
                    ui::set_search_footer_hints(
                        &inner.card,
                        &[("↵", "Cycle"), ("⇧↵", "Open Settings")],
                        &count_str,
                    );
                }
                ControlKind::Slider { .. } => {
                    ui::set_search_footer_hints(
                        &inner.card,
                        &[("→", "Scrub live"), ("⇧↵", "Open Settings")],
                        &count_str,
                    );
                }
                ControlKind::Segmented { .. } => {
                    ui::set_search_footer_hints(
                        &inner.card,
                        &[("→", "Pick choice"), ("⇧↵", "Open Settings")],
                        &count_str,
                    );
                }
            }
        } else {
            ui::set_search_footer_hints(&inner.card, &[("↵", "Open Settings")], &count_str);
        }
    } else if item.provider == "clipboard" {
        ui::set_search_footer_hints(
            &inner.card,
            &[("↵", "Copy again"), (":clip", "History")],
            &count_str,
        );
    } else if item.provider == sources::PAGE {
        ui::set_search_footer_hints(&inner.card, &[("↵", "Open page")], &count_str);
    } else {
        ui::set_search_footer_hints(&inner.card, &[("↵", "Open")], &count_str);
    }
}

// ── Inline Control Editing & Store Sync ──────────────────────────────────────

fn apply_bool_edit(inner: &Rc<SearchSheetInner>, target: ControlTarget, val: bool) {
    if let ControlTarget::Store(key) = target {
        if let Err(err) = store::set_key(key, serde_json::Value::Bool(val)) {
            log::warn!("search_sheet: failed to set `{key}`: {err}");
        }
        sync_controls_from_store(inner);
    }
}

fn apply_choice_edit(inner: &Rc<SearchSheetInner>, target: ControlTarget, val: &'static str) {
    if let ControlTarget::Store(key) = target {
        if let Err(err) = store::set_key(key, serde_json::Value::String(val.to_string())) {
            log::warn!("search_sheet: failed to set `{key}`: {err}");
        }
        sync_controls_from_store(inner);
    }
}

fn apply_numeric_edit(inner: &Rc<SearchSheetInner>, target: ControlTarget, val: f64) {
    match target {
        ControlTarget::Store(key) => {
            let json = store_numeric_value(key, val);
            if key == "night_light.night_k" {
                inner.preview.borrow_mut().apply_store_value(key, json);
            } else if let Err(err) = store::set_key(key, json) {
                log::warn!("search_sheet: failed to set `{key}`: {err}");
            }
        }
        ControlTarget::Glass(field) => {
            inner.preview.borrow_mut().apply_glass_value(field, val);
        }
    }
    sync_controls_from_store(inner);
}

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

fn format_inline_control_value(ctrl: InlineControl, guard: &PreviewGuard) -> String {
    match ctrl.kind {
        ControlKind::Toggle => {
            if read_bool(ctrl.target) {
                "On".to_string()
            } else {
                "Off".to_string()
            }
        }
        ControlKind::Slider { decimals, unit, .. } => {
            let v = read_numeric(ctrl.target, guard);
            grading::format_slider_value(v, decimals, unit)
        }
        ControlKind::Segmented { choices } => {
            let idx = read_choice_index(ctrl.target, choices).unwrap_or(0);
            choices.get(idx).map_or("", |c| c.label).to_string()
        }
    }
}

fn sync_controls_from_store(inner: &Rc<SearchSheetInner>) {
    if inner.syncing.replace(true) {
        return;
    }
    let preview = inner.preview.borrow();
    let s = inner.state.borrow();
    for row in &s.rows {
        match &row.control {
            Some(RowControl::SettingToggle { target, switch }) => {
                let on = read_bool(*target);
                if switch.is_active() != on {
                    switch.set_active(on);
                }
            }
            Some(RowControl::SettingSegmented {
                target,
                choices,
                buttons,
            }) => {
                let active_idx = read_choice_index(*target, choices).unwrap_or(0);
                ui::set_grading_segment_active(buttons, active_idx);
            }
            Some(RowControl::SettingValueBadge { control, pill }) => {
                let val_str = format_inline_control_value(*control, &preview);
                let tone = if matches!(control.kind, ControlKind::Slider { .. }) {
                    SearchPillTone::Accent
                } else {
                    SearchPillTone::Neutral
                };
                ui::set_search_pill(pill, &val_str, tone);
            }
            Some(RowControl::QuickSwitch {
                id,
                switch,
                medallion,
            }) => {
                if let Some((on, _, _)) = (inner.host.switch_state)(id) {
                    if switch.is_active() != on {
                        switch.set_active(on);
                    }
                    ui::set_search_medallion_tone(
                        medallion,
                        if on {
                            MedallionTone::Active
                        } else {
                            MedallionTone::Neutral
                        },
                    );
                }
            }
            None => {}
        }
    }
    match &s.tray {
        TrayWidget::Slider {
            control,
            scale,
            value_pill,
            decimals,
            unit,
            ..
        } => {
            let val = read_numeric(control.target, &preview);
            if (scale.value() - val).abs() > 1e-6 {
                scale.set_value(val);
            }
            ui::set_search_pill(
                value_pill,
                &grading::format_slider_value(val, *decimals, unit),
                SearchPillTone::Accent,
            );
        }
        TrayWidget::Segmented {
            control,
            choices,
            chips,
        } => {
            let active_idx = read_choice_index(control.target, choices).unwrap_or(0);
            for (i, ch) in chips.iter().enumerate() {
                ui::set_search_chip_state(
                    ch,
                    i == active_idx,
                    s.tray_focus && i == s.tray_chip_idx,
                );
            }
        }
        _ => {}
    }
    inner.syncing.set(false);
}

// ── Content-Fitted Height Budget ─────────────────────────────────────────────

/// Clamp the list scroller's `max_content_height` so the total Search slab
/// wraps its actual rows + visible tray + visible footer tightly without ever
/// exceeding `g.search_slab.height` (`min(480.0, h - slab_y - bottom_pad)`).
fn update_scroller_budget(inner: &Rc<SearchSheetInner>) {
    let g = inner.state.borrow().geom;
    let max_slab_h = g.search_slab.height.round() as i32;
    let width = (g.search_slab.width.round() as i32 - swaypplet_tokens::space(3) * 2).max(200);

    let pad_and_gaps = swaypplet_tokens::space(3) * 2 + swaypplet_tokens::space(2) * 2 + 4;
    let mut chrome = pad_and_gaps;

    if inner.card.notice.is_visible() {
        let (_, nat, _, _) = inner
            .card
            .notice
            .measure(gtk4::Orientation::Vertical, width);
        chrome += nat.max(24) + swaypplet_tokens::space(2);
    }
    if inner.card.tray.is_visible() {
        let (_, nat, _, _) = inner.card.tray.measure(gtk4::Orientation::Vertical, width);
        chrome += nat.max(56) + swaypplet_tokens::space(2);
    }
    if inner.card.footer.is_visible() {
        let (_, nat, _, _) = inner
            .card
            .footer
            .measure(gtk4::Orientation::Vertical, width);
        chrome += nat.max(24) + swaypplet_tokens::space(2);
    }

    let max_list_h = (max_slab_h - chrome).max(64);
    inner.glide.budget.set(max_list_h);
    if !inner.glide.is_running() && inner.card.scroller.max_content_height() != max_list_h {
        inner.card.scroller.set_max_content_height(max_list_h);
    }
}

// ── List height glide ────────────────────────────────────────────────────────

/// The result list's height eased from one result set to the next over the
/// `EXPAND` token, instead of snapping. While it runs the scroller is held
/// at exactly the drawn height (min = max content height); at the end it
/// goes back to wrapping its rows under [`update_scroller_budget`]'s cap. A
/// new result set mid-way starts from the height on screen.
#[derive(Default)]
struct ListGlide {
    shown: Rc<Cell<f64>>,
    run: Rc<RefCell<Option<anim::Frames>>>,
    budget: Rc<Cell<i32>>,
}

impl ListGlide {
    fn is_running(&self) -> bool {
        self.run.borrow().is_some()
    }

    /// The list's height on screen now.
    fn shown_height(&self, inner: &SearchSheetInner) -> f64 {
        if self.is_running() {
            self.shown.get()
        } else {
            f64::from(inner.card.scroller.height())
        }
    }

    /// Stop where it is and let the list wrap its rows again.
    fn stop(&self, inner: &SearchSheetInner) {
        if let Some(run) = self.run.borrow_mut().take() {
            run.cancel();
        }
        release_height(&inner.card.scroller, self.budget.get());
    }

    /// Ease from `from` to the height the list's rows now want.
    fn to_content(&self, inner: &SearchSheetInner, from: f64) {
        if let Some(run) = self.run.borrow_mut().take() {
            run.cancel();
        }
        let scroller = inner.card.scroller.clone();
        let budget = self.budget.get();
        let width = inner.card.list.width();
        let (_, natural, _, _) = inner.card.list.measure(
            gtk4::Orientation::Vertical,
            if width > 0 { width } else { -1 },
        );
        let target = f64::from(natural.min(budget).max(0));
        // Nothing drawn yet (the slab is arriving), or no change: wrap now.
        if !scroller.is_mapped() || from <= 0.0 || (from - target).abs() < 1.0 {
            release_height(&scroller, budget);
            return;
        }
        if !anim::animations_enabled() {
            release_height(&scroller, budget);
            return;
        }
        self.shown.set(from);
        hold_height(&scroller, from);
        let frame = {
            let (shown, scroller) = (self.shown.clone(), scroller.clone());
            move |t: f64| {
                let h = from + (target - from) * anim::standard(t);
                shown.set(h);
                hold_height(&scroller, h);
            }
        };
        let done = {
            let (run, budget, scroller) = (self.run.clone(), self.budget.clone(), scroller.clone());
            move || {
                run.borrow_mut().take();
                release_height(&scroller, budget.get());
            }
        };
        if let Some(run) =
            anim::Frames::start(anim::ms(swaypplet_tokens::motion::EXPAND), frame, done)
        {
            *self.run.borrow_mut() = Some(run);
        } else {
            release_height(&scroller, budget);
        }
    }
}

/// Hold the scroller at exactly `h` px. GTK refuses a min above the max, so
/// the bound that moves away from the other goes first.
fn hold_height(scroller: &gtk4::ScrolledWindow, h: f64) {
    let h = h.round() as i32;
    if h > scroller.max_content_height() {
        scroller.set_max_content_height(h);
        scroller.set_min_content_height(h);
    } else {
        scroller.set_min_content_height(h);
        scroller.set_max_content_height(h);
    }
}

/// Let the scroller wrap its rows again, up to `budget`.
fn release_height(scroller: &gtk4::ScrolledWindow, budget: i32) {
    scroller.set_min_content_height(-1);
    if budget > 0 {
        scroller.set_max_content_height(budget);
    }
}

// ── Pointer Hover & Scrolling ────────────────────────────────────────────────

fn on_pointer_motion(inner: &Rc<SearchSheetInner>, x: f64, y: f64) {
    // Travel is measured where the pointer is on screen, not in the list:
    // a list scrolled by the keyboard moves under a still pointer.
    let at = viewport_point(&inner.card.list, &inner.card.scroller, x, y);
    let changed = {
        let mut s = inner.state.borrow_mut();
        let Some(from) = s.pointer.replace(at) else {
            return;
        };
        if !s.pointer_live {
            if !moved_enough(from, at) {
                s.pointer = Some(from);
                return;
            }
            s.pointer_live = true;
        }
        let list = &inner.card.list;
        let hit = s.rows.iter().enumerate().find_map(|(i, row)| {
            let b = row.root.compute_bounds(list)?;
            (f64::from(b.y()) <= y && y < f64::from(b.y() + b.height())).then_some(i)
        });
        let Some(index) = hit else {
            return;
        };
        if s.selected == index {
            return;
        }
        s.selected = index;
        s.tray_focus = false;
        true
    };

    if changed {
        sync_selection_and_tray(inner, false);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_slop_blocks_resting_and_sub_2px_wobble() {
        assert!(!moved_enough((100.0, 200.0), (100.0, 200.0)));
        assert!(!moved_enough((100.0, 200.0), (101.0, 201.0))); // sqrt(2) < 2.0
        assert!(!moved_enough((100.0, 200.0), (102.0, 200.0))); // == 2.0
        assert!(moved_enough((100.0, 200.0), (102.1, 200.0))); // > 2.0
    }

    #[test]
    fn parse_color_handles_hex_and_rgb_and_rejects_prose() {
        assert_eq!(parse_color("#689d6a"), Some((104, 157, 106)));
        assert_eq!(parse_color("  #abc  "), Some((170, 187, 204)));
        assert_eq!(parse_color("#689d6aff"), Some((104, 157, 106)));
        assert_eq!(parse_color("rgb(104, 157, 106)"), Some((104, 157, 106)));
        assert_eq!(parse_color("rgba(255, 0, 128, 0.5)"), Some((255, 0, 128)));
        assert_eq!(parse_color("rgb(10 20 30)"), Some((10, 20, 30)));
        assert_eq!(parse_color("SELECT #689d6a FROM t"), None);
        assert_eq!(parse_color("#689d6a\n#ffffff"), None);
        assert_eq!(parse_color("rgb(300, 0, 0)"), None);
    }

    #[test]
    fn rgb_to_hsl_matches_gruvbox_aqua() {
        assert_eq!(rgb_to_hsl(104, 157, 106), (122, 21, 51));
        assert_eq!(rgb_to_hsl(0, 0, 0), (0, 0, 0));
        assert_eq!(rgb_to_hsl(255, 255, 255), (0, 0, 100));
    }

    #[test]
    fn compact_segmented_accepts_three_short_choices_and_rejects_four() {
        const THREE: &[Choice] = &[
            Choice::new("Short", "short"),
            Choice::new("Normal", "normal"),
            Choice::new("Long", "long"),
        ];
        const FOUR: &[Choice] = &[
            Choice::new("Top R", "top_right"),
            Choice::new("Top L", "top_left"),
            Choice::new("Bot R", "bottom_right"),
            Choice::new("Bot L", "bottom_left"),
        ];
        assert!(is_compact_segmented(THREE));
        assert!(!is_compact_segmented(FOUR));
    }

    #[test]
    fn format_store_badge_formats_durations_and_percentages() {
        assert_eq!(
            format_store_badge("idle.suspend_after_s", &serde_json::json!(1200)),
            Some("20 min".into())
        );
        assert_eq!(
            format_store_badge("idle.lock_after_s", &serde_json::json!(0)),
            Some("Off".into())
        );
        assert_eq!(
            format_store_badge("idle.dim_level", &serde_json::json!(25)),
            Some("25%".into())
        );
        assert_eq!(
            format_store_badge("look.wallpaper", &serde_json::json!("/home/u/wall.jpg")),
            None
        );
    }

    #[test]
    fn format_open_windows_warning_summarizes_counts() {
        assert_eq!(
            format_open_windows_warning(&[]),
            "No open windows will close"
        );
        assert_eq!(
            format_open_windows_warning(&[
                ("Firefox".into(), 3),
                ("Ghostty".into(), 2),
                ("Fyr".into(), 1),
            ]),
            "⚠ 6 open windows will close: Firefox (3), Ghostty (2), Fyr (1)"
        );
    }
}
