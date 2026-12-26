//! What the rows and the tray write: colours, badges, window counts and titles.

use posture_launcher::elephant::SearchResult;
use posture_launcher::sources;
use posture_settings_kit::search::Choice;

/// Whether `choices` fits cleanly as an on-row compact segmented pill strip
/// (`<= 3` short choices, e.g. `Short | Normal | Long`, `Full | Half | Off`).
pub fn is_compact_segmented(choices: &[Choice]) -> bool {
    !choices.is_empty()
        && choices.len() <= 3
        && choices.iter().all(|c| c.label.chars().count() <= 10)
}

/// Parse a standalone single-line `#hex` (`#RGB`, `#RGBA`, `#RRGGBB`,
/// `#RRGGBBAA`) or `rgb(r, g, b)` / `rgba(r, g, b, a)` colour literal.
pub fn parse_color(raw: &str) -> Option<(u8, u8, u8)> {
    let s = raw.trim();
    if s.is_empty() || s.contains('\n') || s.contains('\r') {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        let bytes = hex.as_bytes();
        if !bytes.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        return match hex.len() {
            3 | 4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some((r, g, b))
            }
            6 | 8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some((r, g, b))
            }
            _ => None,
        };
    }
    let lower = s.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))?
        .strip_suffix(')')?
        .trim();
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let r: u8 = parts[0].parse().ok()?;
    let g: u8 = parts[1].parse().ok()?;
    let b: u8 = parts[2].parse().ok()?;
    if parts.len() == 4 {
        let a_str = parts[3].trim_end_matches('%');
        let a: f64 = a_str.parse().ok()?;
        if !a.is_finite() || a < 0.0 {
            return None;
        }
    }
    Some((r, g, b))
}

/// Convert sRGB `(r, g, b)` to rounded `(hue_deg 0..360, sat_pct 0..=100, light_pct 0..=100)`.
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-9 {
        return (0, 0, (l * 100.0).round() as u8);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - rf).abs() < 1e-9 {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < 1e-9 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    let h_deg = (h.round() as i32).rem_euclid(360) as u16;
    (
        h_deg,
        (s * 100.0).round().clamp(0.0, 100.0) as u8,
        (l * 100.0).round().clamp(0.0, 100.0) as u8,
    )
}

/// Format a readable value badge for a setting without an `InlineControl`,
/// reading from `store::Settings` via its first dotted key.
pub fn format_store_badge(key: &str, val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::Bool(b) => Some(if *b { "On" } else { "Off" }.to_string()),
        serde_json::Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                if key.ends_with("_after_s") || key.ends_with("_s") {
                    return Some(if u == 0 {
                        "Off".to_string()
                    } else if u.is_multiple_of(3600) {
                        format!("{} h", u / 3600)
                    } else if u.is_multiple_of(60) {
                        format!("{} min", u / 60)
                    } else {
                        format!("{u} s")
                    });
                }
                if key.ends_with("_min") {
                    return Some(if u == 0 {
                        "Off".to_string()
                    } else {
                        format!("{u} min")
                    });
                }
                if key.ends_with("_level") || key.ends_with("_pct") {
                    return Some(format!("{u}%"));
                }
                if key.ends_with("_k") {
                    return Some(format!("{u} K"));
                }
                Some(u.to_string())
            } else {
                let f = n.as_f64()?;
                Some(format!("{f:.2}"))
            }
        }
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed.len() > 18 || trimmed.contains('/') {
                None
            } else {
                let mut chars = trimmed.chars();
                let first = chars.next()?.to_uppercase().to_string();
                Some(format!("{first}{}", chars.as_str().replace('_', " ")))
            }
        }
        _ => None,
    }
}

/// Format open-window counts for the destructive session safety tray.
pub fn format_open_windows_warning(counts: &[(String, usize)]) -> String {
    let total: usize = counts.iter().map(|(_, n)| *n).sum();
    if total == 0 {
        return "No open windows will close".to_string();
    }
    let noun = if total == 1 { "window" } else { "windows" };
    let shown: Vec<String> = counts
        .iter()
        .take(5)
        .map(|(app, n)| format!("{app} ({n})"))
        .collect();
    let extra = counts.len().saturating_sub(5);
    let list = if extra > 0 {
        format!("{}, +{extra} more", shown.join(", "))
    } else {
        shown.join(", ")
    };
    format!("⚠ {total} open {noun} will close: {list}")
}

/// Build a compact `"WS {ws} · {title}"` chip label from a `WINDOW_PROVIDER`
/// `SearchResult`.
pub fn format_window_chip(result: &SearchResult) -> String {
    let title = result
        .text
        .strip_prefix("Go to ")
        .unwrap_or(&result.text)
        .trim();
    let short_title = if title.chars().count() > 24 {
        let head: String = title.chars().take(23).collect();
        format!("{head}…")
    } else {
        title.to_string()
    };
    if let Some((_, ws)) = result.subtext.rsplit_once("workspace ") {
        format!("WS {} · {short_title}", ws.trim())
    } else {
        short_title
    }
}

pub(super) fn split_setting_title(result: &SearchResult) -> (&str, Option<&str>) {
    match (
        result.provider == sources::SETTING,
        result.text.rsplit_once(" › "),
    ) {
        (true, Some((place, name))) => (name, Some(place)),
        _ => (result.text.as_str(), None),
    }
}

pub(super) fn is_destructive_action(id: &str) -> bool {
    matches!(id, "session:logout" | "session:reboot" | "session:poweroff")
}

pub(super) fn inhibitor_label_for(id: &str) -> Option<&'static str> {
    match id {
        "tile:No Sleep" => Some("No Sleep"),
        "tile:No Lock" => Some("No Lock"),
        _ => None,
    }
}
