//! The sections on their own, and a whole file through set, reset, migrate and load.

use super::*;

#[test]
fn device_names_are_trimmed_and_empty_or_unkeyed_ones_dropped() {
    let raw = serde_json::json!({"devices": {"names": {
        "net:02:00:00:00:00:0a": "  Desk dock ",
        "audio:alsa_output.x": "",
        "no-kind": "Lost",
        "input:": "Lost too",
    }}});
    let s = serde_json::from_value::<Settings>(raw).unwrap().sanitized();
    let names = s.devices.unwrap().names;
    assert_eq!(names.len(), 1);
    assert_eq!(names["net:02:00:00:00:00:0a"], "Desk dock");
}

#[test]
fn the_launcher_section_round_trips_and_an_old_file_loads() {
    let mut s = Settings::default();
    s.set("launcher.files", Value::Bool(true)).unwrap();
    s.set("launcher.frecency", Value::Bool(false)).unwrap();
    let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
    let l = back.launcher();
    assert!(l.files && !l.frecency && l.apps && l.calculator);
    // A section written before a switch existed takes that switch's
    // default rather than failing to load.
    let old: Settings = serde_json::from_str(r#"{"launcher":{"apps":false}}"#).unwrap();
    let l = old.launcher();
    assert!(!l.apps && l.windows && !l.files && l.frecency);
    assert!(s.set("launcher.nope", Value::Bool(true)).is_err());
}

#[test]
fn an_empty_file_is_the_defaults() {
    let s: Settings = serde_json::from_str("{}").unwrap();
    assert!(s.is_default());
    // The test process has no system file (SYSTEM_CONFIG is not on a
    // build sandbox), so the section in force is the binary's.
    assert_eq!(s.idle(), Idle::default());
    assert_eq!(s.bar(), Bar::default());
    assert_eq!(s.pins(), Pins::default());
    assert_eq!(s.keys(), Keys::default());
    assert_eq!(s.alerts(), Alerts::default());
    assert_eq!(s.capture(), Capture::default());
    assert_eq!(s.look(), Look::default());
    assert_eq!(s.elevate(), Elevate::default());
    assert_eq!(s.night_light(), NightLight::default());
}

#[test]
fn a_list_from_the_command_line_sets_the_profiles() {
    let mut s = Settings::default();
    let raw = r#"[{"name": "desk", "outputs": [{"match": {"name": "eDP-1"}}]}]"#;
    s.set("displays.profiles", Value::String(raw.into()))
        .unwrap();
    assert_eq!(s.displays().profiles[0].name, "desk");
    // A string field keeps a JSON-looking string as the string it is.
    s.set("wallpaper.path", Value::String("[1]".into())).ok();
    assert!(
        s.set("displays.profiles", Value::String("desk".into()))
            .is_err()
    );
}

#[test]
fn the_displays_section_round_trips_in_kanshis_terms() {
    let text = r#"{"displays": {"profiles": [
            {"name": "desk", "outputs": [
                {"match": {"name": "eDP-1"}, "mode": [2880, 1800, 60000],
                 "position": [2560, 149], "scale": 2.0},
                {"match": {"make": "NON", "model": "28H2U"}, "scale": 1.5,
                 "transform": "90"}]},
            {"name": "", "outputs": [{"match": {}}]},
            {"name": "empty"}]}}"#;
    let s: Settings = serde_json::from_str(text).unwrap();
    let s = s.sanitized();
    let d = s.displays();
    // The nameless and the outputless profiles cannot be applied.
    assert_eq!(d.profiles.len(), 1);
    let p = &d.profiles[0];
    assert_eq!(p.outputs[0].criteria.name.as_deref(), Some("eDP-1"));
    assert!(p.outputs[0].enabled);
    assert_eq!(p.outputs[1].transform, Some(OutputTransform::R90));
    let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
    // An unset field is left out of the file, not written as null.
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("null"), "{json}");
}

#[test]
fn the_input_sanitizer_keeps_anything_that_could_end_the_quote_out() {
    let s: Settings = serde_json::from_str(
        r#"{"input": {"layouts": ["se", "us\"; exec rm", ""], "caps": "caps:escape\"",
                          "touchpad_speed": 4.0, "repeat_rate": 0}}"#,
    )
    .unwrap();
    let input = s.sanitized().input.unwrap();
    assert_eq!(input.layouts, Some(vec!["se".to_string()]));
    assert_eq!(input.caps, None);
    assert_eq!(input.touchpad_speed, Some(1.0));
    assert_eq!(input.repeat_rate, Some(1));
    assert_eq!(input.touchpad_tap, None);
}

#[test]
fn the_input_section_sets_by_key_and_exports_a_nix_list() {
    let mut s = Settings::default();
    s.set(
        "input.layouts",
        Value::String(r#"["se", "us(dvorak)"]"#.into()),
    )
    .unwrap();
    s.set("input.touchpad_tap", Value::Bool(true)).unwrap();
    assert_eq!(s.input().touchpad_tap, Some(true));
    let nix = s.section_as_nix("input").unwrap();
    assert!(
        nix.contains(r#"  layouts = [ "se" "us(dvorak)" ];"#),
        "{nix}"
    );
    assert!(nix.contains("  mouse_speed = null;"), "{nix}");
    assert!(
        s.set(
            "input.touchpad_click_method",
            Value::String("sideways".into())
        )
        .is_err()
    );
}

#[test]
fn a_night_temperature_out_of_range_is_clamped() {
    let s: Settings = serde_json::from_str(r#"{"night_light": {"night_k": 900}}"#).unwrap();
    let s = s.sanitized();
    assert_eq!(s.night_light().night_k, NightLight::MIN_K);
    assert!(s.night_light().enabled);
}

#[test]
fn a_partial_section_lands_on_the_defaults_for_the_rest() {
    // A hand-edited file that names one timer must not zero the others:
    // zero is "never", and a lock that silently became "never" is the
    // failure mode the idle manager exists to prevent.
    let s: Settings = serde_json::from_str(r#"{"idle": {"lock_after_s": 600}}"#).unwrap();
    let idle = s.idle();
    assert_eq!(idle.lock_after_s, 600);
    assert_eq!(idle.lock_dim_after_s, 30);
    assert_eq!(idle.dim_after_s, 240);
    assert_eq!(idle.blank_after_s, 900);
    assert_eq!(idle.suspend_after_s, 1200);
    assert_eq!(idle.dim_level, 10);
    assert!(!idle.walk_away_lock && idle.face_unlock);
}

#[test]
fn the_pins_section_sets_by_key() {
    let mut s = Settings::default();
    s.set("pins.size", serde_json::json!("large")).unwrap();
    s.set("pins.corner", serde_json::json!("top_left")).unwrap();
    let p = s.pins();
    assert_eq!(p.size.picture(), (520, 325));
    assert_eq!(p.corner, Corner::TopLeft);
    // The frame rate is gone: a file that still has one loads, with the
    // rest of its section and no word about it, and it cannot be set.
    let mut old = serde_json::json!({"pins": {"size": "small", "fps": 15}});
    migrate(&mut old);
    assert!(unknown_keys(&old).is_empty());
    let old: Settings = serde_json::from_value(old).unwrap();
    assert_eq!(old.pins().size, PinSize::Small);
    assert!(s.set("pins.fps", serde_json::json!(60)).is_err());
    assert!(s.set("pins.size", serde_json::json!("huge")).is_err());
    // The default corner is the pins' own, not the notifications'.
    assert_eq!(Pins::default().corner, Corner::BottomRight);
    // Every size is 16:10, so a workspace fits each the same way.
    for size in PinSize::ALL {
        let (w, h) = size.picture();
        assert_eq!(w * 10, h * 16, "{size:?}");
    }
}

#[test]
fn only_overridden_sections_are_written() {
    let s = Settings {
        bar: Some(Bar {
            clock_24h: false,
            ..Bar::default()
        }),
        ..Settings::default()
    };
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("\"bar\""));
    assert!(!json.contains("\"idle\""));
    assert!(!json.contains("\"wallpaper\""));
    let back: Settings = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
}

#[test]
fn set_by_key_fills_the_rest_of_the_section_from_what_is_in_force() {
    let mut s = Settings::default();
    s.set("idle.lock_after_s", serde_json::json!(600)).unwrap();
    let idle = s.idle.unwrap();
    assert_eq!(idle.lock_after_s, 600);
    assert_eq!(idle.dim_after_s, Idle::default().dim_after_s);
    assert_eq!(s.get("idle.lock_after_s"), Some(serde_json::json!(600)));
    // The other sections are untouched and still read as the default.
    assert!(s.bar.is_none() && s.keys.is_none() && s.alerts.is_none());
    assert_eq!(s.get("bar.clock_24h"), Some(serde_json::json!(true)));
    s.set("look.motion", serde_json::json!("off")).unwrap();
    assert_eq!(s.look().motion, Motion::Off);
    s.set("capture.after", serde_json::json!("copy")).unwrap();
    assert_eq!(s.capture().after, After::Copy);
}

/// The wallpaper's battery choice by its lowercase word; the old switch
/// shipped only at its default and is gone, so a file still carrying it
/// reads as the default rather than failing.
#[test]
fn the_battery_choice_is_a_word() {
    let mut s = Settings::default();
    assert_eq!(s.look().wallpaper_on_battery, OnBattery::Keep);
    s.set("look.wallpaper_on_battery", serde_json::json!("black"))
        .unwrap();
    assert_eq!(s.look().wallpaper_on_battery, OnBattery::Black);
    assert_eq!(
        s.get("look.wallpaper_on_battery"),
        Some(serde_json::json!("black"))
    );
    assert!(
        s.set("look.wallpaper_on_battery", serde_json::json!("dim"))
            .is_err()
    );
    let old: Look = serde_json::from_str(r#"{"pause_wallpaper_on_battery": false}"#).unwrap();
    assert_eq!(old.wallpaper_on_battery, OnBattery::Keep);
}

/// The video speed: 1 when the file has none, clamped to what mpv and a
/// person can use when a hand edit put it out of range.
#[test]
fn the_video_speed_is_sanitized() {
    let old: Look = serde_json::from_str("{}").unwrap();
    assert_eq!(old.video_speed, 1.0);
    assert_eq!(Look::sanitize_video_speed(0.5), 0.5);
    assert_eq!(Look::sanitize_video_speed(0.0), 0.1);
    assert_eq!(Look::sanitize_video_speed(-2.0), 0.1);
    assert_eq!(Look::sanitize_video_speed(10.0), 4.0);
    assert_eq!(Look::sanitize_video_speed(f64::NAN), 1.0);
    assert_eq!(Look::sanitize_video_speed(f64::INFINITY), 1.0);
    for speed in Look::VIDEO_SPEEDS {
        assert_eq!(
            Look::sanitize_video_speed(speed),
            speed,
            "a rung is in range"
        );
    }
    let mut s = Settings::default();
    s.set("look.video_speed", serde_json::json!(9)).unwrap();
    assert_eq!(s.look().video_speed, 4.0);
}

#[test]
fn set_refuses_what_the_struct_would_silently_drop() {
    let mut s = Settings::default();
    assert!(s.set("idle.lock_after", serde_json::json!(1)).is_err());
    assert!(s.set("lock_after_s", serde_json::json!(1)).is_err());
    assert!(s.set("night.temp", serde_json::json!(1)).is_err());
    // The wrong type is an error too, and nothing changed.
    assert!(s.set("bar.clock_24h", serde_json::json!("yes")).is_err());
    assert!(s.set("idle.dim_level", serde_json::json!(-4)).is_err());
    assert!(s.set("look.motion", serde_json::json!("fast")).is_err());
    assert!(s.is_default());
    // A wallpaper needs a path before a mode means anything.
    assert!(s.set("wallpaper.mode", serde_json::json!("fit")).is_err());
    s.set("wallpaper.path", serde_json::json!("/tmp/a.png"))
        .unwrap();
    s.set("wallpaper.mode", serde_json::json!("fit")).unwrap();
    assert_eq!(s.wallpaper.as_ref().unwrap().mode, WallpaperMode::Fit);
    assert!(s.set("wallpaper.mode", serde_json::json!("cover")).is_err());
}

#[test]
fn reset_drops_one_section_or_all() {
    let mut s = Settings::default();
    s.set("idle.dim_level", serde_json::json!(40)).unwrap();
    s.set("bar.clock_date", serde_json::json!(true)).unwrap();
    s.reset(Some("idle")).unwrap();
    assert!(s.idle.is_none() && s.bar.is_some());
    assert!(s.reset(Some("glass")).is_err());
    s.reset(None).unwrap();
    assert!(s.is_default());
}

#[test]
fn the_nix_export_is_the_section_as_settings_nix_holds_it() {
    let mut s = Settings::default();
    s.set("bar.clock_date", serde_json::json!(true)).unwrap();
    let nix = s.section_as_nix("bar").unwrap();
    assert!(nix.contains("bar = {\n"), "{nix}");
    assert!(nix.contains("  clock_24h = true;\n"), "{nix}");
    assert!(nix.contains("  clock_date = true;\n"), "{nix}");
    assert!(nix.ends_with("};\n"));
    let nix = s.section_as_nix("idle").unwrap();
    assert!(nix.contains("  dim_after_s = 240;\n"), "{nix}");
    assert!(s.section_as_nix("wallpaper").is_none());
    assert_eq!(nix_literal(&serde_json::json!("a\"b")), "\"a\\\"b\"");
}

/// 21:30–07:00, the shape the window is for: it wraps midnight, it is
/// half-open at both ends, and the minute is part of the bound.
#[test]
fn the_night_window_wraps_past_midnight_and_is_half_open() {
    let at = |h: u16, m: u16| h * 60 + m;
    let night = Idle {
        night: true,
        night_from_h: 21,
        night_from_m: 30,
        night_to_h: 7,
        night_to_m: 0,
        ..Idle::default()
    };
    assert!(night.in_night(at(21, 30)) && night.in_night(at(23, 59)));
    assert!(night.in_night(at(0, 0)) && night.in_night(at(6, 59)));
    assert!(!night.in_night(at(21, 29)) && !night.in_night(at(7, 0)));
    assert!(!night.in_night(at(12, 0)));

    // A window inside one day, and the whole-day case.
    let day = Idle {
        night_from_h: 9,
        night_from_m: 0,
        night_to_h: 17,
        night_to_m: 15,
        ..night
    };
    assert!(day.in_night(at(9, 0)) && day.in_night(at(17, 14)));
    assert!(!day.in_night(at(17, 15)) && !day.in_night(at(2, 0)));
    let whole = Idle {
        night_from_h: 5,
        night_from_m: 0,
        night_to_h: 5,
        night_to_m: 0,
        ..night
    };
    assert!(whole.in_night(at(4, 59)) && whole.in_night(at(5, 0)));

    // The switch is the gate: the same bounds with `night` off are never
    // inside, so no caller has to test both.
    let off = Idle {
        night: false,
        ..night
    };
    assert!(!off.in_night(at(22, 0)));
}

/// The night window is the Idle pane's own: Day and night's times
/// (`daylight`) do not move it, and loading a file with both moves
/// nothing between them.
#[test]
fn the_idle_night_window_ignores_daylight() {
    let file = r#"{
            "idle": {"night": true, "night_from_h": 21, "night_from_m": 30, "night_to_h": 6, "night_to_m": 0},
            "daylight": {"fixed_times": true, "night_from_h": 19, "night_from_m": 0, "day_from_h": 8, "day_from_m": 0}
        }"#;
    let mut v: Value = serde_json::from_str(file).unwrap();
    let before = v.clone();
    migrate(&mut v);
    assert_eq!(v, before);
    let s: Settings = serde_json::from_value(v).unwrap();
    let idle = s.idle();
    let at = |h: u16, m: u16| h * 60 + m;
    // Daylight's night starts at 19:00; the window still at 21:30.
    assert!(!idle.in_night(at(19, 0)) && !idle.in_night(at(21, 29)));
    assert!(idle.in_night(at(21, 30)) && idle.in_night(at(5, 59)));
    assert!(!idle.in_night(at(6, 0)) && !idle.in_night(at(7, 30)));
}

#[test]
fn resolve_swaps_three_tiers_inside_the_window_and_none_outside() {
    let cfg = Idle {
        night: true,
        night_from_h: 21,
        night_from_m: 0,
        night_to_h: 7,
        night_to_m: 0,
        night_dim_after_s: 60,
        night_lock_after_s: 300,
        night_blank_after_s: 120,
        dim_after_s: 240,
        lock_after_s: 1800,
        blank_after_s: 900,
        suspend_after_s: 1200,
        ..Idle::default()
    };
    assert_eq!(cfg.resolve(12 * 60), cfg);

    let night = cfg.resolve(22 * 60);
    assert_eq!(
        (night.dim_after_s, night.lock_after_s, night.blank_after_s),
        (60, 300, 120)
    );
    // Suspend is battery-only and never substituted; an overnight job on
    // a machine left running must not be cut short by the window.
    assert_eq!(night.suspend_after_s, cfg.suspend_after_s);
    // The window's own fields survive, so resolving again is a no-op.
    assert_eq!(night.resolve(22 * 60), night);
}

#[test]
fn the_battery_tier_only_ever_shortens_the_screen_off() {
    let cfg = |blank, battery| Idle {
        blank_after_s: blank,
        battery_blank_after_s: battery,
        ..Idle::default()
    };
    // On AC the battery tier is inert, whatever it says.
    assert_eq!(cfg(900, 300).blank_after_on(false), 900);
    assert_eq!(cfg(0, 300).blank_after_on(false), 0);
    // On battery the shorter wins, in either direction.
    assert_eq!(cfg(900, 300).blank_after_on(true), 300);
    assert_eq!(cfg(120, 300).blank_after_on(true), 120);
    // "Never" on AC is not "never" on battery, and a zero battery tier
    // is no override rather than a "never" that beats everything.
    assert_eq!(cfg(0, 300).blank_after_on(true), 300);
    assert_eq!(cfg(900, 0).blank_after_on(true), 900);
    assert_eq!(cfg(0, 0).blank_after_on(true), 0);
    // It applies to the resolved struct, so the night tier competes too.
    let night = Idle {
        night: true,
        night_blank_after_s: 120,
        ..cfg(900, 300)
    };
    assert_eq!(night.resolve(23 * 60).blank_after_on(true), 120);
}

#[test]
fn a_typed_window_bound_is_clamped_not_rejected() {
    let bad = Idle {
        night_from_h: 40,
        night_from_m: 99,
        night_to_h: 25,
        night_to_m: 60,
        ..Idle::default()
    }
    .sanitized();
    assert_eq!(
        (
            bad.night_from_h,
            bad.night_from_m,
            bad.night_to_h,
            bad.night_to_m
        ),
        (23, 59, 23, 59)
    );
}

#[test]
fn quiet_hours_wrap_past_midnight() {
    let a = Alerts {
        quiet_from_h: 22,
        quiet_to_h: 7,
        ..Alerts::default()
    };
    assert!(a.in_quiet_hours(22) && a.in_quiet_hours(23) && a.in_quiet_hours(3));
    assert!(!a.in_quiet_hours(7) && !a.in_quiet_hours(12) && !a.in_quiet_hours(21));
    let day = Alerts {
        quiet_from_h: 9,
        quiet_to_h: 17,
        ..Alerts::default()
    };
    assert!(day.in_quiet_hours(9) && day.in_quiet_hours(16));
    assert!(!day.in_quiet_hours(17) && !day.in_quiet_hours(2));
    let whole = Alerts {
        quiet_from_h: 5,
        quiet_to_h: 5,
        ..Alerts::default()
    };
    assert!(whole.in_quiet_hours(4) && whole.in_quiet_hours(5) && whole.in_quiet_hours(6));
}

#[test]
fn wallpaper_modes_spell_themselves_the_way_sway_reads_them() {
    for mode in WallpaperMode::ALL {
        assert_eq!(WallpaperMode::parse(mode.as_str()), Some(mode));
        let json = serde_json::to_string(&mode).unwrap();
        assert_eq!(json, format!("\"{}\"", mode.as_str()));
    }
    assert_eq!(WallpaperMode::parse("cover"), None);
}

/// `crates/model/data/settings-defaults.json` is what a Nix config checks
/// its settings against, so it has to be exactly the shape and
/// the defaults this build carries. Regenerate it with
/// `cargo test -- --ignored write_settings_defaults` when a field is
/// added.
fn defaults_json() -> String {
    let mut probe = Settings::probe();
    probe.wallpaper = None;
    // User layer only: Nix never writes it, so the guard has nothing to
    // check it against.
    probe.devices = None;
    let mut json = serde_json::to_string_pretty(&probe).unwrap();
    json.push('\n');
    json
}

#[test]
fn a_file_with_the_extra_screen_loads_with_the_rest_of_it() {
    use serde_json::json;
    let mut v = json!({
        "alerts": {"stack": 4, "on_extra_screens": true},
        "extra_screens": {"bar": true, "notifications": true},
        "displays": {"profiles": [{
            "name": "desk",
            "outputs": [{"match": {"name": "DP-1"}, "scale": 1.5}],
            "extra_screen": {"mode": [1280, 720, 60000], "position": [960, 0]}
        }]},
        "bar": {"clock_24h": false}
    });
    migrate(&mut v);
    assert!(unknown_keys(&v).is_empty(), "{:?}", unknown_keys(&v));
    let s: Settings = serde_json::from_value(v).unwrap();
    assert_eq!(s.alerts().stack, 4);
    assert!(!s.bar().clock_24h);
    let profiles = s.displays().profiles;
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].name, "desk");
    assert_eq!(profiles[0].outputs[0].scale, Some(1.5));
    // Alerts that held only the old switch follow the system again.
    let mut v = json!({"alerts": {"on_extra_screens": true}});
    migrate(&mut v);
    assert_eq!(v, json!({}));
    // An empty section the user wrote, and a file of another shape, stay.
    for same in [
        json!({"alerts": {}}),
        json!({"alerts": {"stack": 2}}),
        json!([1]),
    ] {
        let mut v = same.clone();
        migrate(&mut v);
        assert_eq!(v, same);
    }
}

/// A file from before the bar's task board went keeps the bar's other
/// settings.
#[test]
fn a_file_with_the_task_board_loads_with_the_rest_of_it() {
    use serde_json::json;
    let mut v = json!({"bar": {"board": true, "clock_date": true, "tray": false}});
    migrate(&mut v);
    assert!(unknown_keys(&v).is_empty(), "{:?}", unknown_keys(&v));
    let s: Settings = serde_json::from_value(v).unwrap();
    assert!(s.bar().clock_date);
    assert!(!s.bar().tray);
    // A bar that held only the old switch follows the system again.
    let mut v = json!({"bar": {"board": false}});
    migrate(&mut v);
    assert_eq!(v, json!({}));
    let mut v = json!({"bar": {}});
    migrate(&mut v);
    assert_eq!(v, json!({"bar": {}}));
}

#[test]
fn the_shipped_defaults_file_matches_the_structs() {
    let shipped = include_str!("../../data/settings-defaults.json");
    assert_eq!(
        shipped,
        defaults_json(),
        "crates/model/data/settings-defaults.json is stale: cargo test -- --ignored write_settings_defaults"
    );
}

#[test]
#[ignore]
fn write_settings_defaults() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    let path = format!("{dir}/data/settings-defaults.json");
    std::fs::write(path, defaults_json()).unwrap();
}
