//! The rows of the list: when they are rebuilt, what one is made of, and the live
//! pictures of windows.

use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;

use posture_jump::jump::card::{Live, LivePicture};
use posture_jump::jump::feed;
use posture_launcher::elephant::SearchResult;
use posture_launcher::{WINDOW_PROVIDER, sources};
use posture_model::store;
use posture_settings_kit::search::{self, Choice, ControlKind, ControlTarget, InlineControl};
use posture_ui::ui::{self, MedallionTone, SearchPillTone, Text, Tone};

use super::controls::{
    apply_bool_edit, apply_choice_edit, format_inline_control_value, read_bool, read_choice_index,
};
use super::format::{
    format_store_badge, is_compact_segmented, is_destructive_action, parse_color,
    split_setting_title,
};
use super::{SearchSheet, SearchSheetInner};

/// Live thumbnail dimensions for `WINDOW_PROVIDER` rows (`100×56`, exact 16:9).
const WINDOW_THUMB_W: i32 = 100;
const WINDOW_THUMB_H: i32 = 56;

pub(super) enum RowControl {
    QuickSwitch {
        id: String,
        switch: gtk4::Switch,
        medallion: gtk4::Overlay,
    },
    SettingToggle {
        target: ControlTarget,
        switch: gtk4::Switch,
    },
    SettingSegmented {
        target: ControlTarget,
        choices: &'static [Choice],
        buttons: Vec<gtk4::Button>,
    },
    SettingValueBadge {
        control: InlineControl,
        pill: gtk4::Label,
    },
}

pub(super) struct RowBinding {
    pub(super) root: gtk4::Box,
    pub(super) alt_cap: gtk4::Label,
    pub(super) control: Option<RowControl>,
    /// What the row draws ([`row_signature`]): a row of the next list with
    /// the same one is this widget, kept, instead of a new one.
    sig: String,
    /// The window and picture of an open-window row, registered again in
    /// `Live` whenever the list changes.
    pub(super) live: Option<(String, LivePicture)>,
}

/// Put the rows of `state.items` in the list. A row that draws the same
/// as one already there ([`row_signature`]) keeps its widget and moves to
/// its new place, so a keystroke changes only the rows that changed: no
/// row is torn down and drawn again, and an open window's picture never
/// starts over.
pub(super) fn rebuild_rows(inner: &Rc<SearchSheetInner>) {
    let (items, open_apps, notice, selected, alt_held, old_rows) = {
        let mut s = inner.state.borrow_mut();
        (
            s.items.clone(),
            s.open_apps.clone(),
            s.notice.clone(),
            s.selected,
            s.alt_held,
            std::mem::take(&mut s.rows),
        )
    };

    if let Some(msg) = notice {
        inner.card.notice.set_label(&msg);
        inner.card.notice.set_visible(true);
    } else {
        inner.card.notice.set_visible(false);
    }

    let mut reusable: HashMap<String, Vec<RowBinding>> = HashMap::new();
    for row in old_rows.into_iter().rev() {
        reusable.entry(row.sig.clone()).or_default().push(row);
    }

    let mut rows = Vec::with_capacity(items.len());
    let mut built = 0;
    for (i, item) in items.iter().enumerate() {
        let sig = row_signature(inner, item, &open_apps);
        let binding = match reusable.get_mut(&sig).and_then(Vec::pop) {
            Some(kept) => kept,
            None => {
                built += 1;
                build_row(inner, item, sig, alt_held, &open_apps)
            }
        };
        ui::set_selected(&binding.root, i == selected);
        binding.alt_cap.set_label(&(i + 1).to_string());
        binding.alt_cap.set_visible(alt_held && i < 9);
        rows.push(binding);
    }

    log::debug!(
        "search sheet: {} rows, {} built, {} kept",
        rows.len(),
        built,
        rows.len() - built
    );

    // Rows no longer in the results leave; the rest take their order.
    for row in reusable.into_values().flatten() {
        inner.card.list.remove(&row.root);
    }
    let mut prev: Option<gtk4::Widget> = None;
    for row in &rows {
        if row.root.parent().is_some() {
            inner
                .card
                .list
                .reorder_child_after(&row.root, prev.as_ref());
        } else {
            inner.card.list.insert_child_after(&row.root, prev.as_ref());
        }
        prev = Some(row.root.clone().upcast());
    }

    // The window pictures of the rows now shown; a kept one keeps its frame.
    {
        let mut live = inner.live.borrow_mut();
        *live = Live::default();
        for (id, picture) in rows.iter().filter_map(|r| r.live.as_ref()) {
            live.add(id.clone(), picture.clone());
        }
    }

    inner.state.borrow_mut().rows = rows;
    inner.card.scroller.vadjustment().set_value(0.0);
    sync_live_feed(inner);
}

/// Everything `build_row` draws from: the result and the live states it
/// reads (a switch's state, an armed action, a running app's windows, a
/// setting's stored value). Equal signatures draw equal rows.
fn row_signature(
    inner: &Rc<SearchSheetInner>,
    result: &SearchResult,
    open_apps: &[String],
) -> String {
    let switch = if result.provider == sources::ACTION {
        (inner.host.switch_state)(&result.identifier)
            .map(|(on, glyph, sub)| format!("{on}{glyph}{sub}"))
    } else {
        None
    };
    let armed = result.provider == sources::ACTION
        && is_destructive_action(&result.identifier)
        && (inner.host.is_armed)(&result.identifier);
    let running = if result.provider == "desktopapplications" {
        posture_launcher::open_window_count(result, open_apps)
    } else {
        0
    };
    let badge = if result.provider == sources::SETTING {
        setting_badge(&result.identifier)
    } else {
        None
    };
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{:?}\u{1f}{armed}\u{1f}{running}\u{1f}{:?}",
        result.provider, result.identifier, result.text, result.subtext, result.icon, switch, badge,
    )
}

/// The stored-value pill of a setting row without an inline control.
fn setting_badge(id: &str) -> Option<String> {
    let (_, entry) = search::entry_for_id(id)?;
    if entry.control.is_some() {
        return None;
    }
    let key = entry.keys.first()?;
    let val = store::with(|s| s.get(key))?;
    format_store_badge(key, &val)
}

fn build_row(
    inner: &Rc<SearchSheetInner>,
    result: &SearchResult,
    sig: String,
    alt_held: bool,
    open_apps: &[String],
) -> RowBinding {
    let is_window = result.provider == WINDOW_PROVIDER;
    let is_clipboard = result.provider == "clipboard";
    let (raw_title, crumb) = split_setting_title(result);
    let title_owned: String;
    let title = if is_clipboard {
        title_owned = result
            .text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if title_owned.is_empty() {
            result.text.as_str()
        } else {
            title_owned.as_str()
        }
    } else {
        raw_title
    };

    // Determine quick-switch / destructive / running-app status first so the
    // subtitle always reflects the live switch state.
    let switch_info = if result.provider == sources::ACTION {
        (inner.host.switch_state)(&result.identifier)
    } else {
        None
    };

    let subtitle_owned: String;
    let subtitle = if let Some((_, _, ref live_sub)) = switch_info {
        live_sub.as_str()
    } else if is_clipboard && result.subtext.is_empty() {
        "Clipboard"
    } else if result.provider == sources::PAGE {
        "Open page"
    } else if !result.subtext.is_empty() {
        result.subtext.as_str()
    } else {
        subtitle_owned = String::new();
        subtitle_owned.as_str()
    };

    // Build base ui::row with empty icon glyph (we prepend a styled medallion).
    let r = ui::row("", title, subtitle);
    let row_root = r.root.clone();
    ui::search_row_adopt(&row_root, is_window);
    ui::set_instant(&row_root, true);

    let is_destructive =
        result.provider == sources::ACTION && is_destructive_action(&result.identifier);
    let armed = is_destructive && (inner.host.is_armed)(&result.identifier);
    let running_count = if result.provider == "desktopapplications" {
        posture_launcher::open_window_count(result, open_apps)
    } else {
        0
    };

    if armed {
        ui::set_search_row_armed(&row_root, true);
        ui::set_tone(&r.subtitle, Tone::Danger);
    }

    // ── Leading 28×28 medallion (or 24 px app theme icon + running dot) ──
    let mut app_image: Option<gtk4::Image> = None;
    if !result.icon.is_empty()
        && !result.icon.contains('/')
        && let Some(display) = gtk4::gdk::Display::default()
    {
        let theme = gtk4::IconTheme::for_display(&display);
        if theme.has_icon(&result.icon) {
            app_image = Some(
                gtk4::Image::builder()
                    .icon_name(&result.icon)
                    .pixel_size(24)
                    .build(),
            );
        }
    }

    let medallion = if let Some(img) = app_image {
        ui::search_medallion(&img, MedallionTone::AppIcon, running_count > 0)
    } else {
        let (glyph_str, med_tone) = if let Some((on, glyph, _)) = switch_info {
            (
                glyph,
                if on {
                    MedallionTone::Active
                } else {
                    MedallionTone::Neutral
                },
            )
        } else if is_destructive {
            (
                posture_launcher::provider_icon_for(result),
                MedallionTone::Danger,
            )
        } else {
            (
                posture_launcher::provider_icon_for(result),
                MedallionTone::Neutral,
            )
        };
        let glyph_lbl = gtk4::Label::new(Some(glyph_str));
        ui::search_medallion(&glyph_lbl, med_tone, running_count > 0)
    };
    row_root.prepend(&medallion);

    // ── Trailing edge per archetype ──
    let mut control: Option<RowControl> = None;
    let mut live: Option<(String, LivePicture)> = None;

    if is_window {
        // 100×56 live LivePicture thumbnail via shared jump::feed::Feed.
        let picture = LivePicture::new();
        picture.set_size_request(WINDOW_THUMB_W, WINDOW_THUMB_H);
        picture.set_valign(gtk4::Align::Center);
        ui::thumb::adopt(&picture);
        if let Some(id) = result.identifier.split_whitespace().nth(1)
            && !id.is_empty()
        {
            live = Some((id.to_string(), picture.clone()));
        }
        r.end.append(&picture);
    } else if running_count > 0 {
        r.end.append(&ui::search_pill(
            &format!("Tab ▸ {running_count}"),
            SearchPillTone::Accent,
        ));
    } else if let Some((on, _, _)) = switch_info {
        // Quick Switch / Inhibitor live on-row Switch.
        let sw = ui::switch();
        sw.set_active(on);
        sw.set_focusable(false);
        sw.set_valign(gtk4::Align::Center);
        let weak = Rc::downgrade(inner);
        let action_id = result.identifier.clone();
        let sub_lbl = r.subtitle.clone();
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
                ui::set_search_medallion_tone(
                    &med_c,
                    if new_on {
                        MedallionTone::Active
                    } else {
                        MedallionTone::Neutral
                    },
                );
            }
            glib::Propagation::Proceed
        });
        r.end.append(&sw);
        control = Some(RowControl::QuickSwitch {
            id: result.identifier.clone(),
            switch: sw,
            medallion,
        });
    } else if result.provider == sources::SETTING {
        let entry_opt = search::entry_for_id(&result.identifier);
        if let Some((_, entry)) = entry_opt
            && let Some(ctrl) = entry.control
        {
            match ctrl.kind {
                ControlKind::Toggle => {
                    if let Some(place) = crumb {
                        r.end.append(&ui::text(place, Text::Caption, Tone::Faint));
                    }
                    let on = read_bool(ctrl.target);
                    let sw = ui::switch();
                    sw.set_active(on);
                    sw.set_focusable(false);
                    sw.set_valign(gtk4::Align::Center);
                    let weak = Rc::downgrade(inner);
                    let target = ctrl.target;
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
                    r.end.append(&sw);
                    control = Some(RowControl::SettingToggle {
                        target: ctrl.target,
                        switch: sw,
                    });
                }
                ControlKind::Segmented { choices } if is_compact_segmented(choices) => {
                    let labels: Vec<&str> = choices.iter().map(|c| c.label).collect();
                    let (seg_box, buttons) = ui::grading_segmented(&labels);
                    seg_box.set_hexpand(false);
                    let active_idx = read_choice_index(ctrl.target, choices).unwrap_or(0);
                    ui::set_grading_segment_active(&buttons, active_idx);
                    for (c_idx, btn) in buttons.iter().enumerate() {
                        let weak = Rc::downgrade(inner);
                        let target = ctrl.target;
                        let val = choices[c_idx].value;
                        btn.connect_clicked(move |_| {
                            if let Some(inner) = weak.upgrade() {
                                apply_choice_edit(&inner, target, val);
                            }
                        });
                    }
                    r.end.append(&seg_box);
                    control = Some(RowControl::SettingSegmented {
                        target: ctrl.target,
                        choices,
                        buttons,
                    });
                }
                ControlKind::Slider { .. } | ControlKind::Segmented { .. } => {
                    if let Some(place) = crumb {
                        r.end.append(&ui::text(place, Text::Caption, Tone::Faint));
                    }
                    let val_text = format_inline_control_value(ctrl, &inner.preview.borrow());
                    let tone = if matches!(ctrl.kind, ControlKind::Slider { .. }) {
                        SearchPillTone::Accent
                    } else {
                        SearchPillTone::Neutral
                    };
                    let pill = ui::search_pill(&val_text, tone);
                    r.end.append(&pill);
                    control = Some(RowControl::SettingValueBadge {
                        control: ctrl,
                        pill,
                    });
                }
            }
        } else {
            // Setting without InlineControl: faint Place crumb + readable store badge.
            if let Some(place) = crumb {
                r.end.append(&ui::text(place, Text::Caption, Tone::Faint));
            }
            if let Some(badge_text) = setting_badge(&result.identifier) {
                r.end
                    .append(&ui::search_pill(&badge_text, SearchPillTone::Neutral));
            }
        }
    } else if result.provider == sources::PAGE {
        let prefix = if result.identifier.is_empty() {
            ":".to_string()
        } else {
            format!("{} ›", result.identifier)
        };
        r.end
            .append(&ui::search_pill(&prefix, SearchPillTone::Neutral));
    } else if is_clipboard {
        if let Some(rgb) = parse_color(&result.text) {
            r.end.append(&ui::search_swatch(rgb, 20, 20));
        } else {
            let line_count = result.text.lines().count();
            if line_count > 1 {
                r.end.append(&ui::text(
                    &format!("{line_count} lines"),
                    Text::Caption,
                    Tone::Faint,
                ));
            }
        }
    } else if armed {
        r.end
            .append(&ui::search_pill("Armed", SearchPillTone::Danger));
    } else if result.provider != "desktopapplications"
        && result.provider != sources::FORWARD
        && result.provider != sources::ACTION
    {
        let label = match result.provider.as_str() {
            "websearch" => "Web",
            "files" => "Files",
            "bookmarks" => "Bookmark",
            "symbols" | "unicode" => "Symbol",
            "runner" => "Run",
            other => posture_launcher::provider_badge(other),
        };
        if !label.is_empty() {
            r.end.append(&ui::text(label, Text::Caption, Tone::Faint));
        }
    }

    // Direct-fire Alt+1..9 keycap (hidden at rest, illuminates on Alt hold).
    // Its number and visibility follow the row's place in `rebuild_rows`.
    let alt_cap = ui::alt_keycap(1);
    alt_cap.set_visible(alt_held);
    r.end.append(&alt_cap);

    wire_row_click(inner, &row_root);

    RowBinding {
        root: row_root,
        alt_cap,
        control,
        sig,
        live,
    }
}

fn wire_row_click(inner: &Rc<SearchSheetInner>, row: &gtk4::Box) {
    let gesture = gtk4::GestureClick::new();
    gesture.set_button(gtk4::gdk::BUTTON_PRIMARY);
    let weak = Rc::downgrade(inner);
    let row_w = row.downgrade();
    gesture.connect_released(move |_, _, x, y| {
        let (Some(inner), Some(row)) = (weak.upgrade(), row_w.upgrade()) else {
            return;
        };
        // Ignore clicks that landed on an interactive on-row Switch or segmented
        // button so they never double-trigger row activation.
        if let Some(hit) = row.pick(x, y, gtk4::PickFlags::DEFAULT)
            && is_inside_interactive_child(&hit, row.upcast_ref())
        {
            return;
        }
        // A kept row moves between result sets: its place is where it is now.
        let index = {
            let mut s = inner.state.borrow_mut();
            let Some(index) = s.rows.iter().position(|r| r.root == row) else {
                return;
            };
            if index < s.items.len() {
                s.selected = index;
                s.tray_focus = false;
            }
            index
        };
        SearchSheet { inner }.activate_index(index);
    });
    row.add_controller(gesture);
}

fn is_inside_interactive_child(hit: &gtk4::Widget, stop_at: &gtk4::Widget) -> bool {
    let mut cur = Some(hit.clone());
    while let Some(w) = cur {
        if &w == stop_at {
            return false;
        }
        if w.is::<gtk4::Switch>() || w.is::<gtk4::Button>() || w.is::<gtk4::Scale>() {
            return true;
        }
        cur = w.parent();
    }
    false
}

pub(super) fn sync_live_feed(inner: &Rc<SearchSheetInner>) {
    if !inner.state.borrow().visible {
        inner.feed.replace(None);
        inner.feed_wants.borrow_mut().clear();
        return;
    }
    let mut wants = {
        let live = inner.live.borrow();
        live.wants(None, live.device_scale())
    };
    wants.sort_by(|a, b| a.id.cmp(&b.id));
    if inner.feed.borrow().is_some() && *inner.feed_wants.borrow() == wants {
        return;
    }
    inner.feed.replace(None);
    *inner.feed_wants.borrow_mut() = wants.clone();
    if wants.is_empty() {
        return;
    }
    let sub = feed::subscribe(wants, &inner.live);
    inner.feed.replace(sub);
}
