//! The line of keys at the bottom: what each key does to the chosen row.

use std::rc::Rc;

use posture_launcher::{WINDOW_PROVIDER, sources};
use posture_settings_kit::search::{self, ControlKind};
use posture_ui::ui;

use super::SearchSheetInner;
use super::format::{inhibitor_label_for, is_compact_segmented, is_destructive_action};
use super::tray::{INHIBITOR_DURATIONS, TrayWidget};

pub(super) fn sync_footer(inner: &Rc<SearchSheetInner>) {
    let s = inner.state.borrow();
    if s.alt_held {
        ui::set_search_footer_hints(&inner.card, &[("Alt+1–9", "Open that row")], "Alt held");
        return;
    }

    let count_str = match s.items.len() {
        0 => String::new(),
        1 => "1 result".to_string(),
        n => format!("{n} results"),
    };

    if s.tray_focus {
        match &s.tray {
            TrayWidget::Inhibitor { .. } => {
                let chip_name = INHIBITOR_DURATIONS
                    .get(s.tray_chip_idx)
                    .map_or("Apply", |(l, _)| *l);
                let apply_lbl = format!("Apply {chip_name}");
                ui::set_search_footer_hints(
                    &inner.card,
                    &[
                        ("↵", apply_lbl.as_str()),
                        ("←/→", "Duration"),
                        ("Esc", "Back"),
                    ],
                    &count_str,
                );
            }
            TrayWidget::AppWindows { .. } => {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[
                        ("↵", "Go to window"),
                        ("←/→", "Pick window"),
                        ("Esc", "Back"),
                    ],
                    &count_str,
                );
            }
            TrayWidget::Slider { .. } => {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[("←/→", "Adjust"), ("⇧←/→", "Bigger steps"), ("Esc", "Back")],
                    &count_str,
                );
            }
            TrayWidget::Segmented { .. } => {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[("←/→", "Select"), ("⇧↵", "Open Settings"), ("Esc", "Back")],
                    &count_str,
                );
            }
            _ => {}
        }
        return;
    }

    let Some(item) = s.items.get(s.selected) else {
        ui::set_search_footer_hints(&inner.card, &[], &count_str);
        return;
    };

    if item.provider == WINDOW_PROVIDER {
        ui::set_search_footer_hints(
            &inner.card,
            &[("↵", "Go to window"), ("Tab", "Show windows")],
            &count_str,
        );
    } else if item.provider == "desktopapplications" {
        if posture_launcher::open_window_count(item, &s.open_apps) > 0 {
            ui::set_search_footer_hints(
                &inner.card,
                &[
                    ("↵", "Launch new"),
                    ("Tab", "Its windows"),
                    ("→", "Pick window"),
                ],
                &count_str,
            );
        } else {
            ui::set_search_footer_hints(&inner.card, &[("↵", "Launch")], &count_str);
        }
    } else if item.provider == sources::ACTION {
        if inhibitor_label_for(&item.identifier).is_some() {
            ui::set_search_footer_hints(
                &inner.card,
                &[("↵", "Toggle"), ("→", "Pick duration")],
                &count_str,
            );
        } else if item.identifier == "tile:Night Light" {
            ui::set_search_footer_hints(
                &inner.card,
                &[("↵", "Toggle"), ("→", "Warmth")],
                &count_str,
            );
        } else if is_destructive_action(&item.identifier) {
            if (inner.host.is_armed)(&item.identifier) {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[("↵", item.text.as_str()), ("Esc", "Cancel")],
                    &count_str,
                );
            } else {
                ui::set_search_footer_hints(
                    &inner.card,
                    &[("↵ ×2", item.text.as_str()), ("Esc", "Cancel")],
                    &count_str,
                );
            }
        } else if (inner.host.switch_state)(&item.identifier).is_some() {
            ui::set_search_footer_hints(&inner.card, &[("↵", "Toggle")], &count_str);
        } else {
            ui::set_search_footer_hints(&inner.card, &[("↵", "Run")], &count_str);
        }
    } else if item.provider == sources::SETTING {
        if let Some((_, entry)) = search::entry_for_id(&item.identifier)
            && let Some(ctrl) = entry.control
        {
            match ctrl.kind {
                ControlKind::Toggle => {
                    ui::set_search_footer_hints(
                        &inner.card,
                        &[("↵", "Toggle"), ("⇧↵", "Open Settings")],
                        &count_str,
                    );
                }
                ControlKind::Segmented { choices } if is_compact_segmented(choices) => {
                    ui::set_search_footer_hints(
                        &inner.card,
                        &[("↵", "Next choice"), ("⇧↵", "Open Settings")],
                        &count_str,
                    );
                }
                ControlKind::Slider { .. } => {
                    ui::set_search_footer_hints(
                        &inner.card,
                        &[("→", "Adjust"), ("⇧↵", "Open Settings")],
                        &count_str,
                    );
                }
                ControlKind::Segmented { .. } => {
                    ui::set_search_footer_hints(
                        &inner.card,
                        &[("→", "Pick choice"), ("⇧↵", "Open Settings")],
                        &count_str,
                    );
                }
            }
        } else {
            ui::set_search_footer_hints(&inner.card, &[("↵", "Open Settings")], &count_str);
        }
    } else if item.provider == "clipboard" {
        ui::set_search_footer_hints(
            &inner.card,
            &[("↵", "Copy again"), (":clip", "History")],
            &count_str,
        );
    } else if item.provider == sources::PAGE {
        ui::set_search_footer_hints(&inner.card, &[("↵", "Open page")], &count_str);
    } else {
        ui::set_search_footer_hints(&inner.card, &[("↵", "Open")], &count_str);
    }
}
