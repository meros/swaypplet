//! The Alerts tab: the popup stack, the hours and the contexts it keeps
//! quiet, and what a screenshot becomes.
//!
//! Two sections, `alerts` and `capture`, on one tab with one footer. The
//! popup rows are read per card (`notifications/stack.rs`), the schedule by
//! `services/notifications/quiet.rs` on its tick and on every change here,
//! the context switches by `services/notifications/context.rs` on every
//! change here, and the capture rows by `screenshot/` at the moment of the
//! shot.

use std::rc::Rc;

use gtk4::prelude::*;

use swaypplet_model::{
    store,
    store::{After, Alerts, Capture, Corner, Linger},
};
use swaypplet_settings_kit::{
    form,
    form::{dropdown_row, scale_row, section_box, switch_row},
};

fn describe(alerts: &Alerts, capture: &Capture) -> String {
    format!(
        "System default: {} popups, {}, {} at a time, quiet hours {}, by context {}; shots {} to {}",
        alerts
            .linger
            .label()
            .split(' ')
            .next()
            .unwrap_or("")
            .to_lowercase(),
        alerts.corner.label().to_lowercase(),
        alerts.stack,
        if alerts.quiet {
            format!("{:02}–{:02}", alerts.quiet_from_h, alerts.quiet_to_h)
        } else {
            "off".to_string()
        },
        if alerts.context_quiet { "on" } else { "off" },
        match capture.after {
            After::Both => "saved and copied",
            After::Save => "saved",
            After::Copy => "copied",
        },
        if capture.folder.is_empty() {
            "~/Pictures/Screenshots"
        } else {
            capture.folder.as_str()
        },
    )
}

struct State {
    linger: gtk4::DropDown,
    corner: gtk4::DropDown,
    stack: gtk4::Scale,
    quiet: gtk4::Switch,
    quiet_from: gtk4::DropDown,
    quiet_to: gtk4::DropDown,
    /// From and Until, live while quiet hours are on.
    quiet_rows: [gtk4::Box; 2],
    /// The four triggers, live while Hold popups is on.
    context_rows: [gtk4::Box; 4],
    context: gtk4::Switch,
    sharing: gtk4::Switch,
    mirrored: gtk4::Switch,
    fullscreen: gtk4::Switch,
    calls: gtk4::Switch,
    folder: gtk4::Entry,
    after: gtk4::DropDown,
    annotate: gtk4::Switch,
    status: gtk4::Label,
    guard: form::Sync,
}

impl State {
    fn edit_alerts(&self, f: impl FnOnce(&mut Alerts)) {
        self.guard.edit(f, || self.sync());
    }

    fn edit_capture(&self, f: impl FnOnce(&mut Capture)) {
        self.guard.edit(f, || self.sync());
    }

    fn sync(&self) {
        self.guard.writing(|| self.draw());
    }

    fn draw(&self) {
        let settings = store::current();
        let alerts = settings.alerts();
        let capture = settings.capture();
        let pos = |i: Option<usize>| i.unwrap_or(0) as u32;
        self.linger
            .set_selected(pos(Linger::ALL.iter().position(|l| *l == alerts.linger)));
        self.corner
            .set_selected(pos(Corner::ALL.iter().position(|c| *c == alerts.corner)));
        self.stack.set_value(f64::from(alerts.stack));
        self.quiet.set_active(alerts.quiet);
        self.quiet_from
            .set_selected(u32::from(alerts.quiet_from_h.min(23)));
        self.quiet_to
            .set_selected(u32::from(alerts.quiet_to_h.min(23)));
        form::set_live(&self.quiet_rows.each_ref(), alerts.quiet);
        form::set_live(&self.context_rows.each_ref(), alerts.context_quiet);
        self.context.set_active(alerts.context_quiet);
        for (switch, on) in [
            (&self.sharing, alerts.quiet_when_sharing),
            (&self.mirrored, alerts.quiet_when_mirrored),
            (&self.fullscreen, alerts.quiet_when_fullscreen),
            (&self.calls, alerts.quiet_in_calls),
        ] {
            switch.set_active(on);
        }
        if self.folder.text() != capture.folder {
            self.folder.set_text(&capture.folder);
        }
        self.after
            .set_selected(pos(After::ALL.iter().position(|a| *a == capture.after)));
        self.annotate.set_active(capture.annotate);
        form::set_source(
            &self.status,
            settings.alerts.is_some() || settings.capture.is_some(),
            &describe(&alerts, &capture),
        );
    }
}

pub struct AlertsPane {
    root: gtk4::Box,
    state: Rc<State>,
}

impl AlertsPane {
    pub fn new() -> Self {
        let root = form::pane();

        let settings = store::current();
        let alerts = settings.alerts();
        let capture = settings.capture();

        let popups = section_box(
            "Notifications",
            "The popup stack. A change takes effect on the next card; the ones on screen keep their place.",
        );
        let linger_labels: Vec<&str> = Linger::ALL.iter().map(|l| l.label()).collect();
        let (row_linger, linger) = dropdown_row(
            "Linger",
            "How long a card with no timeout of its own stays. Longer text stays longer; critical cards stay until dismissed.",
            &linger_labels,
        );
        form::subtitle(&row_linger, "How long a popup stays");
        popups.append(&row_linger);
        let corner_labels: Vec<&str> = Corner::ALL.iter().map(|c| c.label()).collect();
        let (row_corner, corner) =
            dropdown_row("Corner", "Where the stack grows from.", &corner_labels);
        popups.append(&row_corner);
        let (row_stack, stack) = scale_row(
            "Stack",
            "Cards shown at full size before older ones collapse behind them.",
            (1.0, 5.0, 1.0),
            |v| format!("{v:.0}"),
        );
        form::subtitle(&row_stack, "Popups shown at full size");
        popups.append(&row_stack);

        let quiet_group = section_box(
            "Quiet hours",
            "Do Not Disturb arms itself at the start of the window and disarms at the end. Toggling it by hand inside the window is respected until then.",
        );
        let (row_quiet, quiet) = switch_row(
            "Quiet hours",
            "On, the schedule below drives Do Not Disturb.",
            alerts.quiet,
        );
        quiet_group.append(&row_quiet);
        let hours: Vec<String> = (0..24).map(|h| format!("{h:02}:00")).collect();
        let hours: Vec<&str> = hours.iter().map(String::as_str).collect();
        let (row_from, quiet_from) = dropdown_row("From", "Start of the window.", &hours);
        quiet_group.append(&row_from);
        let (row_to, quiet_to) = dropdown_row(
            "Until",
            "End of the window. Earlier than the start means it runs past midnight.",
            &hours,
        );
        quiet_group.append(&row_to);
        form::dependent(&[&row_from, &row_to]);

        let context_group = section_box(
            "Quiet by context",
            "Popups wait while one of these is true, and one card counts them when it ends. Urgent ones still show. The Do Not Disturb tile in the Helm says why; a click there lets popups through until it ends.",
        );
        let (row_context, context) = switch_row(
            "Hold popups",
            "On, the triggers below hold popups by themselves.",
            alerts.context_quiet,
        );
        form::subtitle(&row_context, "While any of the below is true");
        context_group.append(&row_context);
        let (row_sharing, sharing) = switch_row(
            "Screen shared",
            "A browser or a call app is sharing your screen. The volume and brightness card waits too, since it would be seen.",
            alerts.quiet_when_sharing,
        );
        context_group.append(&row_sharing);
        let (row_mirrored, mirrored) = switch_row(
            "Display mirrored",
            "Two screens show the same picture, as on a projector.",
            alerts.quiet_when_mirrored,
        );
        context_group.append(&row_mirrored);
        let (row_fullscreen, fullscreen) = switch_row(
            "Full screen",
            "A window fills the screen you are using.",
            alerts.quiet_when_fullscreen,
        );
        context_group.append(&row_fullscreen);
        let (row_calls, calls) = switch_row(
            "In a call",
            "The camera is on, or a call app or a browser is using the microphone. A guess from app names, so off by default.",
            alerts.quiet_in_calls,
        );
        form::subtitle(&row_calls, "A guess from app names");
        context_group.append(&row_calls);
        form::dependent(&[&row_sharing, &row_mirrored, &row_fullscreen, &row_calls]);

        let capture_group = section_box(
            "Capture",
            "What a screenshot becomes. The colour picker and recordings are not affected.",
        );
        let folder = gtk4::Entry::builder()
            .placeholder_text("~/Pictures/Screenshots")
            .text(&capture.folder)
            .build();
        swaypplet_ui::ui::entry::adopt(&folder, swaypplet_ui::ui::FieldSize::Normal);
        let folder_row = form::kind_row("Folder", &folder);
        folder_row.set_tooltip_text(Some(
            "Where shots are saved. Empty is ~/Pictures/Screenshots; a ~ is your home.",
        ));
        capture_group.append(&folder_row);
        let after_labels: Vec<&str> = After::ALL.iter().map(|a| a.label()).collect();
        let (row_after, after) = dropdown_row(
            "After a shot",
            "Save to the folder, copy to the clipboard, or both. The card offers Annotate, Open and Delete only for a saved file.",
            &after_labels,
        );
        capture_group.append(&row_after);
        let (row_annotate, annotate) = switch_row(
            "Annotate every shot",
            "Open the editor on each shot as it is kept. The unedited shot is kept first, so closing the editor loses nothing.",
            capture.annotate,
        );
        capture_group.append(&row_annotate);

        let reset = form::ResetButtons::new(
            "Put the system's choices back and drop the alerts and capture sections from the settings file.",
        );
        let (footer, status) = form::reset_footer(
            &reset,
            "The alerts and capture sections as theme/settings.nix holds them.",
            &["alerts", "capture"],
        );

        let state = Rc::new(State {
            linger: linger.clone(),
            corner: corner.clone(),
            stack: stack.clone(),
            quiet: quiet.clone(),
            quiet_from: quiet_from.clone(),
            quiet_to: quiet_to.clone(),
            quiet_rows: [row_from.clone(), row_to.clone()],
            context_rows: [
                row_sharing.clone(),
                row_mirrored.clone(),
                row_fullscreen.clone(),
                row_calls.clone(),
            ],
            context: context.clone(),
            sharing: sharing.clone(),
            mirrored: mirrored.clone(),
            fullscreen: fullscreen.clone(),
            calls: calls.clone(),
            folder: folder.clone(),
            after: after.clone(),
            annotate: annotate.clone(),
            status,
            guard: form::Sync::default(),
        });

        {
            let state = state.clone();
            linger.connect_selected_notify(move |d| {
                if let Some(l) = Linger::ALL.get(d.selected() as usize).copied() {
                    state.edit_alerts(|a| a.linger = l);
                }
            });
        }
        {
            let state = state.clone();
            corner.connect_selected_notify(move |d| {
                if let Some(c) = Corner::ALL.get(d.selected() as usize).copied() {
                    state.edit_alerts(|a| a.corner = c);
                }
            });
        }
        {
            let state = state.clone();
            stack.connect_value_changed(move |s| {
                let n = s.value().round() as u8;
                state.edit_alerts(|a| a.stack = n);
            });
        }
        {
            let state = state.clone();
            quiet.connect_active_notify(move |s| {
                let on = s.is_active();
                state.edit_alerts(|a| a.quiet = on);
            });
        }
        {
            let state = state.clone();
            quiet_from.connect_selected_notify(move |d| {
                let h = d.selected().min(23) as u8;
                state.edit_alerts(|a| a.quiet_from_h = h);
            });
        }
        {
            let state = state.clone();
            quiet_to.connect_selected_notify(move |d| {
                let h = d.selected().min(23) as u8;
                state.edit_alerts(|a| a.quiet_to_h = h);
            });
        }
        {
            type Field = fn(&mut Alerts, bool);
            let rows: [(&gtk4::Switch, Field); 5] = [
                (&context, |a, on| a.context_quiet = on),
                (&sharing, |a, on| a.quiet_when_sharing = on),
                (&mirrored, |a, on| a.quiet_when_mirrored = on),
                (&fullscreen, |a, on| a.quiet_when_fullscreen = on),
                (&calls, |a, on| a.quiet_in_calls = on),
            ];
            for (switch, field) in rows {
                let state = state.clone();
                switch.connect_active_notify(move |s| {
                    let on = s.is_active();
                    state.edit_alerts(|a| field(a, on));
                });
            }
        }
        {
            // On focus-out and Enter rather than per keystroke: a folder is
            // typed as a whole, and half a path is not a folder.
            let state = state.clone();
            let commit = Rc::new(move |e: &gtk4::Entry| {
                let text = e.text().trim().to_string();
                state.edit_capture(|c| c.folder = text.clone());
            });
            {
                let commit = commit.clone();
                folder.connect_activate(move |e| commit(e));
            }
            let focus = gtk4::EventControllerFocus::new();
            let entry = folder.clone();
            focus.connect_leave(move |_| commit(&entry));
            folder.add_controller(focus);
        }
        {
            let state = state.clone();
            after.connect_selected_notify(move |d| {
                if let Some(a) = After::ALL.get(d.selected() as usize).copied() {
                    state.edit_capture(|c| c.after = a);
                }
            });
        }
        {
            let state = state.clone();
            annotate.connect_active_notify(move |s| {
                let on = s.is_active();
                state.edit_capture(|c| c.annotate = on);
            });
        }
        {
            let state = state.clone();
            let undone = state.clone();
            reset.connect(
                move || {
                    store::reset::<Alerts>();
                    store::reset::<Capture>();
                    state.sync();
                },
                move || undone.sync(),
            );
        }

        root.append(&popups);
        root.append(&quiet_group);
        root.append(&context_group);
        root.append(&capture_group);
        root.append(&footer);
        state.sync();

        AlertsPane { root, state }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    pub fn refresh(&self) {
        self.state.sync();
    }
}

// ── Search ──────────────────────────────────────────────────────────────

use swaypplet_settings_kit::search::{Choice, Entry, row};

/// This tab's rows as the launcher finds them (`search.rs`). A row added
/// to the tab gets a line here; the test there fails until it does.
#[rustfmt::skip]
pub const SEARCH: &[Entry] = &[
    row("Notifications", "Linger", "How long a notification stays", &["notifications", "notification", "notification timeout", "duration", "popup", "toast", "dismiss"]).keys(&["alerts.linger"]).segmented("alerts.linger", &[Choice::new("Short", "short"), Choice::new("Normal", "normal"), Choice::new("Long", "long")]),
    row("Notifications", "Corner", "Where notifications appear", &["position", "notification position", "top right", "placement"]).keys(&["alerts.corner"]).segmented("alerts.corner", &[Choice::new("Top R", "top_right"), Choice::new("Top L", "top_left"), Choice::new("Bot R", "bottom_right"), Choice::new("Bot L", "bottom_left")]),
    row("Notifications", "Stack", "Cards shown before older ones fold", &["notifications", "count", "collapse"]).keys(&["alerts.stack"]).slider("alerts.stack", 1.0, 5.0, 1.0, 0, ""),
    row("Quiet hours", "Quiet hours", "Do Not Disturb on a schedule", &["do not disturb", "dnd", "silence", "mute notifications", "focus"]).keys(&["alerts.quiet"]).toggle("alerts.quiet"),
    row("Quiet hours", "From", "When quiet hours start", &["start", "begin"]).keys(&["alerts.quiet_from_h"]),
    row("Quiet hours", "Until", "When quiet hours end", &["end", "stop"]).keys(&["alerts.quiet_to_h"]),
    row("Capture", "Folder", "Where screenshots are saved", &["screenshot", "screenshots", "save location", "directory", "path"]).keys(&["capture.folder"]),
    row("Capture", "After a shot", "Save, copy, or both", &["screenshot", "clipboard", "copy", "save"]).keys(&["capture.after"]),
    row("Capture", "Annotate every shot", "Open the editor on each screenshot", &["annotate", "edit", "draw", "screenshot", "satty", "swappy"]).keys(&["capture.annotate"]).toggle("capture.annotate"),
    row("Quiet by context", "Hold popups", "Hold popups while presenting or in full screen", &["dnd", "do not disturb", "focus", "presenting", "quiet mode", "focus assist"]).keys(&["alerts.context_quiet"]).toggle("alerts.context_quiet"),
    row("Quiet by context", "Screen shared", "Quiet while the screen is shared", &["screen share", "screencast", "presenting", "meeting"]).keys(&["alerts.quiet_when_sharing"]).toggle("alerts.quiet_when_sharing"),
    row("Quiet by context", "Display mirrored", "Quiet while a display mirrors another", &["projector", "mirror", "duplicate", "presentation"]).keys(&["alerts.quiet_when_mirrored"]).toggle("alerts.quiet_when_mirrored"),
    row("Quiet by context", "Full screen", "Quiet while a window is full screen", &["fullscreen", "game", "video", "movie"]).keys(&["alerts.quiet_when_fullscreen"]).toggle("alerts.quiet_when_fullscreen"),
    row("Quiet by context", "In a call", "Quiet while the camera or a call app runs", &["call", "meeting", "camera", "microphone", "zoom", "teams"]).keys(&["alerts.quiet_in_calls"]).toggle("alerts.quiet_in_calls"),
];

#[cfg(test)]
mod search_anchors {
    /// Every entry of `SEARCH` names a row this pane builds, and every row
    /// it builds has an entry.
    #[test]
    fn the_search_table_matches_the_rows() {
        swaypplet_settings_kit::search::anchors::check(
            "alerts",
            super::SEARCH,
            &[include_str!("lib.rs")],
            &[],
        );
    }
}
