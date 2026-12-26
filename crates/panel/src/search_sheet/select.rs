//! Moving the choice, stepping a value and acting on a row.

use gtk4::prelude::*;

use posture_launcher::elephant::SearchResult;
use posture_launcher::{WINDOW_PROVIDER, sources};
use posture_settings::Open;
use posture_settings_kit::search::{self, Choice, ControlKind, ControlTarget};

use super::controls::{
    apply_bool_edit, apply_choice_edit, apply_numeric_edit, read_bool, read_choice_index,
    read_numeric,
};
use super::footer::sync_footer;
use super::glide::scroll_row_into_view;
use super::tray::{
    INHIBITOR_DURATIONS, TrayActivate, TrayStepAction, TrayWidget, sync_selection_and_tray,
    sync_tray_focus_visuals,
};
use super::{CinemaTrigger, SearchSheet};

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
            && posture_launcher::open_window_count(item, &s.open_apps) > 0
        {
            return Some(CinemaTrigger::App(item.clone()));
        }
        if item.provider == WINDOW_PROVIDER
            && let Some(con_id) = posture_launcher::parse_con_id(&item.identifier)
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
