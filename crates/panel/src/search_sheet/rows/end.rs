//! What stands at the end of a row: one function for each kind.

use std::rc::Rc;

use gtk4::prelude::*;

use posture_jump::jump::card::LivePicture;
use posture_launcher::elephant::SearchResult;
use posture_settings_kit::search::{self, Choice, ControlKind, ControlTarget, InlineControl};
use posture_ui::ui::{self, SearchPillTone, Text, Tone};

use crate::search_sheet::SearchSheetInner;
use crate::search_sheet::controls::{
    apply_bool_edit, apply_choice_edit, format_inline_control_value, read_bool, read_choice_index,
};
use crate::search_sheet::format::{is_compact_segmented, parse_color};

use super::{RowControl, has_icon, setting_badge, switch_tone};

/// Live thumbnail dimensions for `WINDOW_PROVIDER` rows (`100×56`, exact 16:9).
const WINDOW_THUMB_W: i32 = 100;
const WINDOW_THUMB_H: i32 = 56;

/// An open window: its live picture, and the window id that feeds it.
pub(super) fn window(end: &gtk4::Box, result: &SearchResult) -> Option<(String, LivePicture)> {
    let picture = LivePicture::new();
    picture.set_size_request(WINDOW_THUMB_W, WINDOW_THUMB_H);
    // The app's icon until there is a picture, and for good where there are
    // none: a computer without 3D graphics.
    let ground = ui::thumb();
    ground.set_size_request(WINDOW_THUMB_W, WINDOW_THUMB_H);
    if has_icon(&result.icon) {
        let icon = gtk4::Image::from_icon_name(&result.icon);
        icon.set_pixel_size(24);
        icon.set_hexpand(true);
        ground.append(&icon);
    }
    let frame = gtk4::Overlay::new();
    frame.set_valign(gtk4::Align::Center);
    frame.set_child(Some(&ground));
    frame.add_overlay(&picture);
    end.append(&frame);
    let id = result.identifier.split_whitespace().nth(1)?;
    Some((id.to_string(), picture))
}

/// An app that runs: Tab shows its windows.
pub(super) fn running(end: &gtk4::Box, windows: usize) {
    end.append(&ui::search_pill(
        &format!("Tab ▸ {windows}"),
        SearchPillTone::Accent,
    ));
}

/// A quick switch or an inhibitor, live on the row. Flipping it also writes
/// the row's `subtitle` and the tone of its `medallion`.
pub(super) fn quick_switch(
    inner: &Rc<SearchSheetInner>,
    end: &gtk4::Box,
    result: &SearchResult,
    on: bool,
    subtitle: &gtk4::Label,
    medallion: gtk4::Overlay,
) -> RowControl {
    let sw = ui::switch();
    sw.set_active(on);
    sw.set_focusable(false);
    sw.set_valign(gtk4::Align::Center);
    let weak = Rc::downgrade(inner);
    let action_id = result.identifier.clone();
    let sub_lbl = subtitle.clone();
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
            ui::set_search_medallion_tone(&med_c, switch_tone(new_on));
        }
        glib::Propagation::Proceed
    });
    end.append(&sw);
    RowControl::QuickSwitch {
        id: result.identifier.clone(),
        switch: sw,
        medallion,
    }
}

/// A setting, with the control it can be edited by here, if it has one.
/// `place` is the settings page it is on.
pub(super) fn setting(
    inner: &Rc<SearchSheetInner>,
    end: &gtk4::Box,
    result: &SearchResult,
    place: Option<&str>,
) -> Option<RowControl> {
    let control = search::entry_for_id(&result.identifier).and_then(|(_, entry)| entry.control);
    if let Some(ctrl) = control
        && let ControlKind::Segmented { choices } = ctrl.kind
        && is_compact_segmented(choices)
    {
        // Beside the buttons the place is left out.
        return Some(setting_choices(inner, end, ctrl.target, choices));
    }
    if let Some(place) = place {
        end.append(&ui::text(place, Text::Caption, Tone::Faint));
    }
    match control {
        Some(ctrl) if matches!(ctrl.kind, ControlKind::Toggle) => {
            Some(setting_toggle(inner, end, ctrl.target))
        }
        Some(ctrl) => Some(setting_value(inner, end, ctrl)),
        None => {
            if let Some(badge) = setting_badge(&result.identifier) {
                end.append(&ui::search_pill(&badge, SearchPillTone::Neutral));
            }
            None
        }
    }
}

fn setting_toggle(
    inner: &Rc<SearchSheetInner>,
    end: &gtk4::Box,
    target: ControlTarget,
) -> RowControl {
    let on = read_bool(target);
    let sw = ui::switch();
    sw.set_active(on);
    sw.set_focusable(false);
    sw.set_valign(gtk4::Align::Center);
    let weak = Rc::downgrade(inner);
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
    end.append(&sw);
    RowControl::SettingToggle { target, switch: sw }
}

fn setting_choices(
    inner: &Rc<SearchSheetInner>,
    end: &gtk4::Box,
    target: ControlTarget,
    choices: &'static [Choice],
) -> RowControl {
    let labels: Vec<&str> = choices.iter().map(|c| c.label).collect();
    let (seg_box, buttons) = ui::grading_segmented(&labels);
    seg_box.set_hexpand(false);
    let active_idx = read_choice_index(target, choices).unwrap_or(0);
    ui::set_grading_segment_active(&buttons, active_idx);
    for (c_idx, btn) in buttons.iter().enumerate() {
        let weak = Rc::downgrade(inner);
        let val = choices[c_idx].value;
        btn.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                apply_choice_edit(&inner, target, val);
            }
        });
    }
    end.append(&seg_box);
    RowControl::SettingSegmented {
        target,
        choices,
        buttons,
    }
}

/// The value alone: the tray below the list edits it.
fn setting_value(
    inner: &Rc<SearchSheetInner>,
    end: &gtk4::Box,
    control: InlineControl,
) -> RowControl {
    let val_text = format_inline_control_value(control, &inner.preview.borrow());
    let tone = if matches!(control.kind, ControlKind::Slider { .. }) {
        SearchPillTone::Accent
    } else {
        SearchPillTone::Neutral
    };
    let pill = ui::search_pill(&val_text, tone);
    end.append(&pill);
    RowControl::SettingValueBadge { control, pill }
}

/// A page of the launcher: what to type to open it.
pub(super) fn page(end: &gtk4::Box, result: &SearchResult) {
    let prefix = if result.identifier.is_empty() {
        ":".to_string()
    } else {
        format!("{} ›", result.identifier)
    };
    end.append(&ui::search_pill(&prefix, SearchPillTone::Neutral));
}

/// A clipboard entry: its colour, or how many lines there are.
pub(super) fn clipboard(end: &gtk4::Box, result: &SearchResult) {
    if let Some(rgb) = parse_color(&result.text) {
        end.append(&ui::search_swatch(rgb, 20, 20));
    } else {
        let line_count = result.text.lines().count();
        if line_count > 1 {
            end.append(&ui::text(
                &format!("{line_count} lines"),
                Text::Caption,
                Tone::Faint,
            ));
        }
    }
}

/// A log out, restart or shut down that the next Enter runs.
pub(super) fn armed(end: &gtk4::Box) {
    end.append(&ui::search_pill("Are you sure?", SearchPillTone::Danger));
}

/// Everything else: where the result comes from.
pub(super) fn provider(end: &gtk4::Box, result: &SearchResult) {
    let label = match result.provider.as_str() {
        "websearch" => "Web",
        "files" => "Files",
        "bookmarks" => "Bookmark",
        "symbols" | "unicode" => "Symbol",
        "runner" => "Run",
        other => posture_launcher::provider_badge(other),
    };
    if !label.is_empty() {
        end.append(&ui::text(label, Text::Caption, Tone::Faint));
    }
}
