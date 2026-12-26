//! The rows of the list: when they are rebuilt, what one is made of, and the live
//! pictures of windows.

mod end;

use std::borrow::Cow;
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
    let provider = result.provider.as_str();
    let is_window = provider == WINDOW_PROVIDER;
    let is_app = provider == "desktopapplications";
    let is_action = provider == sources::ACTION;
    let switch = is_action
        .then(|| (inner.host.switch_state)(&result.identifier))
        .flatten();
    let destructive = is_action && is_destructive_action(&result.identifier);
    let armed = destructive && (inner.host.is_armed)(&result.identifier);
    let windows = if is_app {
        posture_launcher::open_window_count(result, open_apps)
    } else {
        0
    };

    let (title, place) = title(result);
    let live_subtitle = switch.as_ref().map(|(_, _, sub)| sub.as_str());
    let subtitle = live_subtitle.unwrap_or_else(|| subtitle(result));
    // No icon glyph of its own: the medallion goes in front.
    let r = ui::row("", &title, subtitle);
    let row_root = r.root.clone();
    ui::search_row_adopt(&row_root, is_window);
    ui::set_instant(&row_root, true);
    if armed {
        ui::set_search_row_armed(&row_root, true);
        ui::set_tone(&r.subtitle, Tone::Danger);
    }

    let look = switch.as_ref().map(|(on, glyph, _)| (*on, *glyph));
    let medallion = medallion(result, look, destructive, windows > 0);
    row_root.prepend(&medallion);

    let mut control: Option<RowControl> = None;
    let mut live: Option<(String, LivePicture)> = None;
    if is_window {
        live = end::window(&r.end, result);
    } else if windows > 0 {
        end::running(&r.end, windows);
    } else if let Some((on, _, _)) = switch {
        control = Some(end::quick_switch(
            inner,
            &r.end,
            result,
            on,
            &r.subtitle,
            medallion,
        ));
    } else if provider == sources::SETTING {
        control = end::setting(inner, &r.end, result, place);
    } else if provider == sources::PAGE {
        end::page(&r.end, result);
    } else if provider == "clipboard" {
        end::clipboard(&r.end, result);
    } else if armed {
        end::armed(&r.end);
    } else if !is_app && !is_action && provider != sources::FORWARD {
        end::provider(&r.end, result);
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

/// The row's first line, and the settings page a setting is on. A clipboard
/// entry goes on one line.
fn title(result: &SearchResult) -> (Cow<'_, str>, Option<&str>) {
    let (title, place) = split_setting_title(result);
    if result.provider != "clipboard" {
        return (title.into(), place);
    }
    let line = result
        .text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.is_empty() {
        (result.text.as_str().into(), place)
    } else {
        (line.into(), place)
    }
}

/// The row's second line, for a row with no switch to tell the state of.
fn subtitle(result: &SearchResult) -> &str {
    if result.provider == "clipboard" && result.subtext.is_empty() {
        "Clipboard"
    } else if result.provider == sources::PAGE {
        "Open page"
    } else {
        &result.subtext
    }
}

/// The app's own icon where the theme has one, otherwise a glyph on a disc.
/// `switch` is a quick switch's state and glyph.
fn medallion(
    result: &SearchResult,
    switch: Option<(bool, &str)>,
    destructive: bool,
    running: bool,
) -> gtk4::Overlay {
    if !result.icon.is_empty()
        && !result.icon.contains('/')
        && let Some(display) = gtk4::gdk::Display::default()
        && gtk4::IconTheme::for_display(&display).has_icon(&result.icon)
    {
        let icon = gtk4::Image::builder()
            .icon_name(&result.icon)
            .pixel_size(24)
            .build();
        return ui::search_medallion(&icon, MedallionTone::AppIcon, running);
    }
    let (glyph, tone) = match switch {
        Some((on, glyph)) => (glyph, switch_tone(on)),
        None if destructive => (
            posture_launcher::provider_icon_for(result),
            MedallionTone::Danger,
        ),
        None => (
            posture_launcher::provider_icon_for(result),
            MedallionTone::Neutral,
        ),
    };
    ui::search_medallion(&gtk4::Label::new(Some(glyph)), tone, running)
}

fn switch_tone(on: bool) -> MedallionTone {
    if on {
        MedallionTone::Active
    } else {
        MedallionTone::Neutral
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
