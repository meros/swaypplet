mod command;
pub mod preview;
pub mod settings_cli;
mod surfaces;
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use gio::prelude::*;
use gtk4::Application;
use gtk4::glib;

use command::{JumpAction, KeybindsAction, PanelCommand, PinAction};
use posture_bar::BarManager;
use posture_base_core::sway::ipc::SwayService;
use posture_jump::jump::Jump;
use posture_jump::keybinds::Keybinds;
use posture_launcher::Launcher;
use posture_notifications::stack::PopupManager;
use posture_notifyd::dbus;
use posture_notifyd::store::NotificationStore;
use posture_osd::{Osd, OsdCommand};
use posture_ui::shell::{Namespace, Surface};
use posture_ui::theme;

const APP_ID: &str = "dev.posture.panel";

/// The unit that owns the panel process. Nothing else may start one.
const PANEL_UNIT: &str = "posture.service";

/// The panel's layer surface: Aperture Phase V3 Spatial Director, a full-output
/// multi-slab Liquid Glass surface covering exclusive zones so `#viewfinder`
/// and every polymorphic stage slab float freely without an outer card wrapper.
pub(crate) fn panel_surface(app: &gtk4::Application) -> Surface {
    Surface::builder(app, Namespace::Panel)
        .fill()
        .over_exclusive_zones()
        .keyboard(gtk4_layer_shell::KeyboardMode::Exclusive)
        .multi_card()
        .build()
}

struct AppState {
    /// The first activation has built the process's surfaces.
    built: bool,
    /// The Helm, built at startup and kept, and settings, built on open
    /// and dropped once closed (`surfaces.rs`); settings is shown instead
    /// of the Helm, never with it.
    surfaces: Option<Rc<surfaces::Surfaces>>,
    osd: Option<Osd>,
    launcher: Option<Launcher>,
    keybinds: Option<Rc<Keybinds>>,
    jump: Option<Rc<Jump>>,
    pins: Option<posture_jump::jump::pin::Pins>,
    labels: Option<posture_label::Labels>,
    /// Keep-alive only: the bar follows monitor hotplug by itself and has
    /// no external control surface.
    _bar: Option<Rc<BarManager>>,
}

/// The Helm's key (`Surfaces::toggle_panel`). Nothing before the first
/// activation.
fn toggle_panel(state: &RefCell<AppState>) {
    if let Some(surfaces) = surfaces(state) {
        surfaces.toggle_panel();
    }
}

/// The Helm and settings, once the first activation has made the holder.
/// Cloned out, so nothing holds the state's borrow while a surface is
/// built or shown.
fn surfaces(state: &RefCell<AppState>) -> Option<Rc<surfaces::Surfaces>> {
    state.borrow().surfaces.clone()
}

/// Build the panel's surfaces if `built` says this one is not there yet:
/// the first request of a session activates, which builds them all. The
/// state is not borrowed across the activation, which borrows it itself.
fn ensure_built(
    app: &gtk4::Application,
    state: &RefCell<AppState>,
    built: impl Fn(&AppState) -> bool,
) {
    if !built(&state.borrow()) {
        app.activate();
    }
}

/// Write `text` to the terminal of the process that sent the command.
/// (`print_literal` is gio 2.80's; this is the same call through `%s`.)
fn print_to(cmdline: Option<&gio::ApplicationCommandLine>, text: &str) {
    use glib::translate::ToGlibPtr;
    let Some(cmdline) = cmdline else {
        log::info!("{}", text.trim_end());
        return;
    };
    let Ok(text) = std::ffi::CString::new(text) else {
        return;
    };
    // SAFETY: a live command line, a constant format and a C string that
    // outlives the call.
    unsafe {
        gio::ffi::g_application_command_line_print(
            cmdline.to_glib_none().0,
            c"%s".as_ptr(),
            text.as_ptr(),
        );
    }
}

/// The leak check: a census once the panel has settled, then one an hour,
/// logged at error level when the live widget count has grown past what any
/// open surface explains (`census::Watch`). The journal then names the type
/// that leaks, hours before the memory would.
fn watch_census() {
    /// Every surface open at once is a few thousand widgets; a leak passes
    /// this within the hour it starts.
    const LIMIT: u64 = 10_000;
    let watch = Rc::new(RefCell::new(posture_base_gtk::census::Watch::new(LIMIT)));
    glib::timeout_add_seconds_local_once(600, move || {
        watch.borrow_mut().tick();
        glib::timeout_add_seconds_local(3600, move || {
            watch.borrow_mut().tick();
            glib::ControlFlow::Continue
        });
    });
    // The time series: one line every five minutes under its own target
    // (`RUST_LOG=…,posture::metrics=info`), so `journalctl -t posture
    // -g metrics` shows the slope of memory and widgets without a debugger.
    glib::timeout_add_seconds_local(300, || {
        let (rss, anon) = memory_mb().unwrap_or_default();
        let widgets = if posture_base_gtk::census::counting() {
            posture_base_gtk::census::widgets(&posture_base_gtk::census::snapshot())
        } else {
            0
        };
        let grown = posture_base_gtk::census::since_start().unwrap_or_default();
        log::info!(target: "posture::metrics", "rss_mb={rss} anon_mb={anon} widgets={widgets} {grown}");
        glib::ControlFlow::Continue
    });
}

/// Resident and anonymous memory of this process in MB, from
/// /proc/self/status (`VmRSS`, `RssAnon`).
fn memory_mb() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = |key: &str| -> Option<u64> {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))?
            .trim()
            .trim_end_matches("kB")
            .trim()
            .parse()
            .ok()
    };
    Some((kb("VmRSS:")? / 1024, kb("RssAnon:")? / 1024))
}

/// Show `cmd` on the OSD, and bring the panel's slider for it up to date.
fn trigger_osd(st: &AppState, cmd: OsdCommand) {
    if let Some(ref osd) = st.osd {
        osd.trigger(&cmd);
    }
    // Only a Helm that is built: one that is not reads the levels when
    // it is.
    let Some(panel) = st.surfaces.as_ref().and_then(|s| s.panel_if_built()) else {
        return;
    };
    match cmd {
        OsdCommand::OutputVolumeRaise
        | OsdCommand::OutputVolumeLower
        | OsdCommand::OutputVolumeMuteToggle
        | OsdCommand::InputVolumeMuteToggle => panel.refresh_audio(),
        OsdCommand::BrightnessRaise | OsdCommand::BrightnessLower => panel.refresh_brightness(),
        OsdCommand::CapsLock | OsdCommand::NumLock | OsdCommand::ScrollLock => {}
    }
}

/// Does something already own [`APP_ID`] on the session bus?
///
/// Asked over the bus rather than by registering our own `GApplication`,
/// because registering is not a question: the first process to ask *becomes*
/// the owner, which is the whole problem below. On any error this answers
/// "yes" — a client that cannot reach the bus should fail the way it always
/// did, not start a second panel.
/// How the display profiles say an apply failed: a card from "Displays".
pub(crate) fn displays_notify(
    store: &posture_notifyd::store::StoreRef,
) -> impl Fn(&str, &str) + 'static {
    let store = store.clone();
    move |summary, body| {
        posture_notifyd::store::store_add(
            &store,
            posture_notifyd::Notification {
                app_name: "Displays".into(),
                summary: summary.into(),
                body: body.into(),
                urgency: posture_notifyd::Urgency::Normal,
                expire_timeout: 8000,
                // `Default` leaves the epoch, which the card shows as its age.
                timestamp: std::time::SystemTime::now(),
                ..Default::default()
            },
        );
    }
}

fn panel_listening() -> bool {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return true;
    };
    let reply = bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(APP_ID,).to_variant()),
        Some(glib::VariantTy::new("(b)").unwrap()),
        gio::DBusCallFlags::NONE,
        1000,
        gio::Cancellable::NONE,
    );
    match reply {
        Ok(reply) => reply.child_value(0).get::<bool>().unwrap_or(true),
        Err(e) => {
            log::warn!("NameHasOwner({APP_ID}) failed: {e}");
            true
        }
    }
}

/// A subcommand is a request to the running shell, never a way to start one.
///
/// `GApplication`'s default is the opposite: the first process to register
/// becomes the primary instance, so `posture keybinds show` with no panel
/// up quietly *became* the panel. Everything downstream of that went wrong at
/// once — the shell ran outside `posture.service` with its logs sent to the
/// caller's /dev/null; the unit's own restart found the bus name taken,
/// dispatched as a remote instance and exited 0, so systemd reported
/// `inactive` while a panel was on screen; and the Super-hold watcher that
/// had run the client waits for it to return, so it never read another key
/// and the sheet stayed up until the process was killed.
///
/// So a client that finds nobody home asks systemd for the panel and leaves.
/// The keypress that prompted it is dropped — the next one lands on a real
/// panel, which is the cheap half of the trade.
fn defer_to_service() -> bool {
    if panel_listening() {
        return false;
    }
    // A test run (POSTURE_DRY_SESSION, dev/render.sh) does not start the
    // person's own panel unit through their user manager: `queue` says so
    // and skips it.
    log::warn!("no panel owns {APP_ID}; starting {PANEL_UNIT} rather than becoming one");
    // Queued: nothing here waits on the unit, and the caller may be a
    // watcher loop that must get its thread back.
    let unit = posture_system::systemd::Unit::user(PANEL_UNIT);
    if let Err(e) = unit.queue(posture_system::systemd::Verb::Start) {
        log::warn!("could not start {PANEL_UNIT}: {e}");
    }
    true
}

/// Do what one `posture <words>` asks, whether it came as a command line
/// over D-Bus (`cmdline`, which `census` prints to) or as a sway binding
/// event (`None`: printed output goes to the log).
fn dispatch(
    app: &gtk4::Application,
    state: &Rc<RefCell<AppState>>,
    store: &Rc<RefCell<NotificationStore>>,
    command: PanelCommand,
    cmdline: Option<&gio::ApplicationCommandLine>,
) {
    match command {
        PanelCommand::Launcher => {
            ensure_built(app, state, |st| st.launcher.is_some());
            if let Some(ref launcher) = state.borrow().launcher {
                launcher.toggle();
            }
        }
        PanelCommand::Jump(action) => {
            // Every press is its own client, so the surface has to exist
            // already: activating here would build it after the keypress
            // that wanted it. On a cold session `defer_to_service` has
            // started the panel by now and this first press is simply
            // dropped, which is the same trade the keybind sheet makes.
            if let Some(ref jump) = state.borrow().jump {
                match action {
                    JumpAction::Step => jump.step(),
                    JumpAction::StepBack => jump.step_back(),
                    JumpAction::Cancel => jump.cancel(),
                    JumpAction::Pin => jump.pin(),
                }
            }
        }
        PanelCommand::Label(rest) => {
            // Like `jump`, a request to the running panel: a cold session
            // has no pill yet and the first press is dropped.
            if let Some(ref labels) = state.borrow().labels {
                let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
                labels.command(&rest);
            }
        }
        PanelCommand::Pin(action) => {
            let Some(pins) = state.borrow().pins.clone() else {
                return;
            };
            match action {
                PinAction::Region(area) => {
                    posture_base_core::spawn::spawn_work(
                        move || {
                            let output = posture_base_core::sway::ipc::focused_output()?;
                            let tree = posture_base_core::sway::ipc::connect()
                                .ok()?
                                .get_tree()
                                .ok()?;
                            Some((
                                posture_jump::jump::scene::window_at(&tree, &output, area)?,
                                output,
                            ))
                        },
                        move |found| {
                            if let Some((region, output)) = found {
                                pins.pin_region(region, Some(output));
                            }
                        },
                    );
                }
                // Drag a rectangle on the frozen screen, and pin that
                // piece of the window under it.
                PinAction::SelectRegion => {
                    posture_screenshot::screenshot::select::region(
                        app,
                        posture_screenshot::screenshot::select::Mode::Region,
                        move |selection| {
                            let Some(selection) = selection else { return };
                            let Some(area) = selection.area else { return };
                            let output = selection.output.clone();
                            posture_base_core::spawn::spawn_work(
                                {
                                    let output = output.clone();
                                    move || {
                                        let tree = posture_base_core::sway::ipc::connect()
                                            .ok()?
                                            .get_tree()
                                            .ok()?;
                                        posture_jump::jump::scene::window_at(&tree, &output, area)
                                    }
                                },
                                move |region| {
                                    if let Some(region) = region {
                                        pins.pin_region(region, Some(output));
                                    }
                                },
                            );
                        },
                    );
                }
                PinAction::Focused => pins.toggle_focused(),
            }
        }
        PanelCommand::Screenshot(kind) => {
            let shot = posture_screenshot::screenshot::Shot::parse(kind.as_deref());
            ensure_built(app, state, |st| st.built);
            posture_screenshot::screenshot::take(app, store, shot);
        }
        PanelCommand::Report(area) => {
            // A screenshot and a description, on their way to an issue.
            let area = posture_screenshot::quality::report::Area::parse(area.as_deref());
            ensure_built(app, state, |st| st.built);
            posture_screenshot::quality::report::start(app, store, area);
        }
        PanelCommand::Census { windows } => {
            // Printed to the caller's terminal, not the journal.
            if windows && posture_base_gtk::census::counting() {
                print_to(
                    cmdline,
                    &posture_base_gtk::census::render_by_window(|w| {
                        use gtk4_layer_shell::LayerShell;
                        let ns = w
                            .namespace()
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| w.type_().name().to_string());
                        // The Helm and settings share a namespace: the
                        // card's class tells them apart.
                        match posture_ui::ui::card::own_class(w.upcast_ref()) {
                            Some(card) => format!("{ns}/{card}"),
                            None => ns,
                        }
                    }),
                );
            } else if posture_base_gtk::census::counting() {
                let counts = posture_base_gtk::census::snapshot();
                if let Some(line) = posture_base_gtk::census::since_start() {
                    print_to(cmdline, &format!("{line}\n"));
                }
                print_to(
                    cmdline,
                    &format!(
                        "{} live widgets\n{}",
                        posture_base_gtk::census::widgets(&counts),
                        posture_base_gtk::census::render(&counts)
                    ),
                );
            } else {
                print_to(cmdline, "the census is not installed in this process\n");
            }
        }
        PanelCommand::Page(prefix) => {
            ensure_built(app, state, |st| st.built);
            // A settings prefix opens settings, as Enter on it in the
            // omnibox does; anything else goes to the Helm.
            if let Some(surfaces) = surfaces(state) {
                match posture_panel::settings_route(&prefix) {
                    Some(open) => surfaces.open_settings(open),
                    None => surfaces.panel().open_page(&prefix),
                }
            }
        }
        PanelCommand::Keybinds(action) => {
            ensure_built(app, state, |st| st.keybinds.is_some());
            if let Some(ref keybinds) = state.borrow().keybinds {
                match action {
                    KeybindsAction::Show => keybinds.show(),
                    KeybindsAction::Hide => keybinds.hide(),
                    KeybindsAction::Reload => keybinds.invalidate(),
                    KeybindsAction::Toggle => keybinds.toggle(),
                }
            }
        }
        PanelCommand::Osd(cmd) => {
            ensure_built(app, state, |st| st.osd.is_some());
            trigger_osd(&state.borrow(), cmd);
        }
        PanelCommand::BadOsd(words) => log::warn!("Unknown OSD command: {words:?}"),
        // Super+Space (the nixos repo's sway.nix): sway's binding event
        // for `nop posture toggle`, or a `posture toggle` client over
        // D-Bus. Never a signal to a pid file's pid: a second activation
        // shows or hides the panel.
        PanelCommand::Toggle | PanelCommand::Activate => app.activate(),
        PanelCommand::Unknown(word) => {
            // Kept as it always was: an unknown word shows or hides the
            // panel. Said here, so a typo in a keybind is findable.
            log::warn!("Unknown command {word:?}; toggling the panel");
            app.activate();
        }
    }
}

pub fn run() {
    // Only the bare `posture` invocation — the unit's own ExecStart — is
    // allowed to be the panel.
    if std::env::args().nth(1).is_some() && defer_to_service() {
        return;
    }

    // The launcher searches the settings: hand it the panes' tables.
    posture_settings::install_search();

    let app = Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    let state: Rc<RefCell<AppState>> = Rc::new(RefCell::new(AppState {
        built: false,
        surfaces: None,
        osd: None,
        launcher: None,
        keybinds: None,
        jump: None,
        pins: None,
        labels: None,
        _bar: None,
    }));

    // Shared notification store — lives on the GTK main thread (Rc, no Arc)
    let store = Rc::new(RefCell::new(NotificationStore::new()));

    let state_clone = state.clone();
    let store_startup = store.clone();
    app.connect_startup(move |app| {
        // Before the first resolution: this process resolves `auto` for
        // every other one (`theme::own_mode`).
        theme::own_mode();
        theme::load_css();
        posture_base_gtk::frame_stats::init();
        // Count live widgets per type (`posture census`, the leak check).
        posture_base_gtk::census::install();
        watch_census();

        // The settings file into its live copy, before anything that observes
        // it (the bar's clock, the OSD route) is built; then followed, so a
        // `posture settings set` from a keybind lands here too.
        posture_model::store::init();
        posture_model::store::follow_file();

        // Put the saved glass override and the saved wallpaper back on the
        // compositor. The sway config has already applied the system material
        // and its own wallpaper by now, so both are no-ops on a session that
        // has never been tuned — which is why they are plain calls rather
        // than something the settings pane has to remember to do the first
        // time it is opened.
        posture_ui::glass::apply_saved();
        posture_system::wallpaper::apply_saved();

        // The wallpaper's hue for `look.tint`. This process is the only one
        // that samples it (`theme::wallpaper::follow_settings`, for why);
        // every other one reads the file it leaves behind. Then follow the
        // theme inputs: the stylesheet, sway's borders, and the glass, which
        // the theme hands back here because sending it is the settings'.
        posture_ui::theme::wallpaper::follow_settings();
        theme::watch(posture_ui::glass::apply_saved_for);
        // Apps follow the mode, the accent, contrast and motion
        // (`theme::apps`); the bar process watches the theme too, but only
        // this one publishes.
        theme::publish_to_apps();

        // The night light: this process holds the gamma tables, from the
        // same sun the automatic mode follows.
        posture_ambient::gamma::follow_settings();

        // The animated wallpaper slows to a stop or goes black on battery when
        // the Look tab says so; this process owns the battery reading and the
        // theme it darkens.
        posture_ambient::wallpaper_battery::follow(app);

        // Display profiles: kanshi's job, matched against the outputs the
        // compositor reports and applied in one step (`posture_displays`).
        posture_displays::start(displays_notify(&store_startup));

        // An extra screen for a TV (`posture_cast`); this removes one the
        // panel before this one left behind.
        posture_cast::start();

        // Keyboard, touchpad and mouse: the saved `input` section on sway,
        // again after a hotplug or a reload (`posture_devices::input`).
        posture_devices::input::follow();

        // Start D-Bus notification server
        dbus::start_server(store_startup.clone());

        // Picker server: `posture dmenu` clients hand their request to
        // this warm process instead of cold-starting GTK.
        posture_dmenu::start_server(app);
        // The same for `posture share`, the screen sharing chooser.
        posture_share::start_server(app);

        // SIGUSR1 toggles panel visibility
        let s = state_clone.clone();
        posture_base_core::glib_unix::signal_add_local(10 /* SIGUSR1 */, move || {
            toggle_panel(&s);
            glib::ControlFlow::Continue
        });

        // SIGUSR2 toggles launcher
        let s = state_clone.clone();
        posture_base_core::glib_unix::signal_add_local(12 /* SIGUSR2 */, move || {
            if let Some(ref launcher) = s.borrow().launcher {
                launcher.toggle();
            }
            glib::ControlFlow::Continue
        });

        // Written only after both signal handlers are installed, so a
        // `kill -USR1/-USR2` that lands as soon as the pid file exists can't
        // hit the default (terminating) disposition.
        let _ = fs::write(
            posture_base_core::pid::file_path(),
            std::process::id().to_string(),
        );
    });

    let state_clone = state.clone();
    let store_activate = store.clone();
    app.connect_activate(move |app| {
        if state_clone.borrow().built {
            toggle_panel(&state_clone);
            return;
        }
        let mut st = state_clone.borrow_mut();
        st.built = true;

        // ── Main panel window ────────────────────────────────────────────────

        // One connection to the sound server for the whole process: the
        // panel section reads it, and (BAR_VISION increment 7) the hazard
        // lane's microphone glyph reads the same snapshot.
        let audio = posture_audio::AudioService::start();

        // The Helm is built just after startup and kept; settings is built
        // when it opens and dropped once it stays closed (`surfaces.rs`).
        // The services the Helm reads start now, once.
        let surfaces = surfaces::Surfaces::new(
            app,
            store_activate.clone(),
            posture_panel::HelmServices::start(audio.clone()),
        );
        st.surfaces = Some(surfaces.clone());
        surfaces.prewarm();

        // ── Popup manager ────────────────────────────────────────────────────
        let popups = PopupManager::register(app, store_activate.clone());
        posture_notifyd::quiet::install(store_activate.clone());

        // ── OSD overlay ──────────────────────────────────────────────────────
        let osd = Osd::new(app);
        osd.set_audio(audio.clone());

        // ── Launcher ────────────────────────────────────────────────────────
        let launcher = Launcher::new(app);
        // A settings row found from the launcher card opens in the panel,
        // which holds the settings.
        {
            let surfaces = Rc::downgrade(&surfaces);
            launcher.set_on_setting(move |id| {
                if let Some(surfaces) = surfaces.upgrade() {
                    surfaces.panel().open_setting(id);
                }
            });
        }

        // ── Keybinding sheet ────────────────────────────────────────────────
        let keybinds = Keybinds::new(app);

        // ── Jump: Super+Tab, back through the workspaces you came from ──────
        let jump = Jump::new(app);

        // ── Pins: a workspace kept in sight, live, in a corner ──────────────
        let pins = posture_jump::jump::pin::Pins::new(app);
        {
            let pins = pins.clone();
            jump.set_pin(move |workspace| pins.toggle(workspace));
        }
        {
            let osd = osd.clone();
            pins.set_notice(move |icon, label| osd.notice(icon, label));
        }

        // Screenshot card buttons (Annotate / Open / Delete). Registered on
        // activate rather than startup because the editor needs the
        // application to parent its window to.
        posture_screenshot::screenshot::install(app, &store_activate);
        // The report notification's Open button (crates/screenshot/src/quality/report.rs).
        posture_screenshot::quality::report::install(&store_activate);

        // ── Native bar (one card per output, crates/bar/src/) ──────────────────────
        // POSTURE_NO_BAR=1 skips it so an external bar (waybar) can keep
        // the strip — the nixos side sets this only during the migration
        // window. Delete the guard once waybar is gone from the config.
        let mut sway_model = None;
        if std::env::var_os("POSTURE_NO_BAR").is_none_or(|v| v != "1") {
            // In-process hosting: the start button toggles the panel
            // directly instead of the standalone bar's SIGUSR1 fallback.
            let toggle: Rc<dyn Fn()> = {
                let surfaces = Rc::downgrade(&surfaces);
                Rc::new(move || {
                    if let Some(surfaces) = surfaces.upgrade() {
                        surfaces.panel().toggle();
                    }
                })
            };
            let sway = SwayService::start();
            sway_model = Some(sway.clone());
            // Once: the compositor keeps it over a reload.
            posture_base_core::sway::ipc::run_commands(
                posture_ui::shell::Namespace::without_windows_commands(),
            );
            pins.set_sway(sway.clone());
            popups.set_sway(sway.clone());
            // A `swaymsg reload` puts every layer_effects and the window
            // borders back to the config, so the glass tuned in the settings pane would last only until
            // the next one. Put it back each time.
            {
                let last = std::cell::Cell::new(0);
                let watched = sway.clone();
                sway.changes().forever(move || {
                    let reloads = watched.snapshot().reloads;
                    if reloads != last.replace(reloads) {
                        posture_ui::glass::apply_saved();
                        posture_ui::theme::reapply_borders();
                        posture_displays::on_reload();
                    }
                });
            }
            // Stop-notification policy (vision O2): the store resolves a
            // notification's claude-pid hint to task + visibility here,
            // where the sway model lives — same /proc parent-chain hop and
            // ":tN" parse the task scan uses. Bar disabled → no resolver →
            // hinted notifications follow normal rules.
            {
                let sway = sway.clone();
                store_activate
                    .borrow_mut()
                    .set_task_resolver(Box::new(move |pid| {
                        let snap = sway.snapshot();
                        let ws = posture_system::task_state::workspace_of_pid(
                            pid,
                            &snap.pid_workspaces,
                        )?;
                        let task = posture_system::task_state::task_of_name(&ws)?;
                        let visible = snap.workspaces.iter().any(|w| w.name == ws && w.visible);
                        Some(posture_notifyd::store::TaskRef { task, visible })
                    }));
            }
            // The extra-screen hazard's click: the Helm on its Displays
            // page, where the running cast's Stop is.
            let open_displays: Rc<dyn Fn()> = {
                let surfaces = Rc::downgrade(&surfaces);
                Rc::new(move || {
                    if let Some(surfaces) = surfaces.upgrade() {
                        surfaces.panel().open_page(":disp");
                    }
                })
            };
            let bar = BarManager::new(
                app,
                sway.clone(),
                audio.clone(),
                Some(store_activate.clone()),
                toggle,
                Some(open_displays),
            );
            // Workspace names: a pill that follows the workspace on each
            // output (crates/label/src/). Needs the sway model, so it lives with
            // the bar.
            st.labels = Some(posture_label::Labels::new(app, sway.clone()));
            // OSD interjection (BAR_VISION increment 5): volume and brightness
            // render in the bar's decision slot rather than as the
            // center-screen card.
            //
            // Off by default. The interjection was the better trade while
            // the card was a frosted slab that covered the middle of the
            // screen to say one number; it is a worse one against a material
            // you can read through, where the card costs a glance and the bar
            // costs a saccade to the bottom edge and back. The card is also
            // the only one of the two that can show a level while the bar is
            // busy with something else.
            //
            // The Bar tab of the settings pane turns it on, and the route
            // reads the setting per press rather than being installed
            // conditionally: which one reads better depends on the material,
            // and the material is editable from the same pane.
            {
                let bar = bar.clone();
                osd.set_bar_route(move |icon, fraction, text| {
                    if !posture_model::store::with(|s| s.bar().osd_in_bar) {
                        return false;
                    }
                    if sway.snapshot().focused_fullscreen {
                        return false;
                    }
                    bar.interject(icon, fraction, text)
                });
            }
            st._bar = Some(bar);
        }

        // Quiet by context: popups held while a screen is shared, mirrored
        // or fullscreen, and one card at the end if anything was held.
        {
            let open_centre: Rc<dyn Fn()> = {
                let surfaces = Rc::downgrade(&surfaces);
                Rc::new(move || {
                    if let Some(surfaces) = surfaces.upgrade() {
                        surfaces.panel().show_notifications();
                    }
                })
            };
            let capture = posture_system::capture::CaptureService::start();
            let read = {
                let (sway, capture, audio) = (sway_model.clone(), capture.clone(), audio.clone());
                move || {
                    let (fullscreen, mirrored) = sway.as_ref().map_or((false, false), |s| {
                        let s = s.snapshot();
                        (s.fullscreen_on_focused_output, s.mirrored)
                    });
                    let c = capture.snapshot();
                    posture_notifyd::context::Signals {
                        sharing: c.screen,
                        mirrored,
                        call: posture_notifyd::context::in_a_call(
                            c.camera,
                            &audio.snapshot().recorder_names(),
                        ),
                        fullscreen,
                    }
                }
            };
            // The quiet context lives as long as the panel: for good.
            let mut on_change: Vec<posture_notifyd::context::OnChange> = vec![
                Box::new(move |f: Rc<dyn Fn()>| capture.changes().forever(move || f())),
                {
                    let audio = audio.clone();
                    Box::new(move |f: Rc<dyn Fn()>| audio.changes().forever(move || f()))
                },
            ];
            if let Some(sway) = sway_model {
                on_change.push(Box::new(move |f: Rc<dyn Fn()>| {
                    sway.changes().forever(move || f())
                }));
            }
            posture_notifyd::context::install(
                store_activate.clone(),
                posture_notifyd::context::Sources {
                    read: Box::new(read),
                    on_change,
                    open_centre,
                },
            );
            let store = store_activate.clone();
            osd.set_hold(move || store.borrow().context().holds_osd());
        }

        st.osd = Some(osd);
        st.launcher = Some(launcher);
        st.keybinds = Some(keybinds);
        st.jump = Some(jump);
        st.pins = Some(pins);
    });

    // ── Command-line handling ────────────────────────────────────────────────
    let state_clone = state.clone();
    let store_cmdline = store.clone();
    app.connect_command_line(move |app, cmdline| {
        let args: Vec<String> = cmdline
            .arguments()
            .iter()
            .skip(1)
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        dispatch(
            app,
            &state_clone,
            &store_cmdline,
            PanelCommand::parse(&args),
            Some(cmdline),
        );

        glib::ExitCode::SUCCESS
    });

    // ── Keys from sway with no process in between ───────────────────────────
    // `bindsym … nop posture <words>` (sway.nix): sway tells this process
    // the binding it ran, over its IPC socket, and the words are dispatched
    // here exactly as `posture <words>` would be over D-Bus, minus the
    // 40-150 ms that starting that client costs (`watch_panel_bindings`).
    // `startup` runs in the primary instance only: a client never listens.
    let state_bindings = state.clone();
    let store_bindings = store.clone();
    app.connect_startup(move |app| {
        // The main thread draws every frame the key leads to: it gets the
        // same priority as the thread that reads the key.
        posture_base_core::priority::raise_thread_soon(
            "gtk main",
            posture_base_core::priority::this_tid(),
        );
        let rx = posture_base_core::sway::ipc::watch_panel_bindings();
        let app = app.downgrade();
        let state = state_bindings.clone();
        let store = store_bindings.clone();
        glib::spawn_future_local(async move {
            while let Ok(words) = rx.recv().await {
                let Some(app) = app.upgrade() else { return };
                log::debug!(target: "posture::metrics", "sway binding: posture {}", words.join(" "));
                dispatch(&app, &state, &store, PanelCommand::parse(&words), None);
            }
        });
    });

    app.connect_shutdown(|_| {
        let _ = fs::remove_file(posture_base_core::pid::file_path());
    });

    app.run();
}
