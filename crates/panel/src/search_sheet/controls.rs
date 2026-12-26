//! The controls in rows and tray: they read the settings, write them, and follow
//! changes made elsewhere.

use std::rc::Rc;

use gtk4::prelude::*;

use posture_model::store;
use posture_settings_kit::search::{Choice, ControlKind, ControlTarget, InlineControl};
use posture_ui::ui::{self, MedallionTone, SearchPillTone};

use crate::grading::{self, PreviewGuard};

use super::SearchSheetInner;
use super::rows::RowControl;
use super::tray::TrayWidget;

pub(super) fn apply_bool_edit(inner: &Rc<SearchSheetInner>, target: ControlTarget, val: bool) {
    if let ControlTarget::Store(key) = target {
        if let Err(err) = store::set_key(key, serde_json::Value::Bool(val)) {
            log::warn!("search_sheet: failed to set `{key}`: {err}");
        }
        sync_controls_from_store(inner);
    }
}

pub(super) fn apply_choice_edit(
    inner: &Rc<SearchSheetInner>,
    target: ControlTarget,
    val: &'static str,
) {
    if let ControlTarget::Store(key) = target {
        if let Err(err) = store::set_key(key, serde_json::Value::String(val.to_string())) {
            log::warn!("search_sheet: failed to set `{key}`: {err}");
        }
        sync_controls_from_store(inner);
    }
}

pub(super) fn apply_numeric_edit(inner: &Rc<SearchSheetInner>, target: ControlTarget, val: f64) {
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

pub(super) fn read_bool(target: ControlTarget) -> bool {
    match target {
        ControlTarget::Store(key) => store::with(|s| s.get(key))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        ControlTarget::Glass(_) => false,
    }
}

pub(super) fn read_numeric(target: ControlTarget, guard: &PreviewGuard) -> f64 {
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

pub(super) fn read_choice_index(target: ControlTarget, choices: &[Choice]) -> Option<usize> {
    let ControlTarget::Store(key) = target else {
        return None;
    };
    let val = store::with(|s| s.get(key))?;
    let current = val.as_str()?;
    choices.iter().position(|c| c.value == current)
}

pub(super) fn format_inline_control_value(ctrl: InlineControl, guard: &PreviewGuard) -> String {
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

pub(super) fn sync_controls_from_store(inner: &Rc<SearchSheetInner>) {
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
