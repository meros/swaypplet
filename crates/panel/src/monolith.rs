//! Braun Calculator Monolith controller (Aperture Phase V3, Phase 4).
//!
//! Backed by:
//! - Instant local `swaypplet_launcher::eval_calc` (`0 ms`, zero IPC/daemon).
//! - Async elephant `"calc"` fallback for unit and FX conversions (e.g.
//!   `=120 usd to sek`, `=5 km in miles`).
//! - Tabular display tokens (`--type-display` / `--type-display-sm`, `tnum`),
//!   recent calculation tape (`Alt+1..5` recall + `↑`/`↓` Focus Reticle), and
//!   `Enter` clipboard copy toast (`"✓ Copied"`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;

use swaypplet_base::spawn::Timeout;
use swaypplet_launcher::{SearchSnapshot, elephant::SearchResult};
use swaypplet_ui::ui::{
    self, MonolithCard, MonolithTapeChip, Reticle, ReticleRadius, SpatialStage,
};

use crate::phase::StageGeometry;

/// Maximum number of recent calculations shown in the tape strip.
const MAX_TAPE: usize = 5;

/// How long the `"✓ Copied"` clipboard toast stays illuminated before
/// returning to `"↵ Copy"`.
const COPY_TOAST_MS: u64 = 1400;

/// Character threshold above which the monumental answer steps down from
/// `--type-display` (`36 px`) to `--type-display-sm` (`28 px`).
const COMPACT_ANSWER_CHARS: usize = 13;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TapeEntry {
    pub expr: String,
    pub answer: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LiveAnswer {
    expr: String,
    display: String,
    copy_text: String,
    source: &'static str,
}

// Session-scoped calculation tape (plain Strings only, zero GTK widget refs).
thread_local! {
    static CALC_TAPE: RefCell<Vec<TapeEntry>> = const { RefCell::new(Vec::new()) };
}

fn push_tape(expr: &str, answer: &str) {
    let expr = expr.trim();
    let answer = answer.trim();
    if expr.is_empty() || answer.is_empty() {
        return;
    }
    CALC_TAPE.with(|cell| {
        let mut tape = cell.borrow_mut();
        tape.retain(|e| !(e.expr == expr && e.answer == answer));
        tape.insert(
            0,
            TapeEntry {
                expr: expr.to_string(),
                answer: answer.to_string(),
            },
        );
        tape.truncate(MAX_TAPE);
    });
}

fn read_tape() -> Vec<TapeEntry> {
    CALC_TAPE.with(|cell| cell.borrow().clone())
}

#[cfg(test)]
fn clear_tape_for_test() {
    CALC_TAPE.with(|cell| cell.borrow_mut().clear());
}

/// Extract the clean calculator expression from a query (`=2*21` or `2*21`).
pub fn extract_expr(query: &str) -> &str {
    let trimmed = query.trim();
    trimmed.strip_prefix('=').map(str::trim).unwrap_or(trimmed)
}

/// Format an arithmetic expression with subtle typographic operators for the
/// Braun display caption (`*` -> `×`, `/` -> `÷`).
pub fn pretty_expr(expr: &str) -> String {
    expr.replace('*', "×").replace('/', "÷")
}

/// Extract an async elephant `calc` provider answer from `results`, if present.
pub fn find_elephant_calc(
    results: &[SearchResult],
    expr: &str,
) -> Option<(String, String, String)> {
    let hit = results
        .iter()
        .find(|r| r.provider == "calc" || r.provider == "calculator")?;
    let raw = hit.text.trim();
    let display = raw.strip_prefix('=').map(str::trim).unwrap_or(raw);
    if display.is_empty() {
        return None;
    }
    let caption = if !hit.subtext.trim().is_empty() {
        hit.subtext.trim().to_string()
    } else {
        expr.to_string()
    };
    Some((caption, display.to_string(), display.to_string()))
}

struct MonolithInner {
    card: MonolithCard,
    stage: glib::WeakRef<SpatialStage>,
    entry: glib::WeakRef<gtk4::SearchEntry>,
    reticle: Reticle,
    visible: Cell<bool>,
    live: RefCell<Option<LiveAnswer>>,
    /// `0` = live display answer; `1..=chips.len()` = recent tape chip.
    selected: Cell<usize>,
    chips: RefCell<Vec<MonolithTapeChip>>,
    tape_entries: RefCell<Vec<TapeEntry>>,
    toast_timer: Timeout,
    reticle_snap: Timeout,
}

/// Controller for `Phase::Monolith` (centered Braun Calculator).
#[derive(Clone)]
pub struct Monolith {
    inner: Rc<MonolithInner>,
}

impl Monolith {
    pub fn new(stage: &SpatialStage, entry: &gtk4::SearchEntry, reticle: Reticle) -> Self {
        let card = ui::monolith_card();
        let inner = Rc::new(MonolithInner {
            card: card.clone(),
            stage: stage.downgrade(),
            entry: entry.downgrade(),
            reticle,
            visible: Cell::new(false),
            live: RefCell::new(None),
            selected: Cell::new(0),
            chips: RefCell::new(Vec::new()),
            tape_entries: RefCell::new(Vec::new()),
            toast_timer: Timeout::new(),
            reticle_snap: Timeout::new(),
        });

        let weak = Rc::downgrade(&inner);
        card.copy_btn.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                Monolith { inner }.copy_active();
            }
        });

        card.root.set_visible(false);
        let monolith = Self { inner };
        monolith.rebuild_tape();
        monolith
    }

    /// Mount the Monolith slab on `SpatialStage`.
    pub fn mount(&self, stage: &SpatialStage, initial: StageGeometry) {
        stage.add(&self.inner.card.root, initial.monolith_slab);
    }

    /// Show or hide the Monolith slab with spring animation and zero overlap.
    pub fn set_visible(&self, visible: bool, geom: StageGeometry, animate: bool, from_vf_y: f64) {
        let was_visible = self.inner.visible.replace(visible);
        if !visible {
            if !was_visible {
                return;
            }
            self.inner.toast_timer.cancel();
            self.inner.reticle_snap.cancel();
            ui::set_monolith_copied(&self.inner.card, false);
            self.inner.card.root.set_visible(false);
            return;
        }

        let Some(stage) = self.inner.stage.upgrade() else {
            return;
        };
        if !was_visible {
            self.inner.reticle.hide();
            self.rebuild_tape();
            if animate {
                stage.set_pose(&self.inner.card.root, geom.enter_monolith(from_vf_y));
            }
        }
        self.inner.card.root.set_visible(true);
        if animate {
            stage.animate_to(&self.inner.card.root, geom.monolith_slab);
            self.schedule_reticle_after_settle();
        } else {
            stage.set_pose(&self.inner.card.root, geom.monolith_slab);
            self.sync_reticle(false);
        }
    }

    /// Update the Monolith display from a `SearchSnapshot` (0 ms local pass or
    /// async elephant `calc` answer).
    pub fn update(&self, snap: &SearchSnapshot) {
        let expr = extract_expr(&snap.query);
        self.inner.selected.set(0);

        if expr.is_empty() {
            *self.inner.live.borrow_mut() = None;
            self.inner.card.expr.set_label("Calculator");
            self.inner.card.source.set_label("Local · 0 ms");
            self.inner.card.answer.set_label("0");
            ui::set_monolith_compact(&self.inner.card, false);
            ui::set_monolith_muted(&self.inner.card, true);
            self.update_selection_visuals();
            return;
        }

        // 1. Instant local arithmetic (`0 ms`).
        if let Some(formatted) = swaypplet_launcher::eval_calc(expr) {
            let caption = pretty_expr(expr);
            let compact = formatted.chars().count() > COMPACT_ANSWER_CHARS;
            self.inner.card.expr.set_label(&caption);
            self.inner.card.source.set_label("Local · 0 ms");
            self.inner.card.answer.set_label(&formatted);
            ui::set_monolith_compact(&self.inner.card, compact);
            ui::set_monolith_muted(&self.inner.card, false);
            *self.inner.live.borrow_mut() = Some(LiveAnswer {
                expr: expr.to_string(),
                display: formatted.clone(),
                copy_text: formatted,
                source: "Local · 0 ms",
            });
            self.update_selection_visuals();
            return;
        }

        // 2. Async elephant `calc` conversion (units / FX).
        if let Some((caption, display, copy_text)) = find_elephant_calc(&snap.results, expr) {
            let compact = display.chars().count() > COMPACT_ANSWER_CHARS;
            self.inner.card.expr.set_label(&caption);
            self.inner.card.source.set_label("Units · FX");
            self.inner.card.answer.set_label(&display);
            ui::set_monolith_compact(&self.inner.card, compact);
            ui::set_monolith_muted(&self.inner.card, false);
            *self.inner.live.borrow_mut() = Some(LiveAnswer {
                expr: expr.to_string(),
                display,
                copy_text,
                source: "Units · FX",
            });
            self.update_selection_visuals();
            return;
        }

        // 3. Pending async conversion vs. no match.
        *self.inner.live.borrow_mut() = None;
        self.inner.card.expr.set_label(&pretty_expr(expr));
        if snap.is_local_pass {
            self.inner.card.source.set_label("Converting…");
            self.inner.card.answer.set_label("…");
        } else {
            self.inner.card.source.set_label(if snap.notice.is_some() {
                "Offline"
            } else {
                "Units · FX"
            });
            self.inner.card.answer.set_label("—");
        }
        ui::set_monolith_compact(&self.inner.card, false);
        ui::set_monolith_muted(&self.inner.card, true);
        self.update_selection_visuals();
    }

    /// Step selection between `0` (live display) and `1..=tape.len()` (recent
    /// tape chips) using `↑`/`↓`.
    pub fn step(&self, delta: i32) {
        let max_idx = self.inner.tape_entries.borrow().len();
        let cur = self.inner.selected.get();
        let next = if delta < 0 {
            cur.saturating_sub((-delta) as usize)
        } else {
            (cur + delta as usize).min(max_idx)
        };
        if next != cur {
            self.inner.selected.set(next);
            self.update_selection_visuals();
        }
    }

    /// Copy the currently selected answer (live answer or selected tape chip)
    /// to the clipboard, append to the recent calculation tape, and show the
    /// `"✓ Copied"` toast. Returns `true` when something was copied.
    pub fn copy_active(&self) -> bool {
        let sel = self.inner.selected.get();
        let copy_value = if sel == 0 {
            let live = self.inner.live.borrow().clone();
            match live {
                Some(ans) => {
                    push_tape(&ans.expr, &ans.display);
                    self.rebuild_tape();
                    Some(ans.copy_text)
                }
                None => None,
            }
        } else {
            self.inner
                .tape_entries
                .borrow()
                .get(sel - 1)
                .map(|e| e.answer.clone())
        };

        let Some(text) = copy_value else {
            return false;
        };

        if let Some(display) = gtk4::gdk::Display::default() {
            display.clipboard().set_text(&text);
        }
        self.show_copied_toast();
        true
    }

    /// Recall tape chip `idx` (`0..MAX_TAPE`, mapped from `Alt+1..5` or click)
    /// back into `#viewfinder` as `={expr}`.
    pub fn recall_index(&self, idx: usize) -> bool {
        let Some(entry_data) = self.inner.tape_entries.borrow().get(idx).cloned() else {
            return false;
        };
        let Some(entry) = self.inner.entry.upgrade() else {
            return false;
        };
        entry.set_text(&format!("={}", entry_data.expr));
        entry.set_position(-1);
        entry.grab_focus();
        true
    }

    /// Recall the currently highlighted tape chip if a tape chip is selected
    /// (`Tab` in Monolith).
    pub fn recall_selected(&self) -> bool {
        let sel = self.inner.selected.get();
        if sel == 0 {
            return false;
        }
        self.recall_index(sel - 1)
    }

    /// Illuminate `Alt+1..5` tape keycap hints while `Alt` is held.
    pub fn set_alt_hints(&self, held: bool) {
        ui::set_alt_hints(&self.inner.card.root, held);
    }

    /// Clear transient timers and selection on Helm open / hide / drop.
    pub fn reset(&self) {
        self.inner.toast_timer.cancel();
        self.inner.reticle_snap.cancel();
        self.inner.selected.set(0);
        *self.inner.live.borrow_mut() = None;
        ui::set_monolith_copied(&self.inner.card, false);
        self.set_alt_hints(false);
    }

    fn show_copied_toast(&self) {
        ui::set_monolith_copied(&self.inner.card, true);
        let weak = Rc::downgrade(&self.inner);
        self.inner
            .toast_timer
            .arm(Duration::from_millis(COPY_TOAST_MS), move || {
                if let Some(inner) = weak.upgrade() {
                    ui::set_monolith_copied(&inner.card, false);
                }
            });
    }

    fn rebuild_tape(&self) {
        ui::clear_children(&self.inner.card.tape_list);
        self.inner.chips.borrow_mut().clear();

        let entries = read_tape();
        *self.inner.tape_entries.borrow_mut() = entries.clone();

        if entries.is_empty() {
            let empty = ui::text(
                "Press Enter to copy & pin to recent tape",
                ui::Text::Caption,
                ui::Tone::Faint,
            );
            empty.set_xalign(0.0);
            self.inner.card.tape_list.append(&empty);
            self.inner.selected.set(0);
            self.update_selection_visuals();
            return;
        }

        let mut chips = Vec::with_capacity(entries.len());
        for (idx, item) in entries.iter().enumerate() {
            let chip = ui::monolith_tape_chip(
                idx + 1,
                &pretty_expr(&item.expr),
                &format!("= {}", item.answer),
            );
            let click = gtk4::GestureClick::new();
            let weak = Rc::downgrade(&self.inner);
            click.connect_released(move |_, _, _, _| {
                if let Some(inner) = weak.upgrade() {
                    Monolith { inner }.recall_index(idx);
                }
            });
            chip.root.add_controller(click);
            self.inner.card.tape_list.append(&chip.root);
            chips.push(chip);
        }
        *self.inner.chips.borrow_mut() = chips;
        if self.inner.selected.get() > entries.len() {
            self.inner.selected.set(0);
        }
        self.update_selection_visuals();
    }

    fn update_selection_visuals(&self) {
        let sel = self.inner.selected.get();
        let chips = self.inner.chips.borrow();
        for (i, chip) in chips.iter().enumerate() {
            ui::set_monolith_chip_active(chip, sel == i + 1);
        }
        drop(chips);
        if !self.inner.reticle_snap.is_armed() {
            self.sync_reticle(true);
        }
    }

    fn sync_reticle(&self, animate: bool) {
        if !self.inner.visible.get() {
            return;
        }
        let Some(stage) = self.inner.stage.upgrade() else {
            return;
        };
        let sel = self.inner.selected.get();
        let target: Option<gtk4::Widget> = if sel == 0 {
            self.inner.reticle.set_radius(ReticleRadius::Tile);
            Some(self.inner.card.screen.clone().upcast())
        } else if let Some(chip) = self.inner.chips.borrow().get(sel - 1) {
            self.inner.reticle.set_radius(ReticleRadius::Nested);
            Some(chip.root.clone().upcast())
        } else {
            None
        };
        let Some(target) = target else {
            self.inner.reticle.hide();
            return;
        };
        let Some(bounds) = target.compute_bounds(&stage) else {
            self.inner.reticle.hide();
            return;
        };
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            self.inner.reticle.hide();
            return;
        }
        let pose = ui::Pose::rect(
            f64::from(bounds.x()),
            f64::from(bounds.y()),
            f64::from(bounds.width()),
            f64::from(bounds.height()),
        );
        if animate {
            self.inner.reticle.aim_at(&stage, pose);
        } else {
            self.inner.reticle.snap_to(&stage, pose);
        }
    }

    fn schedule_reticle_after_settle(&self) {
        let weak = Rc::downgrade(&self.inner);
        let wait_ms =
            (swaypplet_ui::anim::ms(swaypplet_tokens::motion::ENTER) as u64).saturating_add(120);
        self.inner
            .reticle_snap
            .arm(Duration::from_millis(wait_ms), move || {
                if let Some(inner) = weak.upgrade() {
                    Monolith { inner }.sync_reticle(false);
                }
            });
    }

    #[cfg(test)]
    pub fn answer_text_for_test(&self) -> String {
        self.inner.card.answer.label().to_string()
    }

    #[cfg(test)]
    pub fn is_copied_toast_visible_for_test(&self) -> bool {
        self.inner.card.copy_btn.has_css_class("copied")
    }

    #[cfg(test)]
    pub fn tape_len_for_test(&self) -> usize {
        self.inner.tape_entries.borrow().len()
    }

    #[cfg(test)]
    pub fn source_text_for_test(&self) -> String {
        self.inner.card.source.label().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_prettifies_expressions() {
        assert_eq!(extract_expr("=2*21"), "2*21");
        assert_eq!(extract_expr(" = sqrt(16) "), "sqrt(16)");
        assert_eq!(extract_expr("120 usd to sek"), "120 usd to sek");
        assert_eq!(pretty_expr("2*21/3"), "2×21÷3");
    }

    #[test]
    fn finds_elephant_calc_unit_and_fx_results() {
        let rows = vec![SearchResult {
            identifier: "1285.40 SEK".into(),
            text: "= 1285.40 SEK".into(),
            subtext: "120 USD → SEK".into(),
            icon: String::new(),
            provider: "calc".into(),
            score: 100,
            actions: vec!["copy".into()],
        }];
        let hit = find_elephant_calc(&rows, "120 usd to sek").expect("calc hit");
        assert_eq!(hit.0, "120 USD → SEK");
        assert_eq!(hit.1, "1285.40 SEK");
        assert_eq!(hit.2, "1285.40 SEK");
    }

    #[test]
    fn tape_deduplicates_and_caps_at_max_entries() {
        clear_tape_for_test();
        for i in 1..=7 {
            push_tape(&format!("{i}+{i}"), &format!("{}", i * 2));
        }
        let tape = read_tape();
        assert_eq!(tape.len(), MAX_TAPE);
        assert_eq!(tape[0].expr, "7+7");
        // Re-copying an existing item moves it to the top without duplication.
        push_tape("5+5", "10");
        let tape = read_tape();
        assert_eq!(tape.len(), MAX_TAPE);
        assert_eq!(tape[0].expr, "5+5");
        clear_tape_for_test();
    }
}
