//! `swaypplet settings`: the settings file from a keybind or a script.
//!
//! The same file the pane writes, by dotted key, so a sway binding can flip
//! a switch (`swaypplet settings set bar.osd_in_bar true`) and a dotfile can
//! seed an account without opening the panel. Every reader follows the file
//! on its own (`store.rs`), so nothing here signals anything.
//!
//! `apply` is what `exec_always` in the sway config runs: a `swaymsg reload`
//! re-runs the config's own `bg` line, and this puts the saved pick back on
//! top of it.
//!
//! Standalone process, no GTK, and routed in `crates/swaypplet/src/main.rs`
//! before `swaypplet_app::run`,
//! which would otherwise treat the word as a request to the running panel.
//! It lives here rather than beside the store because setting the
//! wallpaper is the service's (`swaypplet_system::wallpaper`).

use serde_json::Value;

use swaypplet_model::store::Settings;
use swaypplet_system::wallpaper;

const USAGE: &str = "\
usage: swaypplet settings                      the settings in force, as JSON
       swaypplet settings get <section.field>  one value
       swaypplet settings set <section.field> <value>
       swaypplet settings reset [section]      drop the override for one section, or all
       swaypplet settings nix <section>        the section as theme/settings.nix holds it
       swaypplet settings apply                re-apply the saved wallpaper (for exec_always)

sections and fields (crates/model/data/settings-defaults.json has every default):
  wallpaper  path, mode (fill|fit|stretch|center|tile)
  look       motion (full|reduced|off), tint (off|accents|full),
             wallpaper_on_battery (keep|pause|black),
             video_speed (the animated wallpaper's speed, 0.1–4, 1 is its own)
  idle       dim_after_s, dim_level, lock_after_s, lock_dim_after_s, blank_after_s,
             battery_blank_after_s (shorter screen-off on battery, 0 is no override),
             suspend_after_s (0 is never), walk_away_lock, face_unlock
  bar        clock_24h, clock_date, osd_in_bar, board, media, tray, messages, battery, presence,
             backup, fyr, nx_update, look_mode
  daylight   fixed_times, day_from_h, day_from_m, night_from_h, night_from_m,
             latitude, longitude, sunrise_offset_m, sunset_offset_m
  pins       size (small|medium|large), fps (15|30|60),
             corner (bottom_right|bottom_left|top_right|top_left)
  keys       volume_step, brightness_step, volume_boost
  alerts     linger (short|normal|long), corner (top_right|top_left|bottom_right|bottom_left),
             stack, quiet, quiet_from_h, quiet_to_h
  capture    folder, after (both|save|copy), annotate
  input      layouts (a JSON list: [\"se\", \"us(dvorak)\"]), layout_switch, caps,
             repeat_delay_ms, repeat_rate, touchpad_tap, touchpad_natural_scroll,
             touchpad_speed, touchpad_accel_profile, touchpad_dwt,
             touchpad_click_method, touchpad_scroll_method,
             mouse_speed, mouse_accel_profile, mouse_natural_scroll
A value is JSON where it parses (600, true) and a string otherwise (fit, /path/to.png).";

pub fn run(args: impl Iterator<Item = String>) {
    let args: Vec<String> = args.collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match execute(&words) {
        Ok(out) => {
            if !out.is_empty() {
                println!("{out}");
            }
        }
        Err(msg) => {
            eprintln!("swaypplet settings: {msg}");
            std::process::exit(2);
        }
    }
}

/// The verbs, with the file as the only side effect, so the parsing and the
/// wording can be tested without a compositor.
fn execute(words: &[&str]) -> Result<String, String> {
    match words {
        [] => {
            serde_json::to_string_pretty(&Settings::load().effective()).map_err(|e| e.to_string())
        }
        ["get", key] => {
            let settings = Settings::load();
            let value = settings.get(key).or_else(|| {
                // No pick means the config's wallpaper is in force; say
                // which, as the pane does, rather than "no such key".
                let field = key.strip_prefix("wallpaper.")?;
                let system = serde_json::to_value(wallpaper::system_default()?).ok()?;
                system.get(field).cloned()
            });
            value
                .map(|v| render(&v))
                .ok_or_else(|| format!("no such key `{key}`\n{USAGE}"))
        }
        ["set", key, value] => {
            let mut settings = Settings::load_to_edit()?;
            settings.set(key, parse_value(value))?;
            settings.save();
            // The one section with a reader that does not follow the file:
            // the compositor.
            let speed = settings.look().video_speed;
            if key.starts_with("wallpaper.")
                && let Some(w) = &settings.wallpaper
            {
                wallpaper::apply_blocking(w, speed)?;
            }
            // The panel gives a playing video the new speed; the unit's
            // file is kept for its next start even with no panel running.
            if *key == "look.video_speed" {
                wallpaper::sync_video_speed(speed);
            }
            Ok(String::new())
        }
        ["reset"] | ["reset", _] => {
            let mut settings = Settings::load_to_edit()?;
            settings.reset(words.get(1).copied())?;
            settings.save();
            if matches!(words.get(1), None | Some(&"wallpaper")) {
                match wallpaper::system_default() {
                    Some(w) => wallpaper::apply_blocking(&w, settings.look().video_speed)?,
                    None => log::warn!("wallpaper: no system default to reset to"),
                }
            }
            Ok(String::new())
        }
        ["nix", section] => Settings::load().section_as_nix(section).ok_or_else(|| {
            format!(
                "`{section}` has no Nix form; one of {}",
                Settings::NIX_SECTIONS.join(", ")
            )
        }),
        ["apply"] => {
            let settings = Settings::load();
            match &settings.wallpaper {
                Some(w) => wallpaper::apply_blocking(w, settings.look().video_speed),
                None => Ok(()),
            }
            .map(|()| String::new())
        }
        ["help"] | ["--help"] | ["-h"] => Ok(USAGE.to_string()),
        _ => Err(USAGE.to_string()),
    }
}

/// `600` and `true` as JSON, anything else as the string it is.
fn parse_value(raw: &str) -> Value {
    match serde_json::from_str::<Value>(raw) {
        Ok(v @ (Value::Number(_) | Value::Bool(_))) => v,
        _ => Value::String(raw.to_string()),
    }
}

/// A scalar without JSON's quotes, so `$(swaypplet settings get wallpaper.path)`
/// is a path.
fn render(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_parse_as_json_where_they_can() {
        assert_eq!(parse_value("600"), serde_json::json!(600));
        assert_eq!(parse_value("true"), serde_json::json!(true));
        assert_eq!(parse_value("fit"), serde_json::json!("fit"));
        // A quoted string on the command line is still the string, not
        // JSON's idea of it, so a path that happens to be valid JSON stays
        // a path.
        assert_eq!(parse_value("[1]"), serde_json::json!("[1]"));
        assert_eq!(parse_value("/tmp/a.png"), serde_json::json!("/tmp/a.png"));
    }

    #[test]
    fn scalars_render_bare() {
        assert_eq!(render(&serde_json::json!("/tmp/a.png")), "/tmp/a.png");
        assert_eq!(render(&serde_json::json!(600)), "600");
        assert_eq!(render(&serde_json::json!(false)), "false");
    }

    #[test]
    fn unknown_verbs_and_keys_fail_with_the_usage() {
        assert!(execute(&["frobnicate"]).unwrap_err().contains("usage:"));
        assert!(
            execute(&["get", "idle.nope"])
                .unwrap_err()
                .contains("no such key")
        );
        assert!(execute(&["nix", "wallpaper"]).is_err());
        assert!(execute(&["help"]).unwrap().starts_with("usage:"));
    }
}
