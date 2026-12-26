//! What the compositor and the installed apps know about the offers: the
//! app's name and icon, the title as it is now, where a window is, and what
//! a screen is called.
//!
//! A window is found by its identifier and never by its title. One the tree
//! does not have (a compositor that names no toplevels) is shown by the
//! title the portal gave.

use std::collections::{HashMap, HashSet};

use gio::prelude::*;
use swayipc::{Node, Output};

use posture_base_core::naming::display as naming;
use posture_base_core::sway::{tree, workspace};
use posture_devices::DeviceKey;
use posture_jump::jump::scene::{self, Scene};

use crate::offer::Source;

/// What is shown of one offer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub screen: bool,
    pub title: String,
    /// The app and the workspace, or the connector.
    pub detail: String,
    /// The app's icon as `gio::Icon::for_string` reads it; empty for none.
    pub icon: String,
    /// The picture's size in layout pixels; `None` when it is not known,
    /// and then there is no picture either.
    pub size: Option<(i32, i32)>,
    /// The name kept for the screen in the settings, looked up on the main
    /// thread.
    pub key: Option<DeviceKey>,
    /// In the tree: only such a window can be seen to close.
    pub found: bool,
    /// The compositor keeps this window out of shares (Poise's
    /// `poise_private`), and refuses to share it alone.
    pub private: bool,
}

impl Facts {
    /// The line under the title: where it is, or why it cannot be picked.
    pub fn note(&self) -> &str {
        if self.private {
            "Private, so it is not shared"
        } else {
            &self.detail
        }
    }
}

/// The screen the chooser opens on, and what is on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Here {
    pub connector: String,
    pub rect: (i32, i32, i32, i32),
    pub scene: Option<Scene>,
}

/// What was read from the compositor in one go.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub facts: Vec<Facts>,
    pub here: Option<Here>,
    /// Every private window, by identifier, whether it was offered or not.
    pub private: HashSet<String>,
}

/// Name and icon per app, by the ids a window may give.
pub type Apps = HashMap<String, (String, String)>;

/// Everything known about `sources` now. Blocks on the compositor's socket.
pub fn read(sources: &[Source]) -> Snapshot {
    let outputs = match posture_base_core::sway::ipc::connect() {
        Ok(mut c) => c.get_outputs().unwrap_or_default(),
        Err(e) => {
            log::info!("share: no compositor socket: {e}");
            Vec::new()
        }
    };
    let (tree, private) = tree().map_or((None, HashSet::new()), |(t, p)| (Some(t), p));
    let mut snapshot = snapshot(sources, tree.as_ref(), &outputs, &installed());
    for (facts, source) in snapshot.facts.iter_mut().zip(sources) {
        facts.private = matches!(source, Source::Window { id, .. } if private.contains(id));
    }
    snapshot.private = private;
    snapshot
}

/// The compositor's tree, and the private windows in it. Blocks on its
/// socket.
pub fn tree() -> Option<(Node, HashSet<String>)> {
    let json = posture_base_core::sway::ipc::tree_json()
        .inspect_err(|e| log::info!("share: {e}"))
        .ok()?;
    let mut private = HashSet::new();
    private_windows(&json, &mut private);
    let tree = serde_json::from_value(json)
        .inspect_err(|e| log::warn!("share: the tree does not read: {e}"))
        .ok()?;
    Some((tree, private))
}

/// The identifiers of the windows that say `poise_private`, whatever its
/// value: a level this build does not know is private too.
fn private_windows(node: &serde_json::Value, out: &mut HashSet<String>) {
    let says = node.get("poise_private").is_some_and(|v| !v.is_null());
    if says && let Some(id) = node["foreign_toplevel_identifier"].as_str() {
        out.insert(id.to_string());
    }
    for list in ["nodes", "floating_nodes"] {
        for child in node[list].as_array().into_iter().flatten() {
            private_windows(child, out);
        }
    }
}

/// The installed apps, by desktop file name.
fn installed() -> Apps {
    let mut apps = Apps::new();
    for app in gio::AppInfo::all() {
        let Some(id) = app.id() else { continue };
        let id = id.trim_end_matches(".desktop").to_lowercase();
        let icon = app
            .icon()
            .and_then(|i| IconExt::to_string(&i))
            .map(|s| s.to_string())
            .unwrap_or_default();
        let entry = (app.name().to_string(), icon);
        // `org.mozilla.firefox` also answers to `firefox`, unless something
        // is called just that.
        if let Some((_, tail)) = id.rsplit_once('.') {
            apps.entry(tail.to_string())
                .or_insert_with(|| entry.clone());
        }
        apps.insert(id, entry);
    }
    apps
}

/// The name and the icon for a window's `app_id`.
fn app(apps: &Apps, app_id: &str) -> (String, String) {
    let id = app_id.to_lowercase();
    let tail = id.rsplit('.').next().unwrap_or(&id);
    if let Some(found) = apps.get(&id).or_else(|| apps.get(tail)) {
        return found.clone();
    }
    // Not installed: its own word for itself, and an icon of that name if
    // the theme has one.
    let word = app_id.rsplit('.').next().unwrap_or(app_id);
    let mut chars = word.chars();
    let name = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    (name, id)
}

pub fn snapshot(
    sources: &[Source],
    tree: Option<&Node>,
    outputs: &[Output],
    apps: &Apps,
) -> Snapshot {
    let titles = tree.map(titles).unwrap_or_default();
    let facts = sources
        .iter()
        .map(|source| match source {
            Source::Screen {
                connector,
                description,
            } => screen(connector, description, outputs),
            Source::Window { id, title } => {
                let title = titles.get(id.as_str()).cloned().unwrap_or(title.clone());
                window(tree.and_then(|t| scene::find_window(t, id)), title, apps)
            }
        })
        .collect();
    let here = outputs.iter().find(|o| o.focused).map(|o| Here {
        connector: o.name.clone(),
        rect: (o.rect.x, o.rect.y, o.rect.width, o.rect.height),
        scene: tree.and_then(|t| scene::scene(t, o.current_workspace.as_deref()?)),
    });
    Snapshot {
        facts,
        here,
        private: HashSet::new(),
    }
}

/// Every window's title as it is now, by identifier.
pub fn titles(tree: &Node) -> HashMap<String, String> {
    let mut out = HashMap::new();
    tree::for_each(tree, |node, _| {
        if let Some(id) = &node.foreign_toplevel_identifier {
            out.insert(id.clone(), node.name.clone().unwrap_or_default());
        }
    });
    out
}

fn screen(connector: &str, description: &str, outputs: &[Output]) -> Facts {
    let Some(o) = outputs.iter().find(|o| o.name == connector) else {
        return Facts {
            screen: true,
            title: if description.is_empty() {
                connector.to_string()
            } else {
                description.to_string()
            },
            detail: connector.to_string(),
            ..Facts::default()
        };
    };
    let title = naming::auto_name(&o.name, &o.make, &o.model);
    let mut detail = Vec::new();
    if title != connector {
        detail.push(connector.to_string());
    }
    if let Some(m) = &o.current_mode {
        detail.push(format!("{} \u{00d7} {}", m.width, m.height));
    }
    Facts {
        screen: true,
        detail: detail.join(" \u{00b7} "),
        title,
        icon: String::new(),
        size: (o.rect.width > 0 && o.rect.height > 0).then_some((o.rect.width, o.rect.height)),
        key: Some(DeviceKey::Display(naming::key(
            &o.name, &o.make, &o.model, &o.serial,
        ))),
        found: false,
        private: false,
    }
}

fn window(found: Option<(scene::Window, String)>, title: String, apps: &Apps) -> Facts {
    let Some((win, ws)) = found else {
        return Facts {
            title: or_untitled(title, ""),
            detail: "Window".into(),
            ..Facts::default()
        };
    };
    let (name, icon) = app(apps, &win.app);
    let place = if ws.is_empty() || ws.starts_with("__") {
        "hidden".to_string()
    } else {
        format!("workspace {}", workspace::label_for_name(&ws))
    };
    Facts {
        screen: false,
        title: or_untitled(title, &name),
        detail: if name.is_empty() {
            place
        } else {
            format!("{name} \u{00b7} {place}")
        },
        icon,
        size: (win.w > 0 && win.h > 0).then_some((win.w, win.h)),
        key: None,
        found: true,
        private: false,
    }
}

fn or_untitled(title: String, app: &str) -> String {
    if !title.trim().is_empty() {
        title
    } else if !app.is_empty() {
        app.to_string()
    } else {
        "Untitled window".into()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Value {
        json!({"x": x, "y": y, "width": w, "height": h})
    }

    /// A node with every field `swayipc` requires, overridden by `extra`.
    fn node(extra: Value) -> Value {
        let r = rect(0, 0, 1440, 900);
        let mut base = json!({
            "id": 0, "type": "con", "focus": [], "nodes": [], "floating_nodes": [],
            "border": "none", "current_border_width": 0, "layout": "none",
            "orientation": "none", "percent": null, "rect": r, "window_rect": r,
            "deco_rect": r, "geometry": r, "urgent": false, "focused": false,
            "marks": [], "sticky": false, "fullscreen_mode": 0,
        });
        if let (Value::Object(b), Value::Object(e)) = (&mut base, extra) {
            b.extend(e);
        }
        base
    }

    fn view(id: i64, ident: Option<&str>, app: &str, title: &str) -> Value {
        node(json!({
            "id": id, "pid": 100 + id, "app_id": app, "name": title,
            "foreign_toplevel_identifier": ident,
            "rect": rect(0, 0, 720, 900), "window_rect": rect(0, 0, 720, 900),
        }))
    }

    fn tree(views: Vec<Value>) -> Node {
        let ws =
            node(json!({"id": 10, "type": "workspace", "num": 1, "name": "1", "nodes": views}));
        let out = node(json!({"id": 3, "type": "output", "name": "eDP-1", "nodes": [ws]}));
        serde_json::from_value(node(json!({"id": 1, "type": "root", "nodes": [out]}))).unwrap()
    }

    fn window(id: &str, title: &str) -> Source {
        Source::Window {
            id: id.into(),
            title: title.into(),
        }
    }

    fn apps() -> Apps {
        Apps::from([(
            "firefox".to_string(),
            ("Firefox".to_string(), "firefox".to_string()),
        )])
    }

    #[test]
    fn a_window_is_found_by_its_identifier_not_its_title() {
        let t = tree(vec![
            view(20, Some("p-1"), "org.mozilla.firefox", "same"),
            view(21, Some("p-2"), "foot", "same"),
        ]);
        let s = snapshot(
            &[window("p-2", "same"), window("p-1", "same")],
            Some(&t),
            &[],
            &apps(),
        );
        assert!(
            s.facts[0].detail.starts_with("Foot \u{b7} "),
            "{:?}",
            s.facts[0]
        );
        assert!(
            s.facts[1].detail.starts_with("Firefox \u{b7} "),
            "{:?}",
            s.facts[1]
        );
        assert_eq!(s.facts[1].icon, "firefox");
        assert_eq!(s.facts[0].size, Some((720, 900)));
    }

    #[test]
    fn the_title_is_the_one_it_has_now() {
        let t = tree(vec![view(20, Some("p-1"), "foot", "after")]);
        let s = snapshot(&[window("p-1", "before")], Some(&t), &[], &apps());
        assert_eq!(s.facts[0].title, "after");
        assert_eq!(titles(&t).get("p-1").map(String::as_str), Some("after"));
    }

    #[test]
    fn without_an_identifier_in_the_tree_the_portals_title_stands() {
        // A compositor that names no toplevels, and one that did not answer.
        let t = tree(vec![view(20, None, "foot", "inbox")]);
        for tree in [Some(&t), None] {
            let s = snapshot(&[window("p-1", "inbox")], tree, &[], &apps());
            let f = &s.facts[0];
            assert_eq!((f.title.as_str(), f.found, f.size), ("inbox", false, None));
        }
    }

    #[test]
    fn private_windows_are_found_wherever_they_are() {
        let mut shown = view(20, Some("p-1"), "foot", "a");
        shown["poise_private"] = json!("on");
        let mut later = view(21, Some("p-2"), "foot", "b");
        later["poise_private"] = json!("a level to come");
        let mut plain = view(22, Some("p-3"), "foot", "c");
        plain["poise_private"] = Value::Null;
        let ws = node(json!({"nodes": [shown, plain], "floating_nodes": [later]}));
        let mut found = HashSet::new();
        private_windows(&node(json!({"nodes": [ws]})), &mut found);
        assert_eq!(found, HashSet::from(["p-1".into(), "p-2".into()]));
    }

    #[test]
    fn the_identifier_is_never_shown() {
        let t = tree(vec![view(20, Some("poise-16a-1"), "foot", "")]);
        for tree in [Some(&t), None] {
            let s = snapshot(&[window("poise-16a-1", "")], tree, &[], &apps());
            let f = &s.facts[0];
            assert!(!f.title.trim().is_empty());
            assert!(!f.title.contains("poise-16a") && !f.detail.contains("poise-16a"));
        }
    }

    #[test]
    fn a_screen_the_compositor_does_not_know_keeps_the_portals_words() {
        let source = |description: &str| Source::Screen {
            connector: "DP-3".into(),
            description: description.into(),
        };
        let s = snapshot(&[source("Dell U2723QE"), source("")], None, &[], &apps());
        assert_eq!(s.facts[0].title, "Dell U2723QE");
        assert_eq!(s.facts[1].title, "DP-3");
        assert!(s.facts[0].screen && s.facts[0].size.is_none());
    }
}
