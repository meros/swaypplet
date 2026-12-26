//! The keybinding overlay: a glass sheet the compositor writes itself.
//!
//! The old overlay was a `foot` terminal running `cat` on a text file, shown
//! and hidden through sway window rules and two transient systemd units. It
//! looked like a terminal because it was one, and its contents were curated by
//! hand, with the instruction to "update the matching line here in the same
//! commit". That instruction is the bug: by
//! 2026-08 the sheet still advertised four screens per task (`1234 / qwer /
//! asdf / zxcv`) against a grid that had been two screens since the screens c
//! and d were retired.
//!
//! So the sheet is derived instead. Sway's IPC hands back the config it
//! actually loaded ([`ipc::config_text`]); every `bindsym` in it becomes a
//! row, and the only hand-written part is presentation: which section a command
//! belongs in, and how to say it in fewer characters than the command itself.
//! A binding whose command matches nothing still renders, under `OTHER`, with
//! its command shortened but intact. Nothing can go missing, which is the whole
//! point — a cheat sheet that silently omits a binding is worse than no cheat
//! sheet.
//!
//! The surface is the shell's own glass, centered, keyboard-free: it appears
//! while Super is held and leaves when it is released, so it has no business
//! taking focus. There is one card per output, so the sheet is in front of
//! whichever screen the user is looking at, not the one sway had focused.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::gdk;
use gtk4::prelude::*;

use posture_base_core::sway::ipc;
use posture_base_core::sway::workspace::generic_label;
use posture_ui::shell::{Namespace, PerMonitor, Surface};

// ── The sheet's structure ───────────────────────────────────────────────

/// Where a binding lands on the sheet. Order is print order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Section {
    Tasks,
    Workspaces,
    Windows,
    Apps,
    Media,
    System,
    Other,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::Tasks => "TASKS",
            Section::Workspaces => "WORKSPACES",
            Section::Windows => "WINDOWS",
            Section::Apps => "APPS",
            Section::Media => "MEDIA / DISPLAY",
            Section::System => "SYSTEM",
            Section::Other => "OTHER",
        }
    }

    const ALL: [Section; 7] = [
        Section::Tasks,
        Section::Workspaces,
        Section::Windows,
        Section::Apps,
        Section::Media,
        Section::System,
        Section::Other,
    ];
}

/// One `bindsym` line, split but not yet interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub mods: Vec<String>,
    pub key: String,
    pub command: String,
}

/// The whole sheet: sections in print order, each with its rows.
pub(crate) type Sheet = Vec<(Section, Vec<Row>)>;

/// One printed line: the keys on the left, what they do on the right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    /// One cap for each modifier set that does it: `⌘ q` and `⌘⇧ q`.
    pub keys: Vec<String>,
    pub label: String,
}

// ── Parsing ─────────────────────────────────────────────────────────────

/// Pull the `bindsym` lines out of a sway config. Of two for the same key,
/// the later one is in force and the earlier one is left out.
///
/// Only depth 0 counts. Bindings nested in a `mode { … }` or `bar { … }`
/// block belong to a keyboard state this sheet does not describe, and
/// printing them beside the default-mode bindings would claim they are
/// reachable when they are not.
pub(crate) fn parse(config: &str) -> Vec<Binding> {
    let mut depth = 0i32;
    let mut out: Vec<(Binding, bool)> = Vec::new();

    for line in config.lines() {
        let line = line.trim();

        if line.starts_with("bindsym")
            && depth == 0
            && let Some(binding) = parse_bindsym(line)
        {
            // A key can do one thing on the way down and another on the way up.
            let release = line.split_whitespace().any(|w| w == "--release");
            out.retain(|(b, r)| *r != release || !b.same_keys(&binding));
            out.push((binding, release));
        }

        // Cheap brace tracking. Sway's own emitted config puts at most one
        // brace on a line, which is why this does not need to lex strings.
        depth += line.matches('{').count() as i32;
        depth -= line.matches('}').count() as i32;
        depth = depth.max(0);
    }

    out.into_iter().map(|(binding, _)| binding).collect()
}

impl Binding {
    fn same_keys(&self, other: &Binding) -> bool {
        self.key.eq_ignore_ascii_case(&other.key)
            && pretty_mods(&self.mods) == pretty_mods(&other.mods)
    }
}

fn parse_bindsym(line: &str) -> Option<Binding> {
    let mut tokens = line.split_whitespace();
    if tokens.next()? != "bindsym" {
        return None;
    }

    // `--release`, `--locked`, `--to-code`, `--no-warn`: modifiers on when the
    // binding fires, not on what it is bound to.
    let combo = tokens.by_ref().find(|t| !t.starts_with("--"))?;
    let command = tokens.collect::<Vec<_>>().join(" ");
    if command.is_empty() {
        return None;
    }

    let mut parts: Vec<&str> = combo.split('+').collect();
    let key = parts.pop()?.to_string();
    let mods = parts.into_iter().map(str::to_string).collect();

    Some(Binding { mods, key, command })
}

// ── Saying it shorter ───────────────────────────────────────────────────

/// The modifiers as a config spells them and as the sheet draws them. Fixed
/// order, so ⌘⇧ never renders as ⇧⌘ depending on how the config happened to
/// spell the combo.
const MODS: [(&str, &str); 6] = [
    ("Mod4", "⌘"),
    ("Ctrl", "⌃"),
    ("Control", "⌃"),
    ("Mod1", "⌥"),
    ("Alt", "⌥"),
    ("Shift", "⇧"),
];

/// What each sign is called on a PC keyboard.
const MOD_NAMES: [(&str, &str); 4] = [("⌘", "Super"), ("⌃", "Ctrl"), ("⌥", "Alt"), ("⇧", "Shift")];

/// The line under the sheet: the signs it uses, by name, and the key that puts
/// it away. A sheet that shows while Super is held has no such key.
pub(crate) fn foot(bindings: &[Binding]) -> String {
    let mods: String = bindings.iter().map(|b| pretty_mods(&b.mods)).collect();
    let mut parts: Vec<String> = MOD_NAMES
        .iter()
        .filter(|(sign, _)| mods.contains(sign))
        .map(|(sign, name)| format!("{sign} {name}"))
        .collect();
    let toggles = |b: &&Binding| {
        let cmd = spoken(&b.command).join(" ");
        cmd == "posture-keybinds" || cmd == "posture-keybinds toggle"
    };
    if let Some(b) = bindings.iter().find(toggles) {
        let keys = format!("{} {}", pretty_mods(&b.mods), pretty_key(&b.key));
        parts.push(format!("{} closes this sheet", keys.trim()));
    }
    parts.join("   ")
}

fn pretty_mods(mods: &[String]) -> String {
    let mut out = String::new();
    for (name, glyph) in MODS {
        if mods.iter().any(|m| m == name) && !out.contains(glyph) {
            out.push_str(glyph);
        }
    }
    // Anything unrecognised still shows, spelled out, rather than vanishing.
    for m in mods {
        if !MODS.iter().any(|(name, _)| name == m) {
            out.push_str(m);
        }
    }
    out
}

fn pretty_key(key: &str) -> String {
    let named = match key {
        "Return" | "KP_Enter" => "↵",
        "BackSpace" => "⌫",
        "Escape" => "⎋",
        "space" => "Space",
        "backslash" => "\\",
        "bracketleft" => "[",
        "bracketright" => "]",
        "comma" => ",",
        "period" => ".",
        "minus" => "-",
        "equal" => "=",
        "semicolon" => ";",
        "apostrophe" => "'",
        "grave" => "`",
        "slash" => "/",
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        "Tab" => "⇥",
        "Delete" => "⌦",
        "Print" => "Print",
        "XF86AudioRaiseVolume" => "Vol+",
        "XF86AudioLowerVolume" => "Vol−",
        "XF86AudioMute" => "Mute",
        "XF86AudioMicMute" => "MicMute",
        "XF86AudioPlay" => "Play",
        "XF86AudioPause" => "Pause",
        "XF86AudioNext" => "Next",
        "XF86AudioPrev" => "Prev",
        "XF86AudioStop" => "Stop",
        "XF86MonBrightnessUp" => "Bright+",
        "XF86MonBrightnessDown" => "Bright−",
        "XF86ScreenSaver" => "ScreenSaver",
        "XF86Sleep" => "Sleep",
        "Caps_Lock" => "CapsLock",
        "Num_Lock" => "NumLock",
        "Scroll_Lock" => "ScrollLock",
        other => other,
    };
    named.to_string()
}

/// Drop the `/nix/store/<hash>-` noise so a command reads as the script it is.
///
/// Store paths are most of the width of a generated sway config and none of
/// the meaning: `/nix/store/wf53…-task-switch 1:t1a` is `task-switch 1:t1a`.
pub(crate) fn shorten(command: &str) -> String {
    command
        .split_whitespace()
        .map(|token| {
            if !token.contains("/nix/store/") {
                return token.to_string();
            }
            let short = token.rsplit('/').next().unwrap_or(token);
            // `<32 chars of hash>-name` for a script written straight into the
            // store; a package's `bin/foo` is already just the name.
            match short.split_once('-') {
                Some((hash, name)) if hash.len() == 32 => name.to_string(),
                _ => short.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_exec(command: &str) -> &str {
    let rest = command
        .strip_prefix("exec ")
        .map(|rest| rest.strip_prefix("--no-startup-id ").unwrap_or(rest))
        .unwrap_or(command);
    // sway quotes a command containing `&&` or `;` as a whole. Those quotes
    // belong to sway's parser, not to the command, and leaving them on strands
    // an unbalanced `'` at the end of the printed label.
    for quote in ['\'', '"'] {
        if let Some(inner) = rest.strip_prefix(quote).and_then(|r| r.strip_suffix(quote)) {
            return inner;
        }
    }
    rest
}

/// The workspace a `workspace number 19:wb` style argument points at, as the
/// bar already draws it (`󰖟 b`), so the sheet and the bar agree on names.
fn workspace_label(arg: &str) -> String {
    match arg.split_once(':') {
        Some((num, _)) => match num.parse::<i32>() {
            Ok(n) => generic_label(n, arg).to_string(),
            Err(_) => arg.to_string(),
        },
        None => arg.to_string(),
    }
}

/// A command's words, without what sway and Nix wrap around it.
/// `nop posture osd …` (a message to the shell), `posture osd …` and
/// `posture-osd …` are one command.
fn spoken(command: &str) -> Vec<String> {
    // Unquote before shortening: sway wraps a whole command in quotes when it
    // contains `&&`, and shortening a store path inside that wrapper would
    // leave the closing quote stranded on a token that no longer opens one.
    let cmd = shorten(strip_exec(command));
    let ours = cmd
        .strip_prefix("nop posture ")
        .or_else(|| cmd.strip_prefix("posture "));
    let spelled = ours.map(|rest| format!("posture-{rest}"));
    spelled
        .as_deref()
        .unwrap_or(&cmd)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// What a command does, and which family it belongs to.
///
/// The family is how rows collapse: four `focus` bindings that differ only in
/// direction print as one row with four keys. `None` means the row stands
/// alone.
fn describe(command: &str) -> (Section, String, Option<&'static str>) {
    let cmd = shorten(strip_exec(command)).trim().to_string();
    let spoken = spoken(command);
    let words: Vec<&str> = spoken.iter().map(String::as_str).collect();

    match words.as_slice() {
        // ── Tasks ──
        ["task-switch", arg] => {
            let (task, screen) = task_of(arg);
            match task {
                Some(n) => (
                    Section::Tasks,
                    format!("Task {n} screens"),
                    Some(match n {
                        1 => "task1",
                        2 => "task2",
                        3 => "task3",
                        _ => "task4",
                    }),
                ),
                None => (Section::Tasks, format!("Task workspace {screen}"), None),
            }
        }
        ["task-swap", _] => (
            Section::Tasks,
            "Swap task contents".into(),
            Some("task-swap"),
        ),
        ["task-find"] => (Section::Tasks, "Find task → jump".into(), None),
        ["task-rename"] => (Section::Tasks, "Rename current task".into(), None),
        ["task-move-ws", _] => (
            Section::Tasks,
            "Move workspace to output".into(),
            Some("task-move-ws"),
        ),

        // ── Workspaces ──
        // A plain number says the same as its key: one row for all of them.
        ["workspace", "number", arg] | ["workspace", arg]
            if arg.chars().all(|c| c.is_ascii_digit()) =>
        {
            (
                Section::Workspaces,
                "Go to workspace".into(),
                Some("workspace"),
            )
        }
        ["workspace", "number", arg] => (Section::Workspaces, workspace_label(arg), None),
        ["workspace", arg] => (Section::Workspaces, workspace_label(arg), None),
        ["move", "container", "to", "workspace", "number", _]
        | ["move", "container", "to", "workspace", _] => (
            Section::Workspaces,
            "Move window to workspace".into(),
            Some("move-to-ws"),
        ),

        // ── Windows ──
        ["focus", dir] if is_direction(dir) => {
            (Section::Windows, "Go to window".into(), Some("focus"))
        }
        ["move", dir] if is_direction(dir) => {
            (Section::Windows, "Move window".into(), Some("move"))
        }
        ["resize", ..] => (Section::Windows, "Resize".into(), Some("resize")),
        ["focus", "parent"] => (Section::Windows, "Select the group around it".into(), None),
        ["focus", "mode_toggle"] => (
            Section::Windows,
            "Go to floating or tiled windows".into(),
            None,
        ),
        ["mode", "resize" | "\"resize\""] => {
            (Section::Windows, "Resize with the arrows".into(), None)
        }
        ["splith"] | ["split", "h" | "horizontal"] => {
            (Section::Windows, "Next window beside".into(), None)
        }
        ["splitv"] | ["split", "v" | "vertical"] => {
            (Section::Windows, "Next window below".into(), None)
        }
        ["layout", "toggle", "split"] => (Section::Windows, "Beside or below".into(), None),
        ["layout", "stacking"] => (Section::Windows, "Windows in a stack".into(), None),
        ["layout", "tabbed"] => (Section::Windows, "Windows in tabs".into(), None),
        ["layout", mode] => (Section::Windows, capitalize(mode), None),
        ["fullscreen", ..] => (Section::Windows, "Fullscreen".into(), None),
        ["floating", "toggle"] => (Section::Windows, "Float or tile the window".into(), None),
        ["sticky", "toggle"] => (Section::Windows, "Keep on every workspace".into(), None),
        ["kill"] => (Section::Windows, "Close the window".into(), None),
        ["scratchpad", "show"] => (Section::Windows, "Show the scratchpad".into(), None),
        ["move", "scratchpad"] => (Section::Windows, "Move to scratchpad".into(), None),

        // ── Apps ──
        ["chrome-profile-launcher", ..] => (Section::Apps, "Chrome profiles".into(), None),
        ["posture-label", ..] => (Section::Workspaces, "Name workspace".into(), None),
        ["posture-launcher", ..] => (Section::Apps, "Launcher".into(), None),
        ["posture-jump", "step", ..] => (Section::Workspaces, "Switch workspace".into(), None),
        ["posture-jump", "step-back", ..] => (
            Section::Workspaces,
            "Switch workspace, backwards".into(),
            None,
        ),
        ["posture-toggle", ..] => (Section::Apps, "Launcher and controls".into(), Some("panel")),
        ["alacritty", ..] | ["foot", ..] | ["kitty", ..] => {
            (Section::Apps, "Terminal".into(), None)
        }

        // ── Media / display ──
        ["posture-osd", "--output-volume", _] => {
            (Section::Media, "Volume".into(), Some("osd-output-volume"))
        }
        ["posture-osd", "--input-volume", _] => {
            (Section::Media, "Microphone on or off".into(), None)
        }
        ["posture-osd", "--brightness", _] => {
            (Section::Media, "Brightness".into(), Some("osd-brightness"))
        }
        ["posture-osd", flag] => (
            Section::Media,
            capitalize(flag.trim_start_matches("--")),
            None,
        ),
        ["posture-screenshot", "region"] => (Section::Media, "Screenshot of a region".into(), None),
        ["posture-screenshot", "screen"] => {
            (Section::Media, "Screenshot of the screen".into(), None)
        }
        ["playerctl", "play-pause"] => (Section::Media, "Play / pause".into(), Some("play-pause")),
        ["playerctl", action] => (Section::Media, capitalize(action), None),
        ["grim", ..] if cmd.contains("wl-copy") => {
            (Section::Media, "Copy a region of the screen".into(), None)
        }
        ["grim", ..] => (Section::Media, "Save a region of the screen".into(), None),

        // ── System ──
        ["loginctl", "lock-session"] => (Section::System, "Lock the screen".into(), Some("lock")),
        ["posture-page", "logout"] => (Section::System, "Log out".into(), None),
        ["posture-keybinds", ..] => (Section::System, "This sheet".into(), None),
        ["reload"] => (Section::System, "Reload the config".into(), None),
        ["exit"] => (Section::System, "End the session".into(), None),

        // ── Everything else, verbatim ──
        _ => (Section::Other, cmd, None),
    }
}

fn is_direction(word: &str) -> bool {
    matches!(word, "left" | "right" | "up" | "down")
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// `1:t1a` → task 1, screen `a`.
fn task_of(arg: &str) -> (Option<u32>, String) {
    let name = arg.split_once(':').map_or(arg, |(_, n)| n);
    let rest = match name.strip_prefix('t') {
        Some(rest) => rest,
        None => return (None, name.to_string()),
    };
    let mut chars = rest.chars();
    match chars.next().and_then(|c| c.to_digit(10)) {
        Some(n) => (Some(n), chars.as_str().to_string()),
        None => (None, name.to_string()),
    }
}

// ── Laying it out ───────────────────────────────────────────────────────

/// Turn bindings into printed rows, one list per section.
///
/// Collapsing happens here: bindings sharing a modifier set and a family
/// (`⌘ ←`, `⌘ ↑`, `⌘ ↓`, `⌘ →` all being `focus`) become one row whose keys
/// are joined. Ungrouped bindings keep their own row, in config order, which
/// for the workspace list is alphabetical by key and reads as a table.
pub(crate) fn sheet(bindings: &[Binding]) -> Sheet {
    /// A row under construction: its identity, its modifier prefix, and the
    /// keys collected for it so far.
    struct Pending {
        section: Section,
        family: Option<&'static str>,
        mods: String,
        keys: Vec<String>,
        label: String,
    }

    let mut pending: Vec<Pending> = Vec::new();

    for binding in bindings {
        let (section, label, family) = describe(&binding.command);
        let mods = pretty_mods(&binding.mods);
        let key = pretty_key(&binding.key);

        // A family collapses only within one modifier set: `⌘ ←` (focus) and
        // `⌘⇧ ←` (move) are different gestures and different rows.
        let existing = family.and_then(|family| {
            pending
                .iter_mut()
                .find(|p| p.section == section && p.family == Some(family) && p.mods == mods)
        });

        match existing {
            Some(row) => row.keys.push(key),
            None => pending.push(Pending {
                section,
                family,
                mods,
                keys: vec![key],
                label,
            }),
        }
    }

    let mut by_section: Sheet = Vec::new();
    for section in Section::ALL {
        let mut rows: Vec<Row> = pending
            .iter()
            .filter(|p| p.section == section)
            .map(|p| {
                // A family that swallowed most of the keyboard (every letter
                // moving a window to its workspace) is not a key list any
                // more; printing all 28 would set the column's width alone.
                let mut keys = p.keys.clone();
                sort_arrows(&mut keys);
                let digits = keys.iter().all(|k| matches!(k.as_bytes(), [b'0'..=b'9']));
                if digits {
                    // As on the keyboard, where 0 comes after 9.
                    keys.sort_by_key(|k| (k == "0", k.clone()));
                }
                let keys = if digits && keys.len() > 2 {
                    format!("{} … {}", keys[0], keys[keys.len() - 1])
                } else if keys.len() > MAX_KEYS_PER_ROW {
                    "key".to_string()
                } else {
                    keys.join(" ")
                };
                Row {
                    keys: vec![if p.mods.is_empty() {
                        keys
                    } else {
                        format!("{} {}", p.mods, keys)
                    }],
                    label: p.label.clone(),
                }
            })
            .collect();
        join_same(&mut rows);
        sort_rows(section, &mut rows);
        if !rows.is_empty() {
            by_section.push((section, rows));
        }
    }
    by_section
}

/// Two ways to do one thing are one row with two caps, the one with fewer
/// modifiers first, and not the same words twice.
fn join_same(rows: &mut Vec<Row>) {
    let mut joined: Vec<Row> = Vec::with_capacity(rows.len());
    for row in rows.drain(..) {
        match joined.iter_mut().find(|r| r.label == row.label) {
            Some(same) => {
                same.keys.extend(row.keys);
                same.keys.sort_by_key(|k| mod_rank(k));
            }
            None => joined.push(row),
        }
    }
    *rows = joined;
}

/// Put a section's rows in the order they will be read in.
///
/// Config order is alphabetical by key, which scatters a family across the
/// section: `Task 1`, `Find task`, `Task 3`, `Task 2`. Everywhere else the
/// question is "what can I do", so rows sort by plain modifier first and then
/// by description — which also lines up `Task 1..4` by number for free.
///
/// Workspaces are the exception. That section is a lookup table answering
/// "where does this key go", so it sorts by key, and its descriptions are
/// glyphs that sort meaninglessly anyway.
fn sort_rows(section: Section, rows: &mut [Row]) {
    if section == Section::Workspaces {
        rows.sort_by(|a, b| {
            mod_rank(&a.keys[0])
                .cmp(&mod_rank(&b.keys[0]))
                .then_with(|| a.keys.cmp(&b.keys))
        });
    } else {
        rows.sort_by(|a, b| {
            mod_rank(&a.keys[0])
                .cmp(&mod_rank(&b.keys[0]))
                .then_with(|| a.label.cmp(&b.label))
        });
    }
}

/// A row of arrow keys reads in compass order. Config order is alphabetical
/// by keysym (`Down Left Right Up`), which is the one order that looks like a
/// mistake to anyone who has seen a direction pad.
fn sort_arrows(keys: &mut [String]) {
    const COMPASS: [&str; 4] = ["←", "↑", "↓", "→"];
    if !keys.iter().all(|k| COMPASS.contains(&k.as_str())) {
        return;
    }
    keys.sort_by_key(|k| COMPASS.iter().position(|c| c == k).unwrap_or(COMPASS.len()));
}

/// Rows with fewer modifiers come first: the bare key is the one reached
/// most, and its shifted and controlled variants read as its variations.
fn mod_rank(keys: &str) -> (usize, String) {
    let prefix: String = keys.chars().take_while(|c| "⌘⌃⌥⇧".contains(*c)).collect();
    (prefix.chars().count(), prefix)
}

// ── The surface ─────────────────────────────────────────────────────────

/// The sheet on one output. A layer surface is bound to its `wl_output`, so
/// a card is built for a monitor and destroyed with it, never moved.
struct Card {
    surface: Surface,
    body: gtk4::Box,
    /// [`foot`].
    foot: gtk4::Label,
}

pub struct Keybinds {
    cards: Rc<PerMonitor<Card>>,
    /// What the cards are transitioning toward. Kept here rather than read
    /// off a card, so a monitor plugged in mid-hold joins the others.
    shown: Cell<bool>,
    loaded: Rc<Cell<bool>>,
    /// Super is still down and the sheet is still wanted. Cleared by any
    /// release, so a fetch or a hold that lands afterwards reveals nothing.
    pending_show: Rc<Cell<bool>>,
    /// The hold has lasted long enough to mean "show me", as opposed to
    /// being the leading edge of `⌘ b`.
    held: Rc<Cell<bool>>,
    hold_timer: Rc<posture_base_core::spawn::Timeout>,
    fetching: Rc<Cell<bool>>,
    rows: Rc<RefCell<Sheet>>,
    foot: Rc<RefCell<String>>,
}

/// How long Super must be down before the sheet appears.
///
/// Super is also the modifier on every binding, so a reveal without a hold
/// would flash the sheet on the leading edge of `⌘ b`. The delay lives here
/// rather than in the watcher that reports the press, which is what lets the
/// session drop the two transient systemd units it used to arm.
const HOLD_MS: u32 = 1000;

/// Above this many keys a collapsed row prints `key` instead of the list.
const MAX_KEYS_PER_ROW: usize = 8;

/// Sections per printed column. Three keeps the sheet wider than tall on a
/// 16:10 panel, which is the shape the eye scans fastest.
const COLUMNS: usize = 3;

impl Keybinds {
    pub fn new(app: &gtk4::Application) -> Rc<Self> {
        let this = Rc::new(Keybinds {
            cards: PerMonitor::new(),
            shown: Cell::new(false),
            loaded: Rc::new(Cell::new(false)),
            pending_show: Rc::new(Cell::new(false)),
            held: Rc::new(Cell::new(false)),
            hold_timer: Rc::default(),
            fetching: Rc::new(Cell::new(false)),
            rows: Rc::new(RefCell::new(Vec::new())),
            foot: Rc::default(),
        });

        // One card per output; a monitor plugged in mid-hold joins the
        // others.
        let app = app.clone();
        let weak = Rc::downgrade(&this);
        this.cards.once_named();
        this.cards.watch(move |monitor| {
            let card = build_card(&app, monitor);
            if let Some(this) = weak.upgrade() {
                if this.loaded.get() {
                    fill(&card.body, &this.rows.borrow());
                    card.foot.set_text(&this.foot.borrow());
                }
                if this.shown.get() {
                    card.surface.show();
                }
            }
            card
        });

        this
    }

    /// Ask for the sheet: Super went down.
    ///
    /// Two things have to finish before anything appears — the hold has to
    /// last [`HOLD_MS`], and the config has to arrive — and they run at once.
    /// The first press pays a socket round trip on a worker thread, which the
    /// hold covers; every later press has the sheet already parsed and only
    /// waits out the hold. Either can be cancelled by a release.
    pub fn show(self: &Rc<Self>) {
        self.pending_show.set(true);

        if !self.held.get() && !self.hold_timer.is_armed() {
            let this = self.clone();
            self.hold_timer.arm(
                std::time::Duration::from_millis(u64::from(HOLD_MS)),
                move || {
                    this.held.set(true);
                    this.try_reveal();
                },
            );
        }

        if self.loaded.get() || self.fetching.replace(true) {
            return;
        }

        let this = self.clone();
        posture_base_core::spawn::spawn_work(ipc::config_text, move |config| {
            this.fetching.set(false);
            match config {
                Ok(config) => {
                    let bindings = parse(&config);
                    *this.rows.borrow_mut() = sheet(&bindings);
                    *this.foot.borrow_mut() = foot(&bindings);
                    this.rebuild();
                    this.loaded.set(true);
                    this.try_reveal();
                }
                Err(e) => log::warn!("keybinds: {e}"),
            }
        });
    }

    fn try_reveal(&self) {
        if self.pending_show.get() && self.held.get() && self.loaded.get() {
            self.shown.set(true);
            self.cards.for_each(|card| card.surface.show());
        }
    }

    /// Super came up, or another key was pressed. Either way the sheet is not
    /// wanted, including by anything still in flight.
    pub fn hide(&self) {
        self.pending_show.set(false);
        self.held.set(false);
        self.hold_timer.cancel();
        self.shown.set(false);
        self.cards.for_each(|card| card.surface.hide());
    }

    /// For a keyboard-less caller (a click, a script). Skips the hold: an
    /// explicit toggle has already expressed the intent the hold tests for.
    pub fn toggle(self: &Rc<Self>) {
        if self.shown.get() {
            self.hide();
        } else {
            self.held.set(true);
            self.show();
        }
    }

    /// Drop the parsed sheet, so the next show re-reads sway's config. For
    /// `reload`, which is the only thing that changes the answer.
    pub fn invalidate(&self) {
        self.loaded.set(false);
    }

    fn rebuild(&self) {
        let sections = self.rows.borrow();
        self.cards.for_each(|card| {
            fill(&card.body, &sections);
            card.foot.set_text(&self.foot.borrow());
        });
    }
}

fn build_card(app: &gtk4::Application, monitor: &gdk::Monitor) -> Card {
    // Unanchored, so centred on its output; and never the keyboard:
    // held-Super is not a focus gesture, the sheet reads and leaves.
    let surface = Surface::builder(app, Namespace::Keybinds)
        .monitor(Some(monitor))
        .card(posture_ui::ui::Card::Floating)
        .build();
    surface.root().set_halign(gtk4::Align::Center);
    surface.root().set_valign(gtk4::Align::Center);
    surface.card().add_css_class("keybinds-card");

    let body = posture_ui::ui::hbox(7);
    let foot = posture_ui::ui::text("", posture_ui::ui::Text::Label, posture_ui::ui::Tone::Faint);
    foot.set_halign(gtk4::Align::Center);
    let content = posture_ui::ui::vbox(5);
    content.append(&body);
    content.append(&foot);
    surface.card().append(&content);
    surface.set_content(&content);

    Card {
        surface,
        body,
        foot,
    }
}

/// Print the sheet into one card's body, replacing what was there.
fn fill(body: &gtk4::Box, sections: &Sheet) {
    posture_ui::ui::clear_children(&body);

    // Each section goes in whichever column is currently shortest, costed
    // as its rows plus its heading. Filling left-to-right instead would
    // hand one column the 21-row workspace table and leave the sheet a
    // third full — the sections are independent, so nothing is lost by
    // letting a later one start an earlier column.
    let columns: Vec<gtk4::Box> = (0..COLUMNS).map(|_| new_column()).collect();
    let mut heights = vec![0usize; COLUMNS];

    for (section, rows) in sections.iter() {
        let shortest = heights
            .iter()
            .enumerate()
            .min_by_key(|(i, h)| (**h, *i))
            .map_or(0, |(i, _)| i);
        columns[shortest].append(&section_widget(*section, rows));
        heights[shortest] += rows.len() + 2;
    }

    for (column, height) in columns.iter().zip(&heights) {
        // A column nothing landed in would still claim its min-width.
        if *height > 0 {
            body.append(column);
        }
    }
}

fn new_column() -> gtk4::Box {
    let column = posture_ui::ui::vbox(5);
    column.add_css_class("keybinds-column");
    column
}

fn section_widget(section: Section, rows: &[Row]) -> gtk4::Box {
    let group = posture_ui::ui::vbox(2);

    let heading = posture_ui::ui::overline(section.title(), posture_ui::ui::Tone::Fg);
    group.append(&heading);

    // A GtkGrid, not two boxes: the key column has to line up across every
    // row in a section, and only the grid measures it once for all of them.
    // The key/label gap is column spacing on the grid, so a long key list
    // pushes its own description instead of widening the whole column.
    let grid = gtk4::Grid::builder()
        .row_spacing(posture_tokens::space(1))
        .column_spacing(posture_tokens::space(4))
        .build();

    for (i, row) in rows.iter().enumerate() {
        // The key is the one monospace thing on the sheet: the keys are a
        // table and must align, the descriptions are prose and should not.
        let keys = posture_ui::ui::hbox(1);
        keys.set_halign(gtk4::Align::Start);
        for cap in &row.keys {
            keys.append(&posture_ui::ui::key(cap));
        }

        let label = posture_ui::ui::text(
            &row.label,
            posture_ui::ui::Text::Label,
            posture_ui::ui::Tone::Muted,
        );
        label.set_hexpand(true);
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        grid.attach(&keys, 0, i as i32, 1, 1);
        grid.attach(&label, 1, i as i32, 1, 1);
    }

    group.append(&grid);
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reload prints the sheet again into every card: the sections it
    /// replaced must be freed.
    #[test]
    fn a_refilled_sheet_frees_the_old_sections() {
        posture_ui::gtk_test::run("key sheet refill", || {
            let config = "bindsym $mod+Return exec foot\nbindsym $mod+1 workspace number 1\nbindsym $mod+Left focus left\n";
            let body = posture_ui::ui::hbox(7);
            fill(&body, &sheet(&parse(config)));
            let before = posture_ui::gtk_test::watch(&body.first_child().unwrap());
            fill(&body, &sheet(&parse(config)));
            before.assert_gone("sections of the old sheet");
            posture_ui::gtk_test::assert_freed("key sheet", body);
        });
    }

    #[test]
    fn parses_flags_modifiers_and_command() {
        let b = parse_bindsym("bindsym --release Mod4+Shift+q kill").unwrap();
        assert_eq!(b.mods, vec!["Mod4", "Shift"]);
        assert_eq!(b.key, "q");
        assert_eq!(b.command, "kill");
    }

    #[test]
    fn bindings_inside_a_block_are_not_default_mode() {
        let config = "\
bindsym Mod4+a kill
mode \"resize\" {
    bindsym Left resize shrink width 10px
}
bindsym Mod4+b reload
";
        let keys: Vec<String> = parse(config).into_iter().map(|b| b.key).collect();
        assert_eq!(keys, vec!["a", "b"]);
    }

    #[test]
    fn of_two_lines_for_a_key_the_last_is_in_force() {
        let config = "\
bindsym Mod4+Shift+e exec swaynag
bindsym --release Caps_Lock nop posture osd --caps-lock
bindsym --no-warn Shift+Mod4+E nop posture page logout
bindsym Caps_Lock kill
";
        let commands: Vec<String> = parse(config).into_iter().map(|b| b.command).collect();
        assert_eq!(
            commands,
            [
                "nop posture osd --caps-lock",
                "nop posture page logout",
                "kill"
            ]
        );
    }

    /// Every key Posture ships says what it does, in words.
    #[test]
    fn the_shipped_keys_have_names() {
        let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let config = std::fs::read_to_string(format!("{manifest}/../../dist/sway/posture.conf"))
            .expect("dist/sway/posture.conf");
        let bindings = parse(&config);
        assert!(bindings.len() > 10, "{bindings:?}");
        for b in bindings {
            let (section, label, _) = describe(&b.command);
            assert!(section != Section::Other, "{}: {label}", b.command);
        }
    }

    #[test]
    fn store_paths_shorten_to_the_script_name() {
        assert_eq!(
            shorten("exec /nix/store/wf53rrki04h6dbmswygk9bsrjx3az69z-task-switch 1:t1a"),
            "exec task-switch 1:t1a"
        );
        assert_eq!(
            shorten("exec /nix/store/0i2v-sway-1.12/bin/swaymsg reload"),
            "exec swaymsg reload"
        );
    }

    #[test]
    fn modifier_order_is_fixed_regardless_of_config_spelling() {
        let a = pretty_mods(&["Shift".into(), "Mod4".into()]);
        let b = pretty_mods(&["Mod4".into(), "Shift".into()]);
        assert_eq!(a, b);
        assert_eq!(a, "⌘⇧");
    }

    #[test]
    fn a_task_workspace_names_its_task() {
        assert_eq!(task_of("1:t1a"), (Some(1), "a".to_string()));
        assert_eq!(task_of("13:t4a"), (Some(4), "a".to_string()));
        assert_eq!(task_of("19:wb"), (None, "wb".to_string()));
    }

    #[test]
    fn directional_bindings_collapse_into_one_row() {
        let config = "\
bindsym Mod4+Left focus left
bindsym Mod4+Right focus right
bindsym Mod4+Up focus up
bindsym Mod4+Down focus down
";
        let sheet = sheet(&parse(config));
        let (section, rows) = &sheet[0];
        assert_eq!(*section, Section::Windows);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].keys, ["⌘ ← ↑ ↓ →"]);
        assert_eq!(rows[0].label, "Go to window");
    }

    #[test]
    fn the_same_family_under_different_modifiers_stays_two_rows() {
        let config = "\
bindsym Mod4+Left focus left
bindsym Mod4+Shift+Left move left
";
        let sheet = sheet(&parse(config));
        let rows = &sheet[0].1;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].keys, ["⌘ ←"]);
        assert_eq!(rows[1].keys, ["⌘⇧ ←"]);
    }

    #[test]
    fn two_ways_to_one_thing_are_one_row() {
        let config = "\
bindsym Mod4+Shift+q kill
bindsym Mod4+q kill
bindsym Mod4+Ctrl+l exec loginctl lock-session
bindsym XF86ScreenSaver exec loginctl lock-session
";
        let sheet = sheet(&parse(config));
        let rows: Vec<&Row> = sheet.iter().flat_map(|(_, rows)| rows).collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].label, "Close the window");
        assert_eq!(rows[0].keys, ["⌘ q", "⌘⇧ q"]);
        assert_eq!(rows[1].label, "Lock the screen");
        assert_eq!(rows[1].keys, ["ScreenSaver", "⌘⌃ l"]);
    }

    #[test]
    fn an_unrecognised_command_still_prints() {
        // A real store hash is 32 characters; `shorten` keys on that length so a
        // hyphenated package name never loses its first word.
        let config = "bindsym Mod4+j exec /nix/store/wf53rrki04h6dbmswygk9bsrjx3az69z-something-odd --flag\n";
        let sheet = sheet(&parse(config));
        let (section, rows) = &sheet[0];
        assert_eq!(*section, Section::Other);
        assert_eq!(rows[0].keys, ["⌘ j"]);
        assert_eq!(rows[0].label, "something-odd --flag");
    }

    #[test]
    fn plain_numbers_are_one_row() {
        let config: String = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
            .iter()
            .map(|n| {
                let ws = if *n == 0 { 10 } else { *n };
                format!(
                    "bindsym Mod4+{n} workspace number {ws}\n\
                     bindsym Mod4+Shift+{n} move container to workspace number {ws}\n"
                )
            })
            .collect();
        let rows = &sheet(&parse(&config))[0].1;
        let said: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r.keys[0].as_str(), r.label.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("⌘ 1 … 0", "Go to workspace"),
                ("⌘⇧ 1 … 0", "Move window to workspace")
            ]
        );
    }

    /// Sway's own config, which a new user starts from.
    #[test]
    fn sways_own_window_keys_have_names() {
        for command in [
            "splith",
            "splitv",
            "layout stacking",
            "focus parent",
            "focus mode_toggle",
            "mode \"resize\"",
            "floating toggle",
        ] {
            assert_eq!(describe(command).0, Section::Windows, "{command}");
        }
    }

    #[test]
    fn the_foot_names_the_signs_in_use_and_the_key_that_closes() {
        let config = "\
bindsym Mod4+Shift+q kill
bindsym --no-warn Mod4+F1 nop posture keybinds
";
        assert_eq!(
            foot(&parse(config)),
            "⌘ Super   ⇧ Shift   ⌘ F1 closes this sheet"
        );
        // Shown while a key is held: nothing to press.
        let held = "bindsym Mod4+q kill\nbindsym Super_L exec posture keybinds show\n";
        assert_eq!(foot(&parse(held)), "⌘ Super");
    }

    #[test]
    fn workspace_rows_borrow_the_bars_glyphs() {
        let config = "bindsym Mod4+b workspace number 19:wb\n";
        let rows = &sheet(&parse(config))[0].1;
        assert_eq!(rows[0].label, "󰖟 b");
    }
}
