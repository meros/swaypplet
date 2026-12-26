//! The keyboard: what each key does in each phase, and the steps of Escape.

use std::rc::Rc;

use gtk4::prelude::*;

use posture_launcher::LauncherView;
use posture_settings::Open;

use crate::cinemascope::CinemaScope;
use crate::grading::GradingRail;
use crate::monolith::Monolith;
use crate::phase::{Phase, PhaseController};
use crate::quake::QuakeCurtain;
use crate::search_sheet::SearchSheet;

use super::OnSettings;
use super::pages::{Door, Pager, resolve, settings_open};
use super::sections::Sections;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Take back an armed destructive confirmation; focus stays.
    Disarm,
    /// Exit Docked Context Tray focus back to `#viewfinder`.
    ExitTray,
    /// Exit CinemaScope drilldown back to Search.
    ExitCinemaScope,
    /// Clear query / exit page and glide back to Rest pill (`24vh`).
    BackToRest,
    /// Dismiss Helm (`Reveal::hide()` and fade out `StageVeil`).
    Close,
}

/// Layered `Esc` unwind ladder:
/// Disarm -> ExitTray -> ExitCinemaScope -> BackToRest -> Close.
pub(super) fn escape_step(
    armed: bool,
    tray_focused: bool,
    phase: Phase,
    door: Door,
    query_non_empty: bool,
) -> Step {
    if armed {
        return Step::Disarm;
    }
    if tray_focused && phase == Phase::Search {
        return Step::ExitTray;
    }
    if phase == Phase::CinemaScope {
        return Step::ExitCinemaScope;
    }
    if phase == Phase::SpatialPage && door == Door::Outside && !query_non_empty {
        return Step::Close;
    }
    if phase != Phase::Rest || query_non_empty {
        return Step::BackToRest;
    }
    Step::Close
}

/// Map `Alt+1..9` (never bare digits) to a `0..=8` direct-fire index.
pub(super) fn alt_digit(key: gtk4::gdk::Key, mods: gtk4::gdk::ModifierType) -> Option<usize> {
    use gtk4::gdk::{Key, ModifierType as M};
    if !mods.contains(M::ALT_MASK)
        || mods.intersects(M::CONTROL_MASK | M::SUPER_MASK | M::META_MASK)
    {
        return None;
    }
    match key {
        Key::_1 | Key::KP_1 => Some(0),
        Key::_2 | Key::KP_2 => Some(1),
        Key::_3 | Key::KP_3 => Some(2),
        Key::_4 | Key::KP_4 => Some(3),
        Key::_5 | Key::KP_5 => Some(4),
        Key::_6 | Key::KP_6 => Some(5),
        Key::_7 | Key::KP_7 => Some(6),
        Key::_8 | Key::KP_8 => Some(7),
        Key::_9 | Key::KP_9 => Some(8),
        _ => None,
    }
}

fn is_alt_key(key: gtk4::gdk::Key) -> bool {
    matches!(key, gtk4::gdk::Key::Alt_L | gtk4::gdk::Key::Alt_R)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn install_keys(
    window: &gtk4::Window,
    launcher: &Rc<LauncherView>,
    pager: &Rc<Pager>,
    phase_ctrl: &PhaseController,
    search_sheet: &SearchSheet,
    cinemascope: &CinemaScope,
    grading: &GradingRail,
    monolith: &Monolith,
    quake: &QuakeCurtain,
    sections: &Rc<Sections>,
    on_settings: &OnSettings,
    hide: Rc<dyn Fn()>,
) {
    use gtk4::gdk::{Key, ModifierType};
    use gtk4::glib::Propagation;

    let ladder: Rc<dyn Fn()> = {
        let sections = Rc::downgrade(sections);
        let pager = Rc::downgrade(pager);
        let phase_ctrl = phase_ctrl.clone();
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        let entry = launcher.entry().downgrade();
        let hide = hide.clone();
        Rc::new(move || {
            let armed = sections.upgrade().is_some_and(|s| {
                s.armed
                    .get()
                    .is_some_and(|(_, until)| std::time::Instant::now() < until)
            });
            let query_non_empty = entry.upgrade().is_some_and(|e| !e.text().trim().is_empty());
            let door = pager.upgrade().map_or(Door::Typed, |p| p.door.get());
            let tray_focused = search_sheet.is_tray_focused();
            match escape_step(
                armed,
                tray_focused,
                phase_ctrl.phase(),
                door,
                query_non_empty,
            ) {
                Step::Disarm => {
                    if let Some(s) = sections.upgrade() {
                        s.armed.set(None);
                    }
                    if let Some(e) = entry.upgrade() {
                        e.emit_by_name::<()>("search-changed", &[]);
                    }
                }
                Step::ExitTray => {
                    search_sheet.set_tray_focus(false);
                }
                Step::ExitCinemaScope => {
                    cinemascope.stop_capture();
                    if query_non_empty {
                        phase_ctrl.force(Phase::Search);
                    } else {
                        phase_ctrl.reset();
                    }
                }
                Step::BackToRest => {
                    search_sheet.set_tray_focus(false);
                    quake.cancel_stream();
                    monolith.reset();
                    if let Some(p) = pager.upgrade() {
                        p.back();
                    } else {
                        phase_ctrl.reset();
                    }
                }
                Step::Close => {
                    search_sheet.set_tray_focus(false);
                    quake.cancel_stream();
                    monolith.reset();
                    hide();
                }
            }
        })
    };

    // Capture-phase controller on `#viewfinder`'s SearchEntry.
    {
        let ladder = ladder.clone();
        launcher.install_key_controller(move || ladder());
    }
    {
        let entry_w = launcher.entry().downgrade();
        let pager_w = Rc::downgrade(pager);
        let phase_ctrl = phase_ctrl.clone();
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let grading = grading.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        let on_settings = on_settings.clone();
        let hide = hide.clone();
        launcher.set_key_intercept(move |key, mods| {
            // Ctrl+, opens SettingsWindow and hides Helm.
            if key == Key::comma && mods.contains(ModifierType::CONTROL_MASK) {
                on_settings(Open::Last);
                return Propagation::Stop;
            }
            // Alt+B toggles Compare (Before) inside GradingRail.
            if phase_ctrl.phase() == Phase::GradingRail
                && mods.contains(ModifierType::ALT_MASK)
                && matches!(key, Key::b | Key::B)
            {
                grading.toggle_compare();
                return Propagation::Stop;
            }
            // Alt+1..9 direct fire (never bare digits).
            if let Some(idx) = alt_digit(key, mods)
                && phase_ctrl.phase() != Phase::Rest
                && phase_ctrl.phase() != Phase::SpatialPage
            {
                let _ = match phase_ctrl.phase() {
                    Phase::CinemaScope => cinemascope.activate_index(idx),
                    Phase::GradingRail => grading.activate_index(idx),
                    Phase::Monolith => idx < 5 && monolith.recall_index(idx),
                    Phase::QuakeCurtain => idx < 5 && quake.select_shard_index(idx),
                    _ => search_sheet.activate_index(idx),
                };
                return Propagation::Stop;
            }

            let Some(entry) = entry_w.upgrade() else {
                return Propagation::Proceed;
            };
            let Some(pager) = pager_w.upgrade() else {
                return Propagation::Proceed;
            };

            if phase_ctrl.phase() == Phase::SpatialPage {
                let into_controls = key == Key::F6
                    || (key == Key::Down && mods.contains(ModifierType::CONTROL_MASK));
                return match key {
                    Key::Return | Key::KP_Enter => {
                        pager.enter_page(true);
                        Propagation::Stop
                    }
                    _ if into_controls || matches!(key, Key::Down | Key::Tab) => {
                        pager.enter_page(false);
                        Propagation::Stop
                    }
                    Key::Up | Key::ISO_Left_Tab => Propagation::Stop,
                    _ => Propagation::Proceed,
                };
            }

            let ctrl = mods.contains(ModifierType::CONTROL_MASK);
            let alt = mods.contains(ModifierType::ALT_MASK);
            let shift = mods.contains(ModifierType::SHIFT_MASK);
            let move_down = key == Key::Down || (ctrl && matches!(key, Key::n | Key::j));
            let move_up = key == Key::Up || (ctrl && matches!(key, Key::p | Key::k));

            if phase_ctrl.phase() == Phase::CinemaScope {
                let at_end = entry.position() as usize >= entry.text().chars().count();
                let step_left = (key == Key::Left && (at_end || alt)) || (ctrl && key == Key::h);
                let step_right = (key == Key::Right && (at_end || alt)) || (ctrl && key == Key::l);
                if step_left {
                    cinemascope.step(-1, true);
                    return Propagation::Stop;
                }
                if step_right {
                    cinemascope.step(1, true);
                    return Propagation::Stop;
                }
                if move_up {
                    cinemascope.cycle_workspace(-1);
                    return Propagation::Stop;
                }
                if move_down {
                    cinemascope.cycle_workspace(1);
                    return Propagation::Stop;
                }
                return match key {
                    Key::Tab => {
                        cinemascope.step(1, true);
                        Propagation::Stop
                    }
                    Key::ISO_Left_Tab => {
                        cinemascope.stop_capture();
                        if !entry.text().trim().is_empty() {
                            phase_ctrl.force(Phase::Search);
                        } else {
                            phase_ctrl.reset();
                        }
                        Propagation::Stop
                    }
                    Key::Return | Key::KP_Enter => {
                        cinemascope.activate_active();
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            if phase_ctrl.phase() == Phase::GradingRail {
                let at_end = entry.position() as usize >= entry.text().chars().count();
                let step_left = (key == Key::Left && (at_end || alt)) || (ctrl && key == Key::h);
                let step_right = (key == Key::Right && (at_end || alt)) || (ctrl && key == Key::l);
                if step_left {
                    grading.adjust_active(-1, shift);
                    return Propagation::Stop;
                }
                if step_right {
                    grading.adjust_active(1, shift);
                    return Propagation::Stop;
                }
                if move_down || key == Key::Tab {
                    grading.step_pod(1);
                    return Propagation::Stop;
                }
                if move_up || key == Key::ISO_Left_Tab {
                    grading.step_pod(-1);
                    return Propagation::Stop;
                }
                return match key {
                    Key::Return | Key::KP_Enter => {
                        if shift {
                            grading.open_active_in_settings();
                        } else {
                            grading.activate_active();
                        }
                        Propagation::Stop
                    }
                    Key::space if ctrl => {
                        grading.activate_active();
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            if phase_ctrl.phase() == Phase::Monolith {
                if move_down {
                    monolith.step(1);
                    return Propagation::Stop;
                }
                if move_up {
                    monolith.step(-1);
                    return Propagation::Stop;
                }
                return match key {
                    Key::Tab => {
                        let _ = monolith.recall_selected();
                        Propagation::Stop
                    }
                    Key::Return | Key::KP_Enter => {
                        if monolith.copy_active() && shift {
                            hide();
                        }
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            if phase_ctrl.phase() == Phase::QuakeCurtain {
                if ctrl && matches!(key, Key::c | Key::C) && quake.stop_stream() {
                    return Propagation::Stop;
                }
                if move_down {
                    quake.step_shard(1);
                    return Propagation::Stop;
                }
                if move_up {
                    quake.step_shard(-1);
                    return Propagation::Stop;
                }
                return match key {
                    Key::Tab => {
                        let _ = quake.accept_ghost();
                        Propagation::Stop
                    }
                    Key::ISO_Left_Tab => {
                        quake.step_shard(-1);
                        Propagation::Stop
                    }
                    Key::Return | Key::KP_Enter => {
                        if ctrl {
                            let _ = quake.run_stream();
                        } else {
                            let _ = quake.exec_and_hide();
                        }
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            if phase_ctrl.phase() == Phase::Rest {
                return match key {
                    Key::Tab | Key::ISO_Left_Tab | Key::Up | Key::Down => Propagation::Stop,
                    Key::Return | Key::KP_Enter => {
                        if let Some(open) = settings_open(resolve(entry.text().trim())) {
                            on_settings(open);
                        }
                        Propagation::Stop
                    }
                    _ => Propagation::Proceed,
                };
            }

            // ── Phase::Search keyboard contract ──
            if move_down {
                if !phase_ctrl.commit_pending() {
                    search_sheet.move_selection(1);
                }
                return Propagation::Stop;
            }
            if move_up {
                search_sheet.move_selection(-1);
                return Propagation::Stop;
            }

            // Alt+←/→ adjusts a live slider or >3-choice segmented setting in the tray.
            if alt && matches!(key, Key::Left | Key::Right) {
                let dir = if key == Key::Left { -1 } else { 1 };
                if search_sheet.adjust_tray_alt(dir, shift) {
                    return Propagation::Stop;
                }
            }

            // Docked Context Tray navigation (`→` at end of entry enters tray;
            // bare `←` when not in tray always moves text caret normally).
            if search_sheet.is_tray_focused() {
                match key {
                    Key::Left => {
                        search_sheet.step_tray(-1, shift);
                        return Propagation::Stop;
                    }
                    Key::Right => {
                        search_sheet.step_tray(1, shift);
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
                        search_sheet.set_tray_focus(false);
                        return Propagation::Proceed;
                    }
                }
            } else if key == Key::Right && !alt && !ctrl {
                let at_end = entry.position() as usize >= entry.text().chars().count();
                if at_end && search_sheet.enter_tray() {
                    return Propagation::Stop;
                }
            }

            match key {
                Key::Tab => {
                    phase_ctrl.commit_pending();
                    if phase_ctrl.phase() == Phase::Search
                        && let Some(trigger) = search_sheet.cinema_trigger()
                    {
                        cinemascope.open(trigger, entry.text().to_string());
                    }
                    Propagation::Stop
                }
                Key::ISO_Left_Tab => Propagation::Stop,
                Key::Return | Key::KP_Enter => {
                    if shift && search_sheet.open_selected_setting() {
                        return Propagation::Stop;
                    }
                    if let Some(open) = settings_open(resolve(entry.text().trim())) {
                        on_settings(open);
                    } else {
                        search_sheet.activate_selected();
                    }
                    Propagation::Stop
                }
                _ => Propagation::Proceed,
            }
        });
    }

    // Bubble-phase controller on Window (Esc ladder, Alt keycap illumination,
    // Ctrl+,, F6 back to viewfinder, printable-key forwarding).
    let keys = gtk4::EventControllerKey::new();
    {
        let launcher_w = Rc::downgrade(launcher);
        let phase_ctrl = phase_ctrl.clone();
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let grading = grading.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        let on_settings = on_settings.clone();
        let ladder = ladder.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if is_alt_key(key) {
                search_sheet.set_alt_hints(true);
                cinemascope.set_alt_hints(true);
                grading.set_alt_hints(true);
                monolith.set_alt_hints(true);
                quake.set_alt_hints(true);
                return Propagation::Proceed;
            }
            if key == Key::comma && mods.contains(ModifierType::CONTROL_MASK) {
                on_settings(Open::Last);
                return Propagation::Stop;
            }
            if phase_ctrl.phase() == Phase::GradingRail
                && mods.contains(ModifierType::ALT_MASK)
                && matches!(key, Key::b | Key::B)
            {
                grading.toggle_compare();
                return Propagation::Stop;
            }
            if let Some(idx) = alt_digit(key, mods)
                && phase_ctrl.phase() != Phase::Rest
                && phase_ctrl.phase() != Phase::SpatialPage
            {
                let _ = match phase_ctrl.phase() {
                    Phase::CinemaScope => cinemascope.activate_index(idx),
                    Phase::GradingRail => grading.activate_index(idx),
                    Phase::Monolith => idx < 5 && monolith.recall_index(idx),
                    Phase::QuakeCurtain => idx < 5 && quake.select_shard_index(idx),
                    _ => search_sheet.activate_index(idx),
                };
                return Propagation::Stop;
            }
            let Some(launcher) = launcher_w.upgrade() else {
                return Propagation::Proceed;
            };
            let entry = launcher.entry();
            match key {
                Key::Escape => {
                    ladder();
                    Propagation::Stop
                }
                Key::F6 => {
                    show_ring(entry);
                    launcher.focus_entry();
                    Propagation::Stop
                }
                _ => {
                    let Some(c) = typed_char(key, mods) else {
                        return Propagation::Proceed;
                    };
                    let mut text = entry.text().to_string();
                    text.push(c);
                    entry.set_text(&text);
                    if phase_ctrl.phase() != Phase::SpatialPage {
                        entry.grab_focus();
                    }
                    entry.set_position(-1);
                    Propagation::Stop
                }
            }
        });
    }
    {
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let grading = grading.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        keys.connect_key_released(move |_, key, _, _| {
            if is_alt_key(key) {
                search_sheet.set_alt_hints(false);
                cinemascope.set_alt_hints(false);
                grading.set_alt_hints(false);
                monolith.set_alt_hints(false);
                quake.set_alt_hints(false);
            }
        });
    }
    window.add_controller(keys);

    // Clear Alt keycap glow if the surface loses focus while Alt is held.
    {
        let search_sheet = search_sheet.clone();
        let cinemascope = cinemascope.clone();
        let grading = grading.clone();
        let monolith = monolith.clone();
        let quake = quake.clone();
        window.connect_is_active_notify(move |w| {
            if !w.is_active() {
                search_sheet.set_alt_hints(false);
                cinemascope.set_alt_hints(false);
                grading.set_alt_hints(false);
                monolith.set_alt_hints(false);
                quake.set_alt_hints(false);
            }
        });
    }

    // Focus trace for headless render harness (`dev/render.sh`).
    window.connect_focus_widget_notify(|w| {
        if !log::log_enabled!(target: "posture::focus", log::Level::Debug) {
            return;
        }
        let Some(f) = gtk4::prelude::GtkWindowExt::focus(w) else {
            log::debug!(target: "posture::focus", "Helm: focus → none");
            return;
        };
        let mut name = None;
        let mut up = Some(f.clone());
        while let Some(x) = up.take() {
            name = x
                .downcast_ref::<gtk4::Button>()
                .and_then(|b| b.label())
                .map(|l| l.to_string())
                .or_else(|| x.tooltip_text().map(|t| t.to_string()));
            if name.is_some() {
                break;
            }
            up = x.parent();
        }
        log::debug!(
            target: "posture::focus",
            "Helm: focus → {} {:?} {}",
            f.type_(),
            f.css_classes(),
            name.unwrap_or_default()
        );
    });
}

pub(super) fn first_focusable(w: &gtk4::Widget) -> Option<gtk4::Widget> {
    let mut c = w.first_child();
    while let Some(child) = c {
        if child.is_visible() && child.is_sensitive() {
            if child.is_focusable() && child.can_focus() {
                return Some(child);
            }
            if let Some(found) = first_focusable(&child) {
                return Some(found);
            }
        }
        c = child.next_sibling();
    }
    None
}

pub(super) fn show_ring(w: &impl IsA<gtk4::Widget>) {
    if let Some(win) = w.root().and_then(|r| r.downcast::<gtk4::Window>().ok()) {
        win.set_focus_visible(true);
    }
}

pub(super) fn typed_char(key: gtk4::gdk::Key, mods: gtk4::gdk::ModifierType) -> Option<char> {
    use gtk4::gdk::ModifierType as M;
    if mods.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::META_MASK) {
        return None;
    }
    key.to_unicode().filter(|c| !c.is_control() && *c != ' ')
}
