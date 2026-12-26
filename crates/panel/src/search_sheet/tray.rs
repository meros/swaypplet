//! The tray under the list: what the chosen row offers beyond its own line, such as
//! durations, windows, sliders and warnings.

use std::collections::BTreeMap;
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

/// Query Sway's tree off-main-thread for open non-posture window counts by
/// application name (sorted by count descending, then name ascending).
fn query_open_window_counts() -> Vec<(String, usize)> {
    let Ok(tree) = posture_base_core::sway::ipc::connect().and_then(|mut c| c.get_tree()) else {
        return Vec::new();
    };
    let mut map: BTreeMap<String, usize> = BTreeMap::new();
    posture_base_core::sway::tree::for_each(&tree, |n, _| {
        let raw = n.app_id.as_deref().or_else(|| {
            n.window_properties
                .as_ref()
                .and_then(|p| p.class.as_deref())
        });
        if let Some(raw) = raw
            && n.pid.is_some()
            && !raw.starts_with("posture")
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
        && posture_launcher::open_window_count(item, open_apps) > 0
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
            posture_base_core::spawn::spawn_work(query_open_window_counts, move |counts| {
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
