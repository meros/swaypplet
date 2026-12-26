//! What the tray holds for each kind of row. Each function fills the empty
//! tray, writes down what is in it, and shows it.

use std::collections::BTreeMap;
use std::rc::Rc;

use gtk4::prelude::*;

use posture_launcher::elephant::SearchResult;
use posture_settings_kit::search::{Choice, ControlKind, ControlTarget, InlineControl};
use posture_ui::ui::{self, SearchPillTone, Text, Tone};

use crate::grading;
use crate::search_sheet::SearchSheetInner;
use crate::search_sheet::controls::{
    apply_choice_edit, apply_numeric_edit, read_choice_index, read_numeric,
};
use crate::search_sheet::footer::sync_footer;
use crate::search_sheet::format::{
    format_open_windows_warning, format_window_chip, parse_color, rgb_to_hsl,
};
use crate::search_sheet::glide::update_scroller_budget;

use super::{INHIBITOR_DURATIONS, TrayWidget, sync_tray_focus_visuals};

/// The tray's first line: what it is about, and a hint or a value at its end.
fn heading(title: &str, end: &gtk4::Label) -> gtk4::Box {
    let head = ui::hbox(2);
    let over = ui::overline(title, Tone::Faint);
    over.set_hexpand(true);
    over.set_xalign(0.0);
    head.append(&over);
    head.append(end);
    head
}

/// Duration chips for No Sleep and No Lock.
pub(super) fn inhibitor(inner: &Rc<SearchSheetInner>, label: &'static str, key: String) {
    let title = if label == "No Sleep" {
        "Keep awake for"
    } else {
        "Keep unlocked for"
    };
    let hint = ui::text("→ pick · ↵ apply", Text::Caption, Tone::Faint);
    inner.card.tray.append(&heading(title, &hint));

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
}

/// A running app's windows, to jump to one. They are listed off the main
/// thread; the tray stays hidden until they are here, so it does not flicker.
pub(super) fn app_windows(inner: &Rc<SearchSheetInner>, item: &SearchResult, key: String) {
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
}

fn populate_app_windows_tray(
    inner: &Rc<SearchSheetInner>,
    windows: Vec<SearchResult>,
    key: String,
) {
    ui::clear_children(&inner.card.tray);
    let n = windows.len();
    let title = if n == 1 {
        "1 Open Window".to_string()
    } else {
        format!("{n} Open Windows")
    };
    let hint = ui::text(
        "→ jump to one · Tab for 16:9 CinemaScope",
        Text::Caption,
        Tone::Faint,
    );
    inner.card.tray.append(&heading(&title, &hint));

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

/// A setting on a scale, applied while it moves.
pub(super) fn slider(inner: &Rc<SearchSheetInner>, ctrl: InlineControl, title: &str, key: String) {
    let ControlKind::Slider {
        min,
        max,
        step,
        decimals,
        unit,
    } = ctrl.kind
    else {
        return;
    };
    let is_kelvin = ctrl.target == ControlTarget::Store("night_light.night_k");
    let head_text = if is_kelvin && !title.contains("preview") {
        format!("{title} · Live gamma preview")
    } else {
        title.to_string()
    };
    let cur = read_numeric(ctrl.target, &inner.preview.borrow());
    let val_str = grading::format_slider_value(cur, decimals, unit);

    let value_pill = ui::search_pill(&val_str, SearchPillTone::Accent);
    inner.card.tray.append(&heading(&head_text, &value_pill));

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
}

/// A setting with more choices than fit on its row.
pub(super) fn choices(
    inner: &Rc<SearchSheetInner>,
    ctrl: InlineControl,
    choices: &'static [Choice],
    title: &str,
    key: String,
) {
    let active_idx = read_choice_index(ctrl.target, choices).unwrap_or(0);
    let hint = ui::text("→ pick · ↵ apply", Text::Caption, Tone::Faint);
    inner.card.tray.append(&heading(title, &hint));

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
}

/// The whole of a clipboard entry: a colour taken apart, or the text's first
/// lines.
pub(super) fn clipboard(inner: &Rc<SearchSheetInner>, item: &SearchResult, key: String) {
    if let Some(rgb) = parse_color(&item.text) {
        inner.card.tray.append(&colour(item.text.trim(), rgb));
    } else {
        clipboard_text(inner, &item.text);
    }
    {
        let mut s = inner.state.borrow_mut();
        s.tray = TrayWidget::Clipboard;
        s.tray_key = Some(key);
        s.tray_focus = false;
    }
    inner.card.tray.set_visible(true);
    ui::set_search_tray_focused(&inner.card.tray, false);
}

fn colour(text: &str, (r, g, b): (u8, u8, u8)) -> gtk4::Box {
    let (h, sat, l) = rgb_to_hsl(r, g, b);
    let row = ui::hbox(3);
    let swatch = ui::search_swatch((r, g, b), 46, 32);
    let info = ui::vbox(1);
    info.set_hexpand(true);
    info.set_valign(gtk4::Align::Center);
    let hex_lbl = ui::text(text, Text::Body, Tone::Fg);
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
    row
}

fn clipboard_text(inner: &Rc<SearchSheetInner>, text: &str) {
    let char_count = text.chars().count();
    let line_count = text.lines().count().max(1);
    let meta = if line_count > 1 {
        format!("{char_count} chars · {line_count} lines")
    } else {
        format!("{char_count} chars")
    };
    let meta_lbl = ui::text(&meta, Text::Caption, Tone::Faint);
    inner
        .card
        .tray
        .append(&heading("Clipboard entry", &meta_lbl));

    // Cap to 6 lines so the tray stays compact and predictable.
    let preview_lines: Vec<&str> = text.lines().take(6).collect();
    let mut preview = preview_lines.join("\n");
    if text.lines().count() > 6 {
        preview.push('…');
    }
    inner.card.tray.append(&ui::search_code(&preview));
}

/// What a log out, restart or shut down would close.
pub(super) fn destructive(inner: &Rc<SearchSheetInner>, item: &SearchResult, key: String) {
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
