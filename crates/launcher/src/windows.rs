//! The open windows the launcher offers: "Go to" rows above an app that is
//! already running, and every window of an app on Tab.
//!
//! Both read sway's tree over IPC, so both run on a worker (`run_search`,
//! `show_windows_of`), never on a keystroke's frame.

use posture_jump::jump::scene::{WindowTarget, window_targets, workspaces_in_order};
use swayipc::Node;

use crate::elephant::SearchResult;

use super::{MAX_WINDOW_ROWS, WINDOW_PROVIDER};

/// Rich open-window metadata for CinemaScope's panoramic deck and 1:1 Spatial
/// Zoom (backed by `jump::scene::window_targets` / `all_windows`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowEntry {
    pub con_id: i64,
    pub toplevel_id: Option<String>,
    pub app_id: String,
    pub app_name: String,
    pub title: String,
    pub workspace: String,
    pub output: String,
    pub local_rect: (i32, i32, i32, i32),
    pub output_size: (i32, i32),
}

impl WindowEntry {
    fn from_target(t: WindowTarget, app_name: String) -> Self {
        Self {
            con_id: t.window.con_id,
            toplevel_id: t.window.id,
            app_id: t.window.app,
            app_name,
            title: t.title,
            workspace: t.workspace,
            output: t.output,
            local_rect: t.local_rect,
            output_size: t.output_size,
        }
    }
}

/// Parse the Sway container id from a `WINDOW_PROVIDER` result identifier
/// (`"<con_id> <toplevel_id>"`).
pub fn parse_con_id(identifier: &str) -> Option<i64> {
    identifier.split_whitespace().next()?.parse().ok()
}

/// The windows already open for the best application match, as rows. Their
/// identifier is `<con_id> <foreign toplevel identifier>`: the first to go
/// there, the second to show it.
pub(super) fn running_windows<'a>(
    query: &str,
    mut apps: impl Iterator<Item = &'a SearchResult>,
) -> Vec<SearchResult> {
    let app = apps.next();
    let names = app.map(app_names).unwrap_or_default();
    let words = title_words(query);
    if names.is_empty() && words.is_empty() {
        return Vec::new();
    }
    let Some(tree) = posture_base_core::sway::ipc::connect()
        .ok()
        .and_then(|mut c| c.get_tree().ok())
    else {
        return Vec::new();
    };
    window_rows(&tree, &words, app, crate::apps::of_window)
}

/// [`running_windows`], from what was read: the compositor's tree, and
/// `installed`, the app a window's app_id belongs to.
fn window_rows(
    tree: &Node,
    words: &[String],
    app: Option<&SearchResult>,
    installed: impl Fn(&str) -> Option<SearchResult>,
) -> Vec<SearchResult> {
    let names = app.map(app_names).unwrap_or_default();
    // Going to the window one is in does nothing, and as the first row it
    // would take Enter from the app itself.
    let front = posture_jump::jump::scene::front_window(tree);
    let windows: Vec<_> = posture_jump::jump::scene::all_windows(tree)
        .into_iter()
        .filter(|(w, _, _)| w.id.is_some() && Some(w.con_id) != front)
        .collect();
    // A window whose title has the query in it comes first: that is the one
    // being asked for by name. Then the windows of the app that matched.
    let by_title = windows
        .iter()
        .filter(|(_, _, title)| title_matches(words, title));
    let by_app = windows.iter().filter(|(w, _, title)| {
        !title_matches(words, title) && names.iter().any(|n| same_app(n, &w.app))
    });
    by_title
        .chain(by_app)
        .take(MAX_WINDOW_ROWS)
        .map(|(w, ws, title)| {
            let of = app
                .filter(|a| is_app_of(a, &w.app))
                .cloned()
                .or_else(|| installed(&w.app));
            window_result(w, ws, title, of.as_ref())
        })
        .collect()
}

/// The words a window title has to contain, lowercased. None for a query
/// under two characters, which would match nearly every title.
fn title_words(query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    if query.chars().count() < 2 {
        return Vec::new();
    }
    query.split_whitespace().map(str::to_string).collect()
}

/// Whether every query word is in the title, in any case.
fn title_matches(words: &[String], title: &str) -> bool {
    if words.is_empty() {
        return false;
    }
    let title = title.to_lowercase();
    words.iter().all(|w| title.contains(w.as_str()))
}

/// What an application result could be called as a window's app_id: its
/// desktop entry and its icon name, lowercased, without `.desktop`.
fn app_names(result: &SearchResult) -> Vec<String> {
    let mut names = Vec::new();
    for raw in [&result.identifier, &result.icon] {
        let base = raw.rsplit('/').next().unwrap_or(raw);
        let name = base.trim_end_matches(".desktop").to_lowercase();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// A desktop-entry name and an app_id name the same app: exactly, or by the
/// last part of a reverse-DNS id (`org.mozilla.firefox` is `firefox`).
fn same_app(name: &str, app_id: &str) -> bool {
    let id = app_id.to_lowercase();
    let tail = |s: &str| s.rsplit('.').next().unwrap_or(s).to_string();
    id == name || tail(&id) == tail(name)
}

/// Whether `app` is the application a window with `app_id` is of.
pub(crate) fn is_app_of(app: &SearchResult, app_id: &str) -> bool {
    app_names(app).iter().any(|n| same_app(n, app_id))
}

/// The app ids of every window open now, read once per open on a worker:
/// what the foot's Tab hint is decided from, without a count.
pub(super) fn open_app_ids() -> Vec<String> {
    let Some(tree) = posture_base_core::sway::ipc::connect()
        .ok()
        .and_then(|mut c| c.get_tree().ok())
    else {
        return Vec::new();
    };
    posture_jump::jump::scene::all_windows(&tree)
        .into_iter()
        .filter(|(w, _, _)| w.id.is_some())
        .map(|(w, _, _)| w.app)
        .collect()
}

/// How many open windows in `open` belong to `app` (for `Tab ▸ N` badges).
pub(super) fn open_window_count(app: &SearchResult, open: &[String]) -> usize {
    let names = app_names(app);
    if names.is_empty() {
        return 0;
    }
    open.iter()
        .filter(|id| names.iter().any(|n| same_app(n, id)))
        .count()
}

/// Every window of the app `app` is a result for, for Tab on its row. Empty
/// when none is open.
pub(super) fn windows_of_app(app: &SearchResult) -> Vec<SearchResult> {
    let names = app_names(app);
    if names.is_empty() {
        return Vec::new();
    }
    let Some(tree) = posture_base_core::sway::ipc::connect()
        .ok()
        .and_then(|mut c| c.get_tree().ok())
    else {
        return Vec::new();
    };
    posture_jump::jump::scene::all_windows(&tree)
        .into_iter()
        .filter(|(w, _, _)| w.id.is_some() && names.iter().any(|n| same_app(n, &w.app)))
        .map(|(w, ws, title)| window_result(&w, &ws, &title, Some(app)))
        .collect()
}

/// Snapshot of all non-scratchpad workspaces and rich [`WindowEntry`] targets
/// for an application (CinemaScope drilldown on `Tab` from a running app row).
pub(super) fn windows_of_app_entries(app: &SearchResult) -> (Vec<String>, Vec<WindowEntry>) {
    let names = app_names(app);
    if names.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let Some(tree) = posture_base_core::sway::ipc::connect()
        .ok()
        .and_then(|mut c| c.get_tree().ok())
    else {
        return (Vec::new(), Vec::new());
    };
    let workspaces = workspaces_in_order(&tree);
    let entries = window_targets(&tree)
        .into_iter()
        .filter(|t| names.iter().any(|n| same_app(n, &t.window.app)))
        .map(|t| WindowEntry::from_target(t, app.text.clone()))
        .collect();
    (workspaces, entries)
}

/// Snapshot of all non-scratchpad workspaces and every open Sway window,
/// ordered with title/query matches first and an optional `focus_con_id` moved
/// to the front (CinemaScope drilldown on a direct window match or global deck).
pub(super) fn all_window_entries(
    query: &str,
    focus_con_id: Option<i64>,
) -> (Vec<String>, Vec<WindowEntry>) {
    let Some(tree) = posture_base_core::sway::ipc::connect()
        .ok()
        .and_then(|mut c| c.get_tree().ok())
    else {
        return (Vec::new(), Vec::new());
    };
    let workspaces = workspaces_in_order(&tree);
    let words = title_words(query);
    let all = window_targets(&tree);

    let mut entries: Vec<WindowEntry> = all
        .into_iter()
        .map(|t| {
            let app_name = t.window.app.clone();
            WindowEntry::from_target(t, app_name)
        })
        .collect();

    if !words.is_empty() {
        let mut matched = Vec::new();
        let mut rest = Vec::new();
        for e in entries {
            let hit = title_matches(&words, &e.title)
                || title_matches(&words, &e.app_id)
                || focus_con_id == Some(e.con_id);
            if hit {
                matched.push(e);
            } else {
                rest.push(e);
            }
        }
        // When a specific query matched windows, show those matches cleanly;
        // otherwise keep all open windows so CinemaScope is never blank.
        entries = if matched.is_empty() { rest } else { matched };
    }

    if let Some(con_id) = focus_con_id
        && let Some(pos) = entries.iter().position(|e| e.con_id == con_id)
        && pos > 0
    {
        let target = entries.remove(pos);
        entries.insert(0, target);
    }

    (workspaces, entries)
}

fn window_result(
    w: &posture_jump::jump::scene::Window,
    ws: &str,
    title: &str,
    app: Option<&SearchResult>,
) -> SearchResult {
    // Of no installed app: its own word for itself, as its name and as an
    // icon, which a theme may have.
    let name = app.map_or(w.app.as_str(), |a| a.text.as_str());
    let icon = app.map_or(w.app.as_str(), |a| a.icon.as_str());
    SearchResult {
        identifier: format!("{} {}", w.con_id, w.id.clone().unwrap_or_default()),
        text: format!("Go to {}", if title.is_empty() { &w.app } else { title }),
        subtext: format!("{name} \u{00b7} open on workspace {ws}"),
        icon: icon.to_string(),
        provider: WINDOW_PROVIDER.to_string(),
        score: 0,
        actions: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_matches_every_query_word_in_any_case() {
        let words = title_words("dreaded Board");
        assert!(title_matches(
            &words,
            "The dreaded board view · The project - Google Chrome"
        ));
        assert!(!title_matches(&words, "The dreaded list view"));
        assert!(title_matches(
            &title_words("youtube"),
            "(238) YouTube - Google Chrome"
        ));
    }

    #[test]
    fn a_one_letter_query_matches_no_title() {
        assert!(!title_matches(
            &title_words("y"),
            "(238) YouTube - Google Chrome"
        ));
        assert!(!title_matches(&title_words(" "), "anything"));
    }

    fn app(identifier: &str, icon: &str) -> SearchResult {
        SearchResult {
            identifier: identifier.into(),
            text: String::new(),
            subtext: String::new(),
            icon: icon.into(),
            provider: "desktopapplications".into(),
            score: 0,
            actions: Vec::new(),
        }
    }

    /// Workspace 1 with two foot windows and a browser, `front` focused.
    fn desk(front: i64) -> Node {
        let rect = serde_json::json!({"x": 0, "y": 0, "width": 1280, "height": 800});
        let node = |extra: serde_json::Value| {
            let mut n = serde_json::json!({
                "id": 0, "type": "con", "focus": [], "nodes": [], "floating_nodes": [],
                "border": "none", "current_border_width": 0, "layout": "none",
                "orientation": "none", "percent": null, "rect": rect, "window_rect": rect,
                "deco_rect": rect, "geometry": rect, "urgent": false, "focused": false,
                "marks": [], "sticky": false,
            });
            for (k, v) in extra.as_object().unwrap() {
                n[k] = v.clone();
            }
            n
        };
        let window = |id: i64, app: &str, title: &str| {
            node(serde_json::json!({
                "id": id, "pid": 1, "app_id": app, "name": title,
                "foreign_toplevel_identifier": format!("t{id}"),
            }))
        };
        let mut focus = vec![10, 11, 12];
        focus.sort_by_key(|id| *id != front);
        let ws = node(serde_json::json!({
            "id": 3, "type": "workspace", "name": "1", "num": 1, "focus": focus,
            "nodes": [
                window(10, "foot", "alice: ~"),
                window(11, "foot", "alice: notes"),
                window(12, "org.mozilla.firefox", "foot, the terminal - Mozilla Firefox"),
            ],
        }));
        let output = node(serde_json::json!({
            "id": 2, "type": "output", "name": "eDP-1", "focus": [3], "nodes": [ws],
        }));
        let root = node(serde_json::json!({
            "id": 1, "type": "root", "name": "root", "focus": [2], "nodes": [output],
        }));
        serde_json::from_value(root).unwrap()
    }

    fn firefox(app_id: &str) -> Option<SearchResult> {
        let mut row = app("org.mozilla.firefox.desktop", "firefox");
        row.text = "Firefox".into();
        is_app_of(&row, app_id).then_some(row)
    }

    #[test]
    fn the_window_in_front_is_no_place_to_go() {
        let foot = app("foot.desktop", "foot");
        let ids = |front, query: &str| -> Vec<i64> {
            window_rows(&desk(front), &title_words(query), Some(&foot), firefox)
                .iter()
                .filter_map(|r| parse_con_id(&r.identifier))
                .collect()
        };
        assert_eq!(ids(10, "foot"), [12, 11]);
        assert_eq!(ids(11, "foot"), [12, 10]);
        // Neither when it is the title that matches.
        assert_eq!(ids(12, "foot"), [10, 11]);
        assert!(ids(12, "mozilla").iter().all(|id| *id != 12));
    }

    #[test]
    fn a_window_row_has_the_name_and_icon_of_its_own_app() {
        let mut foot = app("foot.desktop", "foot-icon");
        foot.text = "Foot".into();
        let rows = window_rows(&desk(10), &title_words("foot"), Some(&foot), firefox);
        let said: Vec<_> = rows
            .iter()
            .map(|r| (r.subtext.as_str(), r.icon.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("Firefox \u{00b7} open on workspace 1", "firefox"),
                ("Foot \u{00b7} open on workspace 1", "foot-icon"),
            ]
        );
        // Of no installed app: what it calls itself.
        let rows = window_rows(&desk(10), &title_words("mozilla"), None, |_| None);
        assert_eq!(rows[0].icon, "org.mozilla.firefox");
    }

    #[test]
    fn an_application_is_named_by_its_entry_and_its_icon() {
        let names = app_names(&app(
            "/usr/share/applications/org.mozilla.firefox.desktop",
            "firefox",
        ));
        assert_eq!(names, ["org.mozilla.firefox", "firefox"]);
        assert_eq!(
            app_names(&app("Alacritty.desktop", "Alacritty")),
            ["alacritty"]
        );
    }

    #[test]
    fn a_window_matches_by_app_id_or_its_reverse_dns_tail() {
        assert!(same_app("alacritty", "Alacritty"));
        assert!(same_app("org.mozilla.firefox", "firefox"));
        assert!(same_app("firefox", "org.mozilla.firefox"));
        assert!(!same_app("code", "claude"));
    }
}
