//! The keyboard: what each key does in each phase, and the steps of Escape.

mod in_field;

use std::rc::{Rc, Weak};

use gtk4::gdk::{Key, ModifierType};
use gtk4::glib::Propagation;
use gtk4::prelude::*;

use posture_launcher::LauncherView;
use posture_settings::Open;

use crate::cards::Cards;
use crate::phase::Phase;

use super::OnSettings;
use super::pages::{Door, Pager};
use super::sections::Sections;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Take back an armed destructive confirmation; focus stays.
    Disarm,
    /// Exit Docked Context Tray focus back to `#viewfinder`.
    ExitTray,
    /// Exit CinemaScope drilldown back to Search.
    ExitCinemaScope,
    /// Clear query / exit page and glide back to Rest pill (`24vh`).
    BackToRest,
    /// Dismiss Helm (`Reveal::hide()` and fade out `StageVeil`).
    Close,
}

/// Layered `Esc` unwind ladder:
/// Disarm -> ExitTray -> ExitCinemaScope -> BackToRest -> Close.
pub(super) fn escape_step(
    armed: bool,
    tray_focused: bool,
    phase: Phase,
    door: Door,
    query_non_empty: bool,
) -> Step {
    if armed {
        return Step::Disarm;
    }
    if tray_focused && phase == Phase::Search {
        return Step::ExitTray;
    }
    if phase == Phase::CinemaScope {
        return Step::ExitCinemaScope;
    }
    if phase == Phase::SpatialPage && door == Door::Outside && !query_non_empty {
        return Step::Close;
    }
    if phase != Phase::Rest || query_non_empty {
        return Step::BackToRest;
    }
    Step::Close
}

/// Map `Alt+1..9` (never bare digits) to a `0..=8` direct-fire index.
pub(super) fn alt_digit(key: gtk4::gdk::Key, mods: gtk4::gdk::ModifierType) -> Option<usize> {
    use gtk4::gdk::{Key, ModifierType as M};
    if !mods.contains(M::ALT_MASK)
        || mods.intersects(M::CONTROL_MASK | M::SUPER_MASK | M::META_MASK)
    {
        return None;
    }
    match key {
        Key::_1 | Key::KP_1 => Some(0),
        Key::_2 | Key::KP_2 => Some(1),
        Key::_3 | Key::KP_3 => Some(2),
        Key::_4 | Key::KP_4 => Some(3),
        Key::_5 | Key::KP_5 => Some(4),
        Key::_6 | Key::KP_6 => Some(5),
        Key::_7 | Key::KP_7 => Some(6),
        Key::_8 | Key::KP_8 => Some(7),
        Key::_9 | Key::KP_9 => Some(8),
        _ => None,
    }
}

fn is_alt_key(key: gtk4::gdk::Key) -> bool {
    matches!(key, gtk4::gdk::Key::Alt_L | gtk4::gdk::Key::Alt_R)
}

/// What the keys act on. The field's handler and the window's share one.
pub(super) struct Keys {
    pub(super) cards: Cards,
    pub(super) launcher: Weak<LauncherView>,
    pub(super) pager: Weak<Pager>,
    pub(super) sections: Weak<Sections>,
    pub(super) on_settings: OnSettings,
}

impl Keys {
    /// The field sees a key first (capture); what it lets through, the window
    /// sees last (bubble).
    pub(super) fn install(self, launcher: &LauncherView) {
        let keys = Rc::new(self);
        {
            let keys = keys.clone();
            launcher.install_key_controller(move || keys.escape());
        }
        {
            let keys = keys.clone();
            launcher.set_key_intercept(move |key, mods| keys.in_field(key, mods));
        }

        let window = keys.cards.surface.window().clone();
        let controller = gtk4::EventControllerKey::new();
        {
            let keys = keys.clone();
            controller.connect_key_pressed(move |_, key, _, mods| keys.in_window(key, mods));
        }
        {
            let keys = keys.clone();
            controller.connect_key_released(move |_, key, _, _| {
                if is_alt_key(key) {
                    keys.alt_hints(false);
                }
            });
        }
        window.add_controller(controller);
        // Clear Alt keycap glow if the surface loses focus while Alt is held.
        window.connect_is_active_notify(move |w| {
            if !w.is_active() {
                keys.alt_hints(false);
            }
        });
        trace_focus(&window);
    }

    fn alt_hints(&self, on: bool) {
        self.cards.search_sheet.set_alt_hints(on);
        self.cards.cinemascope.set_alt_hints(on);
        self.cards.grading.set_alt_hints(on);
        self.cards.monolith.set_alt_hints(on);
        self.cards.quake.set_alt_hints(on);
    }

    /// One step down the ladder of [`escape_step`].
    fn escape(&self) {
        let cards = &self.cards;
        let sections = self.sections.upgrade();
        let pager = self.pager.upgrade();
        let entry = self.launcher.upgrade().map(|l| l.entry().clone());
        let armed = sections.as_ref().is_some_and(|s| {
            s.armed
                .get()
                .is_some_and(|(_, until)| std::time::Instant::now() < until)
        });
        let query_non_empty = entry.as_ref().is_some_and(|e| !e.text().trim().is_empty());
        match escape_step(
            armed,
            cards.search_sheet.is_tray_focused(),
            cards.phase_ctrl.phase(),
            pager.as_ref().map_or(Door::Typed, |p| p.door.get()),
            query_non_empty,
        ) {
            Step::Disarm => {
                if let Some(s) = sections {
                    s.armed.set(None);
                }
                if let Some(e) = entry {
                    e.emit_by_name::<()>("search-changed", &[]);
                }
            }
            Step::ExitTray => {
                cards.search_sheet.set_tray_focus(false);
            }
            Step::ExitCinemaScope => self.leave_cinemascope(query_non_empty),
            Step::BackToRest => {
                cards.search_sheet.set_tray_focus(false);
                cards.quake.cancel_stream();
                cards.monolith.reset();
                if let Some(p) = pager {
                    p.back();
                } else {
                    cards.phase_ctrl.reset();
                }
            }
            Step::Close => {
                cards.search_sheet.set_tray_focus(false);
                cards.quake.cancel_stream();
                cards.monolith.reset();
                cards.dismiss();
            }
        }
    }

    /// Back from the windows to the search they came from, or to rest.
    fn leave_cinemascope(&self, query_non_empty: bool) {
        self.cards.cinemascope.stop_capture();
        if query_non_empty {
            self.cards.phase_ctrl.force(Phase::Search);
        } else {
            self.cards.phase_ctrl.reset();
        }
    }

    /// The keys that work with the focus anywhere in the Helm. Says whether
    /// `key` was one.
    fn anywhere(&self, key: Key, mods: ModifierType) -> bool {
        let cards = &self.cards;
        let phase = cards.phase_ctrl.phase();
        // Ctrl+, opens SettingsWindow and hides Helm.
        if key == Key::comma && mods.contains(ModifierType::CONTROL_MASK) {
            (self.on_settings)(Open::Last);
            return true;
        }
        // Alt+B toggles Compare (Before) inside GradingRail.
        if phase == Phase::GradingRail
            && mods.contains(ModifierType::ALT_MASK)
            && matches!(key, Key::b | Key::B)
        {
            cards.grading.toggle_compare();
            return true;
        }
        // Alt+1..9 direct fire (never bare digits).
        if let Some(idx) = alt_digit(key, mods)
            && phase != Phase::Rest
            && phase != Phase::SpatialPage
        {
            let _ = match phase {
                Phase::CinemaScope => cards.cinemascope.activate_index(idx),
                Phase::GradingRail => cards.grading.activate_index(idx),
                Phase::Monolith => idx < 5 && cards.monolith.recall_index(idx),
                Phase::QuakeCurtain => idx < 5 && cards.quake.select_shard_index(idx),
                _ => cards.search_sheet.activate_index(idx),
            };
            return true;
        }
        false
    }

    /// Escape, the Alt hints, F6 back to the field, and typing with the focus
    /// in a page: the letter goes to the field.
    fn in_window(&self, key: Key, mods: ModifierType) -> Propagation {
        if is_alt_key(key) {
            self.alt_hints(true);
            return Propagation::Proceed;
        }
        if self.anywhere(key, mods) {
            return Propagation::Stop;
        }
        let Some(launcher) = self.launcher.upgrade() else {
            return Propagation::Proceed;
        };
        let entry = launcher.entry();
        match key {
            Key::Escape => {
                self.escape();
                Propagation::Stop
            }
            Key::F6 => {
                show_ring(entry);
                launcher.focus_entry();
                Propagation::Stop
            }
            _ => {
                let Some(c) = typed_char(key, mods) else {
                    return Propagation::Proceed;
                };
                let mut text = entry.text().to_string();
                text.push(c);
                entry.set_text(&text);
                if self.cards.phase_ctrl.phase() != Phase::SpatialPage {
                    entry.grab_focus();
                }
                entry.set_position(-1);
                Propagation::Stop
            }
        }
    }
}

/// Focus trace for headless render harness (`dev/render.sh`).
fn trace_focus(window: &gtk4::Window) {
    window.connect_focus_widget_notify(|w| {
        if !log::log_enabled!(target: "posture::focus", log::Level::Debug) {
            return;
        }
        let Some(f) = gtk4::prelude::GtkWindowExt::focus(w) else {
            log::debug!(target: "posture::focus", "Helm: focus → none");
            return;
        };
        let mut name = None;
        let mut up = Some(f.clone());
        while let Some(x) = up.take() {
            name = x
                .downcast_ref::<gtk4::Button>()
                .and_then(|b| b.label())
                .map(|l| l.to_string())
                .or_else(|| x.tooltip_text().map(|t| t.to_string()));
            if name.is_some() {
                break;
            }
            up = x.parent();
        }
        log::debug!(
            target: "posture::focus",
            "Helm: focus → {} {:?} {}",
            f.type_(),
            f.css_classes(),
            name.unwrap_or_default()
        );
    });
}

pub(super) fn first_focusable(w: &gtk4::Widget) -> Option<gtk4::Widget> {
    let mut c = w.first_child();
    while let Some(child) = c {
        if child.is_visible() && child.is_sensitive() {
            if child.is_focusable() && child.can_focus() {
                return Some(child);
            }
            if let Some(found) = first_focusable(&child) {
                return Some(found);
            }
        }
        c = child.next_sibling();
    }
    None
}

pub(super) fn show_ring(w: &impl IsA<gtk4::Widget>) {
    if let Some(win) = w.root().and_then(|r| r.downcast::<gtk4::Window>().ok()) {
        win.set_focus_visible(true);
    }
}

pub(super) fn typed_char(key: gtk4::gdk::Key, mods: gtk4::gdk::ModifierType) -> Option<char> {
    use gtk4::gdk::ModifierType as M;
    if mods.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::META_MASK) {
        return None;
    }
    key.to_unicode().filter(|c| !c.is_control() && *c != ' ')
}
