//! The Helm as a whole: freed when dropped, Escape's order, and prefixes to pages.

use super::actions::{confirm_text, query_mentions_duration};
use super::keys::{Step, alt_digit, escape_step, typed_char};
use super::*;

/// The Helm is dropped once it stays closed and built again on the next
/// open: every page, Triptych rebuild, and SpatialStage slab goes with it,
/// and every shared service subscription returns to its baseline.
#[test]
fn a_dropped_helm_is_freed() {
    use posture_ui::gtk_test::{settle, wait_until};
    posture_ui::gtk_test::run("helm freed", || {
        posture_settings::install_search();
        let app = gtk4::Application::builder()
            .application_id("dev.posture.test.helm")
            .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let _ = app.register(gtk4::gio::Cancellable::NONE);
        let services = HelmServices {
            audio: posture_audio::AudioService::fixture(Default::default()),
            bluetooth: posture_devices::bluetooth::BluetoothService::fixture(Default::default()),
            mpris: posture_system::mpris::MprisService::fixture(None),
            backup: posture_system::backup::BackupStatusService::start(),
        };
        let store = Rc::new(RefCell::new(NotificationStore::new()));
        let slots = |s: &HelmServices| {
            [
                ("audio", s.audio.changes().len()),
                ("audio level", s.audio.level_changes().len()),
                ("bluetooth", s.bluetooth.changes().len()),
                ("mpris", s.mpris.changes().len()),
                ("backup", s.backup.changes().len()),
                ("notifications", store.borrow().change_slots()),
            ]
        };
        let before = slots(&services);
        let surface =
            posture_ui::shell::Surface::builder(&app, posture_ui::shell::Namespace::Panel)
                .fill()
                .over_exclusive_zones()
                .multi_card()
                .build();
        let panel = Panel::new(surface, store.clone(), &services, Rc::new(|_| {}));
        panel.toggle();
        assert_eq!(panel.cards.phase_ctrl.phase(), Phase::Rest);

        for page in PAGES {
            panel.pager.show(page.name, Door::Outside);
            assert_eq!(panel.cards.phase_ctrl.phase(), Phase::SpatialPage);
            settle(30);
        }
        panel.pager.back();
        assert_eq!(panel.cards.phase_ctrl.phase(), Phase::Rest);

        // elephant answers the empty query the Helm opened on when it
        // can, seconds late on a loaded machine: that must not close a
        // page opened since. A reset asks again and reports at once.
        panel.pager.show("displays", Door::Outside);
        panel.launcher.reset();
        assert_eq!(panel.pager.page().as_deref(), Some("displays"));
        assert_eq!(panel.cards.phase_ctrl.phase(), Phase::SpatialPage);
        // Back with the focus in the page, and no frame between the page
        // hiding and its slab: GTK kept the page (`Pager::take_focus`).
        let focused = panel.window().root().and_then(|r| r.focus());
        assert!(
            focused.is_some_and(|f| f.is_ancestor(&panel.pager.stack)),
            "the page's default holds the focus"
        );
        panel.pager.back();
        assert_eq!(panel.cards.phase_ctrl.phase(), Phase::Rest);

        // Non-visual setting ("24h") stays in Phase::Search (never jumps to
        // GradingRail), renders inline, and toggles in place without closing.
        panel.launcher.entry().set_text("24h");
        wait_until("\"24h\" searches", || {
            panel.cards.phase_ctrl.phase() == Phase::Search
        });
        // Past the dwell that would latch GradingRail: it must not.
        settle(250);
        assert_eq!(panel.cards.phase_ctrl.phase(), Phase::Search);
        assert!(!posture_ui::theme::is_preview_instant());
        assert!(!panel.cards.search_sheet.is_tray_visible_for_test());

        // Folded inhibitor ("no sleep") shows a single row + Docked Context Tray
        // with keyboard focus enter/step/exit.
        panel.launcher.entry().set_text("no sleep");
        wait_until("\"no sleep\" shows its tray", || {
            panel.cards.phase_ctrl.phase() == Phase::Search
                && panel.cards.search_sheet.is_tray_visible_for_test()
        });
        assert!(panel.cards.search_sheet.enter_tray());
        assert!(panel.cards.search_sheet.is_tray_focused());
        assert!(panel.cards.search_sheet.step_tray(1, false));
        assert!(panel.cards.search_sheet.step_tray(-1, false));
        // Stepping left from chip 0 exits tray focus cleanly.
        assert!(panel.cards.search_sheet.step_tray(-1, false));
        assert!(!panel.cards.search_sheet.is_tray_focused());

        // Type a clear visual setting query to exercise Search -> 160 ms dwell
        // -> DaVinci GradingRail, PreviewGuard, pods, and Compare (Before).
        panel.launcher.entry().set_text("dark");
        wait_until("\"dark\" opens GradingRail", || {
            panel.cards.phase_ctrl.phase() == Phase::GradingRail
                && posture_ui::theme::is_preview_instant()
                && panel.cards.grading.pod_count_for_test() >= 3
        });
        panel.cards.grading.step_pod(1);
        panel.cards.grading.toggle_compare();
        assert!(panel.cards.grading.is_comparing());
        panel.cards.grading.toggle_compare();
        assert!(!panel.cards.grading.is_comparing());
        settle(40);

        // Switch to another grading domain ("blur" -> glass pods) to
        // exercise pod rebuild and verify zero leaked widgets. Note that
        // GTK4's `set_text` deletes then inserts, so with `search_delay(0)`
        // the query passes through `""` -> `Triptych` and re-arms the
        // 160 ms Tier-2 dwell before latching back into `GradingRail`.
        panel.launcher.entry().set_text("blur");
        assert_ne!(panel.cards.phase_ctrl.phase(), Phase::GradingRail);
        wait_until("\"blur\" opens GradingRail", || {
            panel.cards.phase_ctrl.phase() == Phase::GradingRail
                && panel.cards.grading.pod_count_for_test() >= 3
        });

        // Exercise CinemaScope Workspace Rail, panoramic cards, gliding, and
        // clean teardown (toplevel_id: None so no compositor capture spawns
        // inside the unit test, while all UI widgets/handlers are created).
        panel.cards.cinemascope.load_fixture_for_test(
            vec!["1".into(), "2".into()],
            vec![
                posture_launcher::WindowEntry {
                    con_id: 101,
                    toplevel_id: None,
                    app_id: "firefox".into(),
                    app_name: "Firefox".into(),
                    title: "Posture PR #81".into(),
                    workspace: "1".into(),
                    output: "HEADLESS-1".into(),
                    local_rect: (0, 30, 720, 870),
                    output_size: (1440, 900),
                },
                posture_launcher::WindowEntry {
                    con_id: 102,
                    toplevel_id: None,
                    app_id: "Alacritty".into(),
                    app_name: "Alacritty".into(),
                    title: "cargo test".into(),
                    workspace: "2".into(),
                    output: "HEADLESS-1".into(),
                    local_rect: (720, 30, 720, 870),
                    output_size: (1440, 900),
                },
            ],
        );
        assert_eq!(panel.cards.phase_ctrl.phase(), Phase::CinemaScope);
        panel.cards.cinemascope.step(1, true);
        panel.cards.cinemascope.cycle_workspace(1);
        settle(50);

        // Exercise Braun Calculator Monolith: explicit `=` prefix (0 ms),
        // copy toast, recent calculation tape, and natural arithmetic dwell.
        panel.launcher.entry().set_text("=2*21");
        wait_until("\"=2*21\" answers 42", || {
            panel.cards.phase_ctrl.phase() == Phase::Monolith
                && panel.cards.monolith.answer_text_for_test() == "42"
        });
        assert_eq!(panel.cards.monolith.source_text_for_test(), "Local · 0 ms");
        assert!(panel.cards.monolith.copy_active());
        assert!(panel.cards.monolith.is_copied_toast_visible_for_test());
        assert!(panel.cards.monolith.tape_len_for_test() >= 1);
        panel.cards.monolith.step(1);
        settle(30);

        panel.launcher.entry().set_text("sqrt 16");
        wait_until("\"sqrt 16\" answers 4", || {
            panel.cards.phase_ctrl.phase() == Phase::Monolith
                && panel.cards.monolith.answer_text_for_test() == "4"
        });

        // Run `cmd` once the curtain has taken it from the entry, and the
        // pid of the child once it is up.
        let run_once_typed = |cmd: &str| {
            wait_until("QuakeCurtain takes the command", || {
                panel.cards.phase_ctrl.phase() == Phase::QuakeCurtain
                    && panel.cards.quake.command_for_test() == cmd
            });
            assert!(panel.cards.quake.run_stream());
        };
        let started_pid = || {
            wait_until("the stream's child starts", || {
                panel.cards.quake.stream_pid_for_test().is_some()
            });
            panel.cards.quake.stream_pid_for_test().unwrap()
        };

        // Exercise flush-top QuakeCurtain: `[0, 0, R, R]` radii, ghost
        // completion, live CommandStream stdout/stderr, auto-kill on new
        // query, and auto-kill on Panel drop.
        panel.launcher.entry().set_text(">git st");
        wait_until("\">git st\" opens QuakeCurtain with a ghost", || {
            panel.cards.phase_ctrl.phase() == Phase::QuakeCurtain
                && panel.cards.quake.ghost_for_test().is_some()
        });
        let card_r = f64::from(posture_tokens::radius("card"));
        assert_eq!(
            panel.cards.quake.glass_radius_for_test(),
            Some([0.0, 0.0, card_r, card_r])
        );
        assert!(panel.cards.quake.accept_ghost());
        settle(30);

        panel
            .launcher
            .entry()
            .set_text(">echo phase4-out; echo phase4-err >&2");
        run_once_typed("echo phase4-out; echo phase4-err >&2");
        wait_until("stdout and stderr stream in", || {
            let streamed = panel.cards.quake.buffer_text_for_test();
            streamed.contains("phase4-out") && streamed.contains("phase4-err")
        });

        // Start a long-running stream and verify a new query auto-kills it.
        panel.launcher.entry().set_text(">sleep 60");
        run_once_typed("sleep 60");
        let first_pid = started_pid();
        panel.launcher.entry().set_text(">sleep 60 # replaced");
        wait_until("a new query kills the stream before it", || {
            !posture_base_core::process::is_alive(first_pid)
        });

        // Clear query back to Rest, verify PreviewGuard released cleanly,
        // then settle deferred section refreshes.
        panel.launcher.entry().set_text("");
        wait_until("an empty query rests", || {
            panel.cards.phase_ctrl.phase() == Phase::Rest
        });
        settle(600);
        assert_eq!(panel.cards.phase_ctrl.phase(), Phase::Rest);
        assert!(!posture_ui::theme::is_preview_instant());
        assert_eq!(posture_ambient::gamma::active_preview_kelvin(), None);

        // Also verify dropping Panel while inside GradingRail cleans up
        // PreviewGuard without leaking instant-preview state.
        panel.launcher.entry().set_text("night light");
        wait_until("\"night light\" opens GradingRail", || {
            panel.cards.phase_ctrl.phase() == Phase::GradingRail
                && posture_ui::theme::is_preview_instant()
        });

        // And verify dropping Panel with an active QuakeCurtain stream
        // auto-kills the child process and frees every widget.
        panel.launcher.entry().set_text(">sleep 60");
        run_once_typed("sleep 60");
        assert!(!posture_ui::theme::is_preview_instant());
        let dropped_pid = started_pid();

        let watched = posture_ui::gtk_test::watch(panel.window());
        let veil = panel.cards.veil.clone();
        drop(panel);
        assert!(!veil.is_up_for_test(), "the veil goes with the Helm");
        watched.assert_gone_within("the Helm", 10_000);
        wait_until("dropping the Helm kills its stream", || {
            !posture_base_core::process::is_alive(dropped_pid)
        });
        assert!(!posture_ui::theme::is_preview_instant());
        assert_eq!(posture_ambient::gamma::active_preview_kelvin(), None);
        assert_eq!(slots(&services), before, "the services' subscriptions");
    });
}

#[test]
fn a_session_ender_asks_for_a_second_enter() {
    assert_eq!(
        confirm_text(false, "log out"),
        "Enter, then Enter again to confirm"
    );
    assert_eq!(
        confirm_text(true, "log out"),
        "Press Enter again to log out"
    );
    assert_eq!(
        confirm_text(true, "restart"),
        "Press Enter again to restart now"
    );
    assert_eq!(
        confirm_text(true, "shut down"),
        "Press Enter again to shut down now"
    );
    assert_eq!(ui::ARMED, std::time::Duration::from_secs(3));
}

#[test]
fn layered_escape_unwinds_in_exact_order() {
    use Door::*;
    // 1. Disarm always comes first.
    assert_eq!(
        escape_step(true, true, Phase::Search, Typed, true),
        Step::Disarm
    );
    assert_eq!(
        escape_step(true, false, Phase::CinemaScope, Typed, true),
        Step::Disarm
    );
    // 2. Exit Docked Context Tray focus before clearing Search.
    assert_eq!(
        escape_step(false, true, Phase::Search, Typed, true),
        Step::ExitTray
    );
    // 3. CinemaScope unwinds back to Search.
    assert_eq!(
        escape_step(false, false, Phase::CinemaScope, Typed, true),
        Step::ExitCinemaScope
    );
    // 4. Outside-opened SpatialPage with empty query closes directly.
    assert_eq!(
        escape_step(false, false, Phase::SpatialPage, Outside, false),
        Step::Close
    );
    // 5. Typed SpatialPage or any non-Rest search phase unwinds to Rest.
    assert_eq!(
        escape_step(false, false, Phase::SpatialPage, Typed, true),
        Step::BackToRest
    );
    assert_eq!(
        escape_step(false, false, Phase::SpatialPage, Typed, false),
        Step::BackToRest
    );
    assert_eq!(
        escape_step(false, false, Phase::Search, Typed, true),
        Step::BackToRest
    );
    assert_eq!(
        escape_step(false, false, Phase::GradingRail, Typed, true),
        Step::BackToRest
    );
    // 6. Rest with empty query closes Helm.
    assert_eq!(
        escape_step(false, false, Phase::Rest, Typed, false),
        Step::Close
    );
}

#[test]
fn duration_folding_only_emits_explicit_duration_rows_when_typed() {
    // Plain inhibitor queries fold into the single switch row (durations in tray).
    for q in ["no sleep", "caffeine", "no lock", "keep awake", "inhibit"] {
        assert!(
            !query_mentions_duration(q),
            "plain query {q:?} must fold duration rows"
        );
    }
    // Explicit duration queries still match directly for keyboard power-users.
    for q in [
        "no sleep for 1 hour",
        "no sleep for 1h",
        "no sleep 30m",
        "no sleep 30 min",
        "no lock for 2 hours",
        "caffeine 4h",
    ] {
        assert!(
            query_mentions_duration(q),
            "explicit duration query {q:?} must emit duration rows"
        );
    }
}

#[test]
fn alt_digit_requires_alt_and_rejects_bare_digits() {
    use gtk4::gdk::{Key, ModifierType as M};
    assert_eq!(alt_digit(Key::_1, M::ALT_MASK), Some(0));
    assert_eq!(alt_digit(Key::_9, M::ALT_MASK), Some(8));
    assert_eq!(alt_digit(Key::KP_3, M::ALT_MASK), Some(2));
    // Bare digits must never fire (keeps arithmetic safe).
    assert_eq!(alt_digit(Key::_1, M::empty()), None);
    assert_eq!(alt_digit(Key::_2, M::CONTROL_MASK), None);
    assert_eq!(alt_digit(Key::_2, M::ALT_MASK | M::CONTROL_MASK), None);
}

#[test]
fn only_plain_characters_go_to_the_field() {
    use gtk4::gdk::{Key, ModifierType as M};
    assert_eq!(typed_char(Key::a, M::empty()), Some('a'));
    assert_eq!(typed_char(Key::colon, M::SHIFT_MASK), Some(':'));
    assert_eq!(typed_char(Key::space, M::empty()), None);
    assert_eq!(typed_char(Key::Return, M::empty()), None);
    assert_eq!(typed_char(Key::Escape, M::empty()), None);
    assert_eq!(typed_char(Key::a, M::CONTROL_MASK), None);
    assert_eq!(typed_char(Key::Down, M::empty()), None);
}

#[test]
fn prefixes_route_to_their_page_and_settings_is_not_a_page() {
    assert_eq!(resolve(":wifi"), Route::Deck("wifi"));
    assert_eq!(resolve(":vpn"), Route::Deck("wifi"));
    assert_eq!(resolve(":mic"), Route::Deck("audio"));
    assert_eq!(resolve(":notif"), Route::Deck("notifications"));
    assert_eq!(resolve(":quiet"), Route::Deck("notifications"));
    assert_eq!(resolve(":dnd"), Route::Deck("notifications"));
    assert_eq!(resolve(":shot"), Route::Pane("alerts"));
    assert_eq!(resolve(":capture"), Route::Pane("alerts"));
    assert_eq!(resolve(":glass"), Route::Pane("glass"));
    assert_eq!(resolve(":wallpaper"), Route::Pane("look"));
    assert_eq!(resolve(":sleep"), Route::Pane("idle"));
    assert_eq!(resolve(":settings"), Route::Settings);
    assert_eq!(resolve(":nothing"), Route::Unknown);
    assert!(matches!(resolve("firefox"), Route::Query(_)));
}

#[test]
fn enter_opens_settings_only_for_its_own_prefixes() {
    assert_eq!(settings_open(resolve(":glass")), Some(Open::Pane("glass")));
    assert_eq!(settings_open(resolve(":pref")), Some(Open::Last));
    assert_eq!(settings_open(resolve(":wifi")), None);
    assert_eq!(settings_open(resolve("firefox")), None);
}

#[test]
fn every_prefix_routes_to_its_own_page() {
    for page in &PAGES[..ROUTED] {
        for p in page.prefixes {
            assert_eq!(resolve(p), Route::Deck(page.name), "{p}");
        }
    }
    for (prefixes, pane) in posture_settings::pane_prefixes() {
        for p in *prefixes {
            assert_eq!(resolve(p), Route::Pane(pane), "{p}");
        }
    }
}

#[test]
fn every_quick_search_result_opens_a_page() {
    for q in posture_settings_kit::search::QUICK {
        assert!(
            matches!(resolve(q.prefix), Route::Deck(_)),
            "{} routes nowhere",
            q.prefix
        );
    }
}

#[test]
fn no_prefix_is_claimed_by_two_pages() {
    let mut seen = std::collections::HashSet::new();
    for page in PAGES {
        for p in page.prefixes {
            assert!(seen.insert(*p), "{p} is claimed twice");
        }
    }
    for (prefixes, _) in posture_settings::prefixes() {
        for p in prefixes {
            assert!(seen.insert(*p), "{p} is claimed by a page and a tab");
        }
    }
}
