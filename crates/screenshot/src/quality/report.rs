//! `posture report`: a screenshot and a description, saved on this computer.
//!
//! The capture is the screenshot flow's own (the frozen-screen selector, or
//! the window grid); Escape there means "no picture", and the card opens
//! anyway, because a report of something that is not on screen any more is
//! still a report. The card is glass on its own namespace
//! (`Namespace::Report`), takes the keyboard while it is up, and says in
//! plain words that nothing is sent.
//!
//! Save hides the card at once and hands the rest to a worker thread: the
//! PNG encode and the files (`store.rs`). A notification then says where the
//! report is, or what went wrong.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;

use crate::screenshot::capture::Image;
use posture_notifyd::store::{StoreRef, store_add};
use posture_notifyd::{Notification, Urgency};
use posture_ui::shell::{Namespace, Surface};
use posture_ui::{
    ui,
    ui::{Kind, Text, Tone},
};

use super::body::{self, Output};
use super::store::{self, Filing, Kind as ReportKind};

/// What to capture before the card opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// Drag a rectangle; a click takes the output; Escape takes nothing.
    Region,
    /// Pick a window from the grid.
    Window,
    /// The focused output, no selector (for a binding, and the harness).
    Screen,
    /// No picture.
    None,
}

impl Area {
    pub fn parse(arg: Option<&str>) -> Area {
        match arg {
            Some("window") => Area::Window,
            Some("screen") | Some("output") => Area::Screen,
            Some("none") | Some("text") => Area::None,
            _ => Area::Region,
        }
    }
}

/// What the card hands to [`save`].
pub struct Draft {
    pub description: String,
    /// The picture, when there is one and the switch was left on.
    pub image: Option<Image>,
    pub attach_log: bool,
}

thread_local! {
    /// The open card. One at a time: a second `posture report` while one
    /// is up is a second press of the same key.
    static CARD: RefCell<Option<Surface>> = const { RefCell::new(None) };
    /// Notification id → the report's folder, for the Open button.
    static FOLDERS: RefCell<HashMap<u32, PathBuf>> = RefCell::new(HashMap::new());
}

/// Wire the notification's Open button. Called once, with the store.
pub fn install(store: &StoreRef) {
    store
        .borrow()
        .connect_action(|id, key| {
            if key != "open-report" {
                return;
            }
            if let Some(dir) = FOLDERS.with(|f| f.borrow().get(&id).cloned()) {
                if let Err(e) = open(&dir) {
                    log::warn!("report: {e}");
                }
            }
        })
        .forever();
}

/// Show a report's folder in the file manager.
pub fn open(dir: &Path) -> Result<(), String> {
    let uri = gtk4::gio::File::for_path(dir).uri();
    gtk4::gio::AppInfo::launch_default_for_uri(&uri, None::<&gtk4::gio::AppLaunchContext>)
        .map_err(|e| format!("Could not open {}: {e}", dir.display()))
}

/// Capture, then the card.
pub fn start(app: &gtk4::Application, store: &StoreRef, area: Area) {
    if CARD.with(|c| c.borrow().is_some()) {
        return;
    }
    let app_c = app.clone();
    let store = store.clone();
    let then = move |image: Option<Image>| open_card(&app_c, &store, image);
    match area {
        Area::None => then(None),
        Area::Window => crate::screenshot::window::pick(app, then),
        Area::Region => crate::screenshot::select::region(
            app,
            crate::screenshot::select::Mode::Region,
            move |selection| then(selection.map(|s| s.image)),
        ),
        Area::Screen => posture_base_core::spawn::spawn_work(
            || {
                let output = posture_base_core::sway::ipc::focused_output()?;
                crate::screenshot::capture::output(&output)
                    .map_err(|e| log::warn!("report: {e}"))
                    .ok()
            },
            then,
        ),
    }
}

fn open_card(app: &gtk4::Application, store: &StoreRef, image: Option<Image>) {
    let store = store.clone();
    let surface = card(app, image, move |draft| save(&store, draft));
    CARD.with(|c| c.replace(Some(surface)));
}

/// Build and show the card; `on_save` gets the draft when Save is pressed.
/// The preview harness calls this with a picture of its own.
pub fn card(
    app: &gtk4::Application,
    image: Option<Image>,
    on_save: impl Fn(Draft) + 'static,
) -> Surface {
    let surface = Surface::builder(app, Namespace::Report)
        .keyboard(gtk4_layer_shell::KeyboardMode::Exclusive)
        .card(ui::Card::Floating)
        .width(520)
        .build();
    let window = surface.window().clone();

    let content = ui::vbox(4);
    ui::pad(&content, 5);
    content.append(&ui::overline("Report a problem", Tone::Muted));

    // The picture, as big as the card's width allows and no taller than a
    // third of a screen.
    let picture = image.as_ref().map(|image| {
        let texture = crate::screenshot::deliver::texture(image);
        let pic = gtk4::Picture::for_paintable(&texture);
        pic.set_content_fit(gtk4::ContentFit::Contain);
        pic.set_can_shrink(true);
        let frame = ui::thumb();
        frame.set_halign(gtk4::Align::Fill);
        frame.set_size_request(-1, 220);
        pic.set_hexpand(true);
        frame.append(&pic);
        content.append(&frame);
        frame
    });

    let prompt = ui::text(
        "What went wrong, and what did you expect?",
        Text::Label,
        Tone::Muted,
    );
    prompt.set_xalign(0.0);
    content.append(&prompt);
    let (area, view) = ui::text_area(5);
    content.append(&area);
    if let Ok(seed) = std::env::var("POSTURE_REPORT_TEXT") {
        view.buffer().set_text(&seed);
    }

    // A group, so the rows' own inset reads as a block of options.
    let switches = ui::group(0);
    let (shot_row, shot) = ui::switch_row(
        "Attach screenshot",
        if image.is_some() {
            "The picture above, as a PNG"
        } else {
            "No picture was taken"
        },
    );
    shot.set_active(image.is_some());
    shot.set_sensitive(image.is_some());
    switches.append(&shot_row.root);
    let (log_row, log) = ui::switch_row(
        "Attach recent log",
        &format!("The last {} lines this shell logged", super::LOG_LINES),
    );
    log.set_active(true);
    switches.append(&log_row.root);
    content.append(&switches);
    if let Some(frame) = &picture {
        let frame = frame.clone();
        shot.connect_active_notify(move |s| {
            frame.set_opacity(if s.is_active() { 1.0 } else { 0.4 })
        });
    }

    let note = ui::text(
        "Stays on this computer: the report, the picture and the log are saved in a folder that only you can open. Nothing is sent.",
        Text::Caption,
        Tone::Muted,
    );
    note.set_wrap(true);
    note.set_max_width_chars(60);
    note.set_xalign(0.0);
    content.append(&note);

    let buttons = ui::hbox(3);
    buttons.set_halign(gtk4::Align::End);
    let cancel = ui::button("Cancel", Kind::Secondary);
    let save_b = ui::button("Save", Kind::Primary);
    buttons.append(&cancel);
    buttons.append(&save_b);
    content.append(&buttons);

    surface.card().append(&content);
    surface.set_content(&content);

    let image = Rc::new(image);
    let on_save = Rc::new(on_save);
    let submit = {
        let view = view.clone();
        let shot = shot.clone();
        let log = log.clone();
        let image = image.clone();
        let surface = surface.clone();
        move || {
            let buffer = view.buffer();
            let description = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            let draft = Draft {
                description,
                image: if shot.is_active() {
                    (*image).clone()
                } else {
                    None
                },
                attach_log: log.is_active(),
            };
            surface.hide();
            on_save(draft);
        }
    };
    let submit = Rc::new(submit);
    {
        let submit = submit.clone();
        save_b.connect_clicked(move |_| submit());
    }
    {
        let surface = surface.clone();
        cancel.connect_clicked(move |_| surface.hide());
    }
    let keys = gtk4::EventControllerKey::new();
    // Capture, so Ctrl+Enter reaches the card before the text view takes
    // Enter as a new line.
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let surface = surface.clone();
        let submit = submit.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if key == gtk4::gdk::Key::Escape {
                surface.hide();
                return glib::Propagation::Stop;
            }
            let enter = key == gtk4::gdk::Key::Return || key == gtk4::gdk::Key::KP_Enter;
            if enter && mods.contains(gtk4::gdk::ModifierType::CONTROL_MASK) {
                submit();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);
    // Dropped once faded out: the surface's teardown (docs/design-system.md §6.1).
    surface.connect_hidden(|| {
        let surface = CARD.with(|c| c.borrow_mut().take());
        glib::idle_add_local_once(move || drop(surface));
    });

    surface.show();
    window.present();
    view.grab_focus();

    // Harness hook: the nested session has no keyboard, so
    // `POSTURE_REPORT_SAVE=1` presses Save after two seconds, down the
    // same path the button takes.
    if std::env::var("POSTURE_REPORT_SAVE").is_ok_and(|v| !v.is_empty()) {
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || submit());
    }
    surface
}

/// Save the draft on a worker, and say so in a notification.
pub fn save(store: &StoreRef, draft: Draft) {
    let home = super::home();
    let log: Vec<String> = if draft.attach_log {
        posture_base_core::logring::tail(super::LOG_LINES)
            .iter()
            .map(|l| super::redact(l, &home))
            .collect()
    } else {
        Vec::new()
    };
    let mode = match posture_ui::theme::shown().mode {
        posture_tokens::Mode::Dark => "dark",
        posture_tokens::Mode::Light => "light",
    };
    let store = store.clone();
    posture_base_core::spawn::spawn_work(
        move || write(&store::root(), &draft, &log, mode),
        move |result| {
            let (summary, body, dir) = match result {
                Ok(dir) => (
                    "Report saved".to_string(),
                    format!(
                        "On this computer, in {}",
                        super::redact(&dir.display().to_string(), &super::home())
                    ),
                    Some(dir),
                ),
                Err(e) => {
                    log::error!("report: {e}");
                    ("Report not saved".to_string(), e, None)
                }
            };
            let id = store_add(
                &store,
                Notification {
                    app_name: "Report".into(),
                    timestamp: std::time::SystemTime::now(),
                    summary,
                    body,
                    actions: dir
                        .iter()
                        .map(|_| ("open-report".to_string(), "Open".to_string()))
                        .collect(),
                    urgency: Urgency::Normal,
                    expire_timeout: 10_000,
                    resident: true,
                    ..Default::default()
                },
            );
            if let Some(dir) = dir {
                FOLDERS.with(|f| {
                    let mut f = f.borrow_mut();
                    // A handful is all a history can still show a button for.
                    if f.len() > 8 {
                        f.clear();
                    }
                    f.insert(id, dir);
                });
            }
        },
    );
}

/// The worker half of [`save`]: the report's folder.
fn write(root: &Path, draft: &Draft, log: &[String], mode: &str) -> Result<PathBuf, String> {
    let png = draft
        .image
        .as_ref()
        .map(|i| crate::screenshot::deliver::texture(i).save_to_png_bytes());
    store::save(
        root,
        &Filing {
            kind: ReportKind::Report,
            signature: None,
            title: body::report_title(&draft.description),
            rev: super::rev().to_string(),
            text: body::report_text(&draft.description, mode, &outputs()),
            log,
            picture: png.as_deref(),
        },
    )
    .map(|saved| saved.dir)
    .map_err(|e| format!("could not save in {}: {e}", root.display()))
}

/// The outputs as sway reports them: fractional scale included, which GDK
/// 4.12 rounds.
fn outputs() -> Vec<Output> {
    let Ok(mut conn) = posture_base_core::sway::ipc::connect() else {
        return Vec::new();
    };
    conn.get_outputs()
        .map(|outs| {
            outs.into_iter()
                .filter(|o| o.active)
                .map(|o| Output {
                    name: o.name,
                    width: o.current_mode.map_or(o.rect.width, |m| m.width),
                    height: o.current_mode.map_or(o.rect.height, |m| m.height),
                    scale: o.scale.unwrap_or(1.0),
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_report_area_is_a_region() {
        assert_eq!(Area::parse(None), Area::Region);
        assert_eq!(Area::parse(Some("window")), Area::Window);
        assert_eq!(Area::parse(Some("screen")), Area::Screen);
        assert_eq!(Area::parse(Some("none")), Area::None);
    }

    /// Everything Save does off the main thread, in a process with an empty
    /// PATH and no network.
    #[test]
    fn a_report_is_saved_with_no_network_and_no_programs() {
        let name = "a_report_is_saved_with_no_network_and_no_programs";
        if !super::super::store::tests::offline(name) {
            return;
        }
        let draft = Draft {
            description: "The clock overlaps".into(),
            image: Some(Image {
                width: 1,
                height: 1,
                pixels: vec![255; 4],
            }),
            attach_log: true,
        };
        let dir = write(&store::root(), &draft, &["a line".into()], "dark").unwrap();
        assert!(dir.starts_with(std::env::var("XDG_STATE_HOME").unwrap()));
        let png = std::fs::read(dir.join("screenshot.png")).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert!(dir.join("log.txt").exists());
        assert_eq!(
            store::list(&store::root())[0].entry.title,
            "The clock overlaps"
        );
    }
}
