//! Keys while the focus is in the field: one function for each phase.

use gtk4::gdk::{Key, ModifierType};
use gtk4::glib::Propagation;
use gtk4::prelude::*;

use super::Keys;
use crate::pages::{Pager, resolve, settings_open};
use crate::phase::Phase;

/// A key and the modifiers held with it.
#[derive(Clone, Copy)]
struct Press {
    key: Key,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

/// The caret stands after the last character, so an arrow is free to mean
/// something else.
fn at_end(entry: &gtk4::SearchEntry) -> bool {
    entry.position() as usize >= entry.text().chars().count()
}

impl Press {
    fn down(self) -> bool {
        self.key == Key::Down || (self.ctrl && matches!(self.key, Key::n | Key::j))
    }

    fn up(self) -> bool {
        self.key == Key::Up || (self.ctrl && matches!(self.key, Key::p | Key::k))
    }

    fn left(self, entry: &gtk4::SearchEntry) -> bool {
        (self.key == Key::Left && (at_end(entry) || self.alt)) || (self.ctrl && self.key == Key::h)
    }

    fn right(self, entry: &gtk4::SearchEntry) -> bool {
        (self.key == Key::Right && (at_end(entry) || self.alt)) || (self.ctrl && self.key == Key::l)
    }
}

impl Keys {
    pub(super) fn in_field(&self, key: Key, mods: ModifierType) -> Propagation {
        if self.anywhere(key, mods) {
            return Propagation::Stop;
        }
        let (Some(launcher), Some(pager)) = (self.launcher.upgrade(), self.pager.upgrade()) else {
            return Propagation::Proceed;
        };
        let entry = launcher.entry();
        let k = Press {
            key,
            ctrl: mods.contains(ModifierType::CONTROL_MASK),
            alt: mods.contains(ModifierType::ALT_MASK),
            shift: mods.contains(ModifierType::SHIFT_MASK),
        };
        match self.cards.phase_ctrl.phase() {
            Phase::SpatialPage => on_page(k, &pager),
            Phase::CinemaScope => self.in_cinemascope(k, entry),
            Phase::GradingRail => self.in_grading(k, entry),
            Phase::Monolith => self.in_monolith(k),
            Phase::QuakeCurtain => self.in_quake(k),
            Phase::Rest => self.at_rest(k, entry),
            Phase::Search => self.in_search(k, entry),
        }
    }

    /// The windows: along them, and between workspaces.
    fn in_cinemascope(&self, k: Press, entry: &gtk4::SearchEntry) -> Propagation {
        if k.left(entry) {
            self.cards.cinemascope.step(-1, true);
            return Propagation::Stop;
        }
        if k.right(entry) {
            self.cards.cinemascope.step(1, true);
            return Propagation::Stop;
        }
        if k.up() {
            self.cards.cinemascope.cycle_workspace(-1);
            return Propagation::Stop;
        }
        if k.down() {
            self.cards.cinemascope.cycle_workspace(1);
            return Propagation::Stop;
        }
        match k.key {
            Key::Tab => {
                self.cards.cinemascope.step(1, true);
                Propagation::Stop
            }
            Key::ISO_Left_Tab => {
                self.leave_cinemascope(!entry.text().trim().is_empty());
                Propagation::Stop
            }
            Key::Return | Key::KP_Enter => {
                self.cards.cinemascope.activate_active();
                Propagation::Stop
            }
            _ => Propagation::Proceed,
        }
    }

    /// The live settings: between them, and their value.
    fn in_grading(&self, k: Press, entry: &gtk4::SearchEntry) -> Propagation {
        if k.left(entry) {
            self.cards.grading.adjust_active(-1, k.shift);
            return Propagation::Stop;
        }
        if k.right(entry) {
            self.cards.grading.adjust_active(1, k.shift);
            return Propagation::Stop;
        }
        if k.down() || k.key == Key::Tab {
            self.cards.grading.step_pod(1);
            return Propagation::Stop;
        }
        if k.up() || k.key == Key::ISO_Left_Tab {
            self.cards.grading.step_pod(-1);
            return Propagation::Stop;
        }
        match k.key {
            Key::Return | Key::KP_Enter => {
                if k.shift {
                    self.cards.grading.open_active_in_settings();
                } else {
                    self.cards.grading.activate_active();
                }
                Propagation::Stop
            }
            Key::space if k.ctrl => {
                self.cards.grading.activate_active();
                Propagation::Stop
            }
            _ => Propagation::Proceed,
        }
    }

    /// The calculator: the tape, and copying the answer.
    fn in_monolith(&self, k: Press) -> Propagation {
        if k.down() {
            self.cards.monolith.step(1);
            return Propagation::Stop;
        }
        if k.up() {
            self.cards.monolith.step(-1);
            return Propagation::Stop;
        }
        match k.key {
            Key::Tab => {
                let _ = self.cards.monolith.recall_selected();
                Propagation::Stop
            }
            Key::Return | Key::KP_Enter => {
                if self.cards.monolith.copy_active() && k.shift {
                    self.cards.dismiss();
                }
                Propagation::Stop
            }
            _ => Propagation::Proceed,
        }
    }

    /// The command line: earlier commands, and running this one.
    fn in_quake(&self, k: Press) -> Propagation {
        if k.ctrl && matches!(k.key, Key::c | Key::C) && self.cards.quake.stop_stream() {
            return Propagation::Stop;
        }
        if k.down() {
            self.cards.quake.step_shard(1);
            return Propagation::Stop;
        }
        if k.up() {
            self.cards.quake.step_shard(-1);
            return Propagation::Stop;
        }
        match k.key {
            Key::Tab => {
                let _ = self.cards.quake.accept_ghost();
                Propagation::Stop
            }
            Key::ISO_Left_Tab => {
                self.cards.quake.step_shard(-1);
                Propagation::Stop
            }
            Key::Return | Key::KP_Enter => {
                if k.ctrl {
                    let _ = self.cards.quake.run_stream();
                } else {
                    let _ = self.cards.quake.exec_and_hide();
                }
                Propagation::Stop
            }
            _ => Propagation::Proceed,
        }
    }

    /// At rest nothing is listed, so the arrows have nowhere to go.
    fn at_rest(&self, k: Press, entry: &gtk4::SearchEntry) -> Propagation {
        match k.key {
            Key::Tab | Key::ISO_Left_Tab | Key::Up | Key::Down => Propagation::Stop,
            Key::Return | Key::KP_Enter => {
                if let Some(open) = settings_open(resolve(entry.text().trim())) {
                    (self.on_settings)(open);
                }
                Propagation::Stop
            }
            _ => Propagation::Proceed,
        }
    }

    /// The list, and the tray under it.
    fn in_search(&self, k: Press, entry: &gtk4::SearchEntry) -> Propagation {
        if k.down() {
            if !self.cards.phase_ctrl.commit_pending() {
                self.cards.search_sheet.move_selection(1);
            }
            return Propagation::Stop;
        }
        if k.up() {
            self.cards.search_sheet.move_selection(-1);
            return Propagation::Stop;
        }

        // Alt+←/→ adjusts a live slider or >3-choice segmented setting in the tray.
        if k.alt && matches!(k.key, Key::Left | Key::Right) {
            let dir = if k.key == Key::Left { -1 } else { 1 };
            if self.cards.search_sheet.adjust_tray_alt(dir, k.shift) {
                return Propagation::Stop;
            }
        }

        // Docked Context Tray navigation (`→` at end of entry enters tray;
        // bare `←` when not in tray always moves text caret normally).
        if self.cards.search_sheet.is_tray_focused() {
            match k.key {
                Key::Left => {
                    self.cards.search_sheet.step_tray(-1, k.shift);
                    return Propagation::Stop;
                }
                Key::Right => {
                    self.cards.search_sheet.step_tray(1, k.shift);
                    return Propagation::Stop;
                }
                Key::Shift_L
                | Key::Shift_R
                | Key::Control_L
                | Key::Control_R
                | Key::Alt_L
                | Key::Alt_R
                | Key::Super_L
                | Key::Super_R
                | Key::Meta_L
                | Key::Meta_R
                | Key::Escape
                | Key::Return
                | Key::KP_Enter
                | Key::Tab
                | Key::ISO_Left_Tab => {}
                _ => {
                    // Any typed character, BackSpace, or Delete exits tray_focus
                    // back to the search entry naturally.
                    self.cards.search_sheet.set_tray_focus(false);
                    return Propagation::Proceed;
                }
            }
        } else if k.key == Key::Right
            && !k.alt
            && !k.ctrl
            && at_end(entry)
            && self.cards.search_sheet.enter_tray()
        {
            return Propagation::Stop;
        }

        match k.key {
            Key::Tab => {
                self.cards.phase_ctrl.commit_pending();
                if self.cards.phase_ctrl.phase() == Phase::Search
                    && let Some(trigger) = self.cards.search_sheet.cinema_trigger()
                {
                    self.cards
                        .cinemascope
                        .open(trigger, entry.text().to_string());
                }
                Propagation::Stop
            }
            Key::ISO_Left_Tab => Propagation::Stop,
            Key::Return | Key::KP_Enter => {
                if k.shift && self.cards.search_sheet.open_selected_setting() {
                    return Propagation::Stop;
                }
                if let Some(open) = settings_open(resolve(entry.text().trim())) {
                    (self.on_settings)(open);
                } else {
                    self.cards.search_sheet.activate_selected();
                }
                Propagation::Stop
            }
            _ => Propagation::Proceed,
        }
    }
}

/// A page: its default control, or into it.
fn on_page(k: Press, pager: &Pager) -> Propagation {
    let into_controls = k.key == Key::F6 || (k.key == Key::Down && k.ctrl);
    match k.key {
        Key::Return | Key::KP_Enter => {
            pager.enter_page(true);
            Propagation::Stop
        }
        _ if into_controls || matches!(k.key, Key::Down | Key::Tab) => {
            pager.enter_page(false);
            Propagation::Stop
        }
        Key::Up | Key::ISO_Left_Tab => Propagation::Stop,
        _ => Propagation::Proceed,
    }
}
