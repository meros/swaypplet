//! The tray under the list: what the chosen row offers beyond its own line, such as
//! durations, windows, sliders and warnings.

mod kinds;

use std::rc::Rc;

use gtk4::prelude::*;

use posture_launcher::elephant::SearchResult;
use posture_launcher::sources;
use posture_settings_kit::search::{self, Choice, ControlKind, ControlTarget, InlineControl};
use posture_ui::ui::{self, SearchPillTone, Text, Tone};

use crate::grading;

use super::SearchSheetInner;
use super::controls::{apply_choice_edit, apply_numeric_edit, read_choice_index, read_numeric};
use super::footer::sync_footer;
use super::format::{
    format_open_windows_warning, format_window_chip, inhibitor_label_for, is_compact_segmented,
    is_destructive_action, parse_color, rgb_to_hsl,
};
use super::glide::update_scroller_budget;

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

pub(super) enum TrayWidget {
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
    pub(super) fn is_interactive(&self) -> bool {
        match self {
            TrayWidget::Inhibitor { chips, .. } => !chips.is_empty(),
            TrayWidget::AppWindows { chips, .. } => !chips.is_empty(),
            TrayWidget::Slider { .. } => true,
            TrayWidget::Segmented { chips, .. } => !chips.is_empty(),
            TrayWidget::None | TrayWidget::Clipboard | TrayWidget::Destructive => false,
        }
    }

    pub(super) fn chip_count(&self) -> usize {
        match self {
            TrayWidget::Inhibitor { chips, .. }
            | TrayWidget::AppWindows { chips, .. }
            | TrayWidget::Segmented { chips, .. } => chips.len(),
            _ => 0,
        }
    }
}

pub(super) enum TrayStepAction {
    Slider(ControlTarget, f64),
    Choice(ControlTarget, &'static str),
    FocusChanged,
}

pub(super) enum TrayActivate {
    Inhibitor(&'static str, Option<u32>),
    Window(SearchResult),
    Choice(ControlTarget, &'static str),
    ExitTray,
}

pub(super) fn sync_selection_and_tray(inner: &Rc<SearchSheetInner>, force_tray_rebuild: bool) {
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
        && posture_launcher::open_window_count(item, open_apps) > 0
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

    if item.provider == sources::ACTION
        && let Some(label) = inhibitor_label_for(&item.identifier)
    {
        kinds::inhibitor(inner, label, key);
    } else if item.provider == "desktopapplications"
        && posture_launcher::open_window_count(item, open_apps) > 0
    {
        kinds::app_windows(inner, item, key);
    } else if let Some((ctrl, title)) = control_of(item) {
        match ctrl.kind {
            ControlKind::Slider { .. } => kinds::slider(inner, ctrl, title, key),
            ControlKind::Segmented { choices } if !is_compact_segmented(choices) => {
                kinds::choices(inner, ctrl, choices, title, key);
            }
            // On the row itself.
            _ => {}
        }
    } else if item.provider == "clipboard" {
        kinds::clipboard(inner, item, key);
    } else if item.provider == sources::ACTION && is_destructive_action(&item.identifier) {
        kinds::destructive(inner, item, key);
    }
}

/// The setting `item` edits in place, and what to call it: a settings row, or
/// the Night Light switch, whose warmth is a setting.
fn control_of(item: &SearchResult) -> Option<(InlineControl, &'static str)> {
    if item.provider == sources::ACTION && item.identifier == "tile:Night Light" {
        return Some((NIGHT_WARMTH_CONTROL, "Night warmth · Live gamma preview"));
    }
    if item.provider != sources::SETTING {
        return None;
    }
    let (_, entry) = search::entry_for_id(&item.identifier)?;
    let ctrl = entry.control?;
    let title = if !ctrl.label.is_empty() {
        ctrl.label
    } else if !entry.title.is_empty() {
        entry.title
    } else {
        entry.group
    };
    Some((ctrl, title))
}

pub(super) fn sync_tray_focus_visuals(inner: &Rc<SearchSheetInner>) {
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
