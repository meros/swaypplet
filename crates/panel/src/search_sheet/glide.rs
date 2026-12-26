//! How the list moves: its height, the scroll to the chosen row, and when the
//! pointer may choose.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;

use posture_ui::anim;
use posture_ui::ui;

use super::SearchSheetInner;
use super::tray::sync_selection_and_tray;

/// Minimum pointer travel (px) after a list rebuild before hover may steal
/// keyboard selection.
pub const POINTER_SLOP: f64 = 2.0;

/// Scroll margin so the selected row never sits flush against the edge fade.
const SCROLL_MARGIN: f64 = ui::SCROLL_FADE as f64;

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

/// Clamp the list scroller's `max_content_height` so the total Search slab
/// wraps its actual rows + visible tray + visible footer tightly without ever
/// exceeding `g.search_slab.height` (`min(480.0, h - slab_y - bottom_pad)`).
pub(super) fn update_scroller_budget(inner: &Rc<SearchSheetInner>) {
    let g = inner.state.borrow().geom;
    let max_slab_h = g.search_slab.height.round() as i32;
    let width = (g.search_slab.width.round() as i32 - posture_tokens::space(3) * 2).max(200);

    let pad_and_gaps = posture_tokens::space(3) * 2 + posture_tokens::space(2) * 2 + 4;
    let mut chrome = pad_and_gaps;

    if inner.card.notice.is_visible() {
        let (_, nat, _, _) = inner
            .card
            .notice
            .measure(gtk4::Orientation::Vertical, width);
        chrome += nat.max(24) + posture_tokens::space(2);
    }
    if inner.card.tray.is_visible() {
        let (_, nat, _, _) = inner.card.tray.measure(gtk4::Orientation::Vertical, width);
        chrome += nat.max(56) + posture_tokens::space(2);
    }
    if inner.card.footer.is_visible() {
        let (_, nat, _, _) = inner
            .card
            .footer
            .measure(gtk4::Orientation::Vertical, width);
        chrome += nat.max(24) + posture_tokens::space(2);
    }

    let max_list_h = (max_slab_h - chrome).max(64);
    inner.glide.budget.set(max_list_h);
    if !inner.glide.is_running() && inner.card.scroller.max_content_height() != max_list_h {
        inner.card.scroller.set_max_content_height(max_list_h);
    }
}

/// The result list's height eased from one result set to the next over the
/// `EXPAND` token, instead of snapping. While it runs the scroller is held
/// at exactly the drawn height (min = max content height); at the end it
/// goes back to wrapping its rows under [`update_scroller_budget`]'s cap. A
/// new result set mid-way starts from the height on screen.
#[derive(Default)]
pub(super) struct ListGlide {
    pub(super) shown: Rc<Cell<f64>>,
    run: Rc<RefCell<Option<anim::Frames>>>,
    budget: Rc<Cell<i32>>,
}

impl ListGlide {
    fn is_running(&self) -> bool {
        self.run.borrow().is_some()
    }

    /// The list's height on screen now.
    pub(super) fn shown_height(&self, inner: &SearchSheetInner) -> f64 {
        if self.is_running() {
            self.shown.get()
        } else {
            f64::from(inner.card.scroller.height())
        }
    }

    /// Stop where it is and let the list wrap its rows again.
    pub(super) fn stop(&self, inner: &SearchSheetInner) {
        if let Some(run) = self.run.borrow_mut().take() {
            run.cancel();
        }
        release_height(&inner.card.scroller, self.budget.get());
    }

    /// Ease from `from` to the height the list's rows now want.
    pub(super) fn to_content(&self, inner: &SearchSheetInner, from: f64) {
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
            anim::Frames::start(anim::ms(posture_tokens::motion::EXPAND), frame, done)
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

pub(super) fn on_pointer_motion(inner: &Rc<SearchSheetInner>, x: f64, y: f64) {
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

pub(super) fn scroll_row_into_view(
    scroller: &gtk4::ScrolledWindow,
    body: &gtk4::Box,
    row: &gtk4::Widget,
) {
    let Some(bounds) = row.compute_bounds(body) else {
        return;
    };
    let vadj = scroller.vadjustment();
    let top = f64::from(bounds.y()) - SCROLL_MARGIN;
    let bottom = f64::from(bounds.y() + bounds.height()) + SCROLL_MARGIN;
    vadj.clamp_page(top.max(vadj.lower()), bottom.min(vadj.upper()));
}
