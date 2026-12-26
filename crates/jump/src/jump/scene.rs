//! What a workspace looks like, as rectangles: the windows sway would draw if
//! you switched to it, where it would draw them, and in which order.
//!
//! The card's live picture of a workspace is composed from per-window
//! captures (see `live.rs`). A capture is one window's pixels and nothing
//! about where the window sits, so the placement comes from the tree, which
//! already holds it: every view's `rect` is in the output's layout
//! coordinates.
//!
//! The picture is the bounding box of the window content, not the workspace
//! and not the output. That leaves out the bar and the outer gaps, which are
//! the same on every tile, and it keeps every pixel of every window: the tile
//! fits the box whole and never crops (see [`fit`]). A fullscreen view's box is
//! its own rect, the whole output, bar area included.
//!
//! Only what would be on screen is kept. A tabbed or stacked container shows
//! its most recently focused child and none of the others, a fullscreen view
//! is the whole picture, and floating views go on top in the order sway
//! stacks them. Drawing every view would put hidden tabs over the visible one
//! and make the picture wrong in exactly the case where it is hardest to
//! tell.
//!
//! No GTK here, so every rule above is a unit test.

use std::ops::ControlFlow;

use swayipc::{Node, NodeLayout, NodeType};

/// A workspace's visible windows, relative to the top-left of their bounding
/// box. `width` and `height` are the box's; an empty workspace's box is the
/// workspace itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    /// Where the pictured area starts in the output layout: the windows'
    /// bounding box, which is what a picture of the scene shows.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Bottom first: tiled views, then floating ones.
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// The `foreign_toplevel_identifier`, which is how a capture finds this
    /// window. `None` when sway gave none; the window is drawn as its icon.
    pub id: Option<String>,
    /// `app_id`, or the X11 class, for the icon and the fallback tile.
    pub app: String,
    /// sway's container id, for `[con_id=N] focus`.
    pub con_id: i64,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// The scene for the workspace called `name`, or `None` when it is gone.
pub fn scene(tree: &Node, name: &str) -> Option<Scene> {
    let ws = find_workspace(tree, name)?;
    let mut windows = visible(ws);

    let Some((x0, y0, x1, y1)) = windows
        .iter()
        .map(|w| (w.x, w.y, w.x + w.w, w.y + w.h))
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
    else {
        return Some(Scene {
            x: ws.rect.x,
            y: ws.rect.y,
            width: ws.rect.width,
            height: ws.rect.height,
            windows,
        });
    };
    for w in &mut windows {
        w.x -= x0;
        w.y -= y0;
    }
    Some(Scene {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
        windows,
    })
}

/// The windows a workspace shows, in layout coordinates, bottom first.
///
/// A fullscreen view is the whole picture, at its own rect: the output's,
/// which is larger than the workspace's when a bar reserves space.
fn visible(ws: &Node) -> Vec<Window> {
    let mut windows = Vec::new();
    if let Some(full) = find_fullscreen(ws) {
        windows.push(content(full));
    } else {
        for child in &ws.nodes {
            tiled(child, &mut windows);
        }
        for child in &ws.floating_nodes {
            // A floating container can hold a whole tiled subtree.
            tiled(child, &mut windows);
        }
    }
    windows
}

/// A rectangle on screen, turned into a piece of one window.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub window: Window,
    /// The workspace it is on.
    pub workspace: String,
    /// The piece, as fractions of the window's content: x, y, width, height,
    /// each in 0..=1. Fractions and not pixels, because a capture's buffer is
    /// the window at the output's scale and the rect is in layout pixels.
    pub frac: (f64, f64, f64, f64),
}

/// The window showing at the middle of `rect` on `output`, and the part of
/// it `rect` covers. `rect` is in the output's own logical coordinates, as a
/// region selector reports it. The topmost window wins: floating over tiled,
/// fullscreen over all.
pub fn window_at(tree: &Node, output: &str, rect: (f64, f64, f64, f64)) -> Option<Region> {
    let out = tree
        .nodes
        .iter()
        .find(|n| n.node_type == NodeType::Output && n.name.as_deref() == Some(output))?;
    // An output's focus list starts with the workspace it shows.
    let ws = out
        .focus
        .first()
        .and_then(|id| out.nodes.iter().find(|n| n.id == *id))?;
    let (x, y, w, h) = (
        f64::from(out.rect.x) + rect.0,
        f64::from(out.rect.y) + rect.1,
        rect.2,
        rect.3,
    );
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let window = visible(ws).into_iter().rev().find(|win| {
        let (wx, wy) = (f64::from(win.x), f64::from(win.y));
        cx >= wx && cx < wx + f64::from(win.w) && cy >= wy && cy < wy + f64::from(win.h)
    })?;
    let (wx, wy, ww, wh) = (
        f64::from(window.x),
        f64::from(window.y),
        f64::from(window.w).max(1.0),
        f64::from(window.h).max(1.0),
    );
    // Clamped to the window: a drag that ran past its edge takes what of it
    // there is.
    let x0 = ((x - wx) / ww).clamp(0.0, 1.0);
    let y0 = ((y - wy) / wh).clamp(0.0, 1.0);
    let x1 = ((x + w - wx) / ww).clamp(0.0, 1.0);
    let y1 = ((y + h - wy) / wh).clamp(0.0, 1.0);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Region {
        window,
        workspace: ws.name.clone().unwrap_or_default(),
        frac: (x0, y0, x1 - x0, y1 - y0),
    })
}

/// Every window, on every workspace, in tree order: each with the workspace
/// holding it and its title. The scratchpad's are left out; they are not on
/// a workspace anyone can see.
pub fn all_windows(tree: &Node) -> Vec<(Window, String, String)> {
    let mut out = Vec::new();
    posture_base_core::sway::tree::for_each(tree, |node, ws| {
        if let Some(ws) = ws
            && !ws.starts_with("__")
            && is_view(node)
        {
            out.push((
                content(node),
                ws.to_string(),
                node.name.clone().unwrap_or_default(),
            ));
        }
    });
    out
}

/// The window in front: the one the keyboard is in, or was in before a
/// surface of ours took it. `None` on an empty workspace.
///
/// Read off the focus lists, whose first entry is the most recent. A node's
/// own `focused` is false for every window while a layer surface has the
/// keyboard, which is exactly when the launcher asks.
pub fn front_window(tree: &Node) -> Option<i64> {
    let mut node = tree;
    loop {
        let next = node.focus.first()?;
        node = (node.nodes.iter())
            .chain(&node.floating_nodes)
            .find(|n| n.id == *next)?;
        if is_view(node) {
            return Some(node.id);
        }
    }
}

/// Output-local target geometry for one Sway window, used by Helm CinemaScope's
/// 1:1 Spatial Zoom to fly a preview card straight into the real window rect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowTarget {
    pub window: Window,
    pub workspace: String,
    pub title: String,
    /// Name of the output holding this window (e.g. `"eDP-1"`, `"HEADLESS-1"`).
    pub output: String,
    /// Window content rect in its output's logical coordinates (`x - out.x`,
    /// `y - out.y`, `w`, `h`).
    pub local_rect: (i32, i32, i32, i32),
    /// Logical dimensions `(width, height)` of the output holding this window.
    pub output_size: (i32, i32),
}

/// Every non-scratchpad window on every output, with its output-local target
/// rectangle computed from [`all_windows`] and its enclosing output's `rect`.
pub fn window_targets(tree: &Node) -> Vec<WindowTarget> {
    let mut out = Vec::new();
    for output in &tree.nodes {
        if output.node_type != NodeType::Output {
            continue;
        }
        let output_name = output.name.clone().unwrap_or_default();
        if output_name.starts_with("__") {
            continue;
        }
        let ox = output.rect.x;
        let oy = output.rect.y;
        let output_size = (output.rect.width, output.rect.height);
        for (window, workspace, title) in all_windows(output) {
            let local_rect = (window.x - ox, window.y - oy, window.w, window.h);
            out.push(WindowTarget {
                window,
                workspace,
                title,
                output: output_name.clone(),
                local_rect,
                output_size,
            });
        }
    }
    out
}

/// All non-scratchpad workspace names in tree order (for CinemaScope's top
/// Workspace Rail).
pub fn workspaces_in_order(tree: &Node) -> Vec<String> {
    let mut out = Vec::new();
    for output in &tree.nodes {
        if output.node_type != NodeType::Output {
            continue;
        }
        if output.name.as_deref().is_some_and(|n| n.starts_with("__")) {
            continue;
        }
        for node in &output.nodes {
            if node.node_type == NodeType::Workspace
                && let Some(name) = node.name.as_deref()
                && !name.starts_with("__")
            {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// A window by its identifier, wherever it is, and the workspace holding it.
pub fn find_window(tree: &Node, id: &str) -> Option<(Window, String)> {
    posture_base_core::sway::tree::walk(tree, &mut |node, ws| {
        if is_view(node) && node.foreign_toplevel_identifier.as_deref() == Some(id) {
            ControlFlow::Break((content(node), ws.unwrap_or_default().to_string()))
        } else {
            ControlFlow::Continue(())
        }
    })
}

fn find_workspace<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    if node.node_type == NodeType::Workspace && node.name.as_deref() == Some(name) {
        return Some(node);
    }
    node.nodes.iter().find_map(|c| find_workspace(c, name))
}

fn find_fullscreen(node: &Node) -> Option<&Node> {
    if is_view(node) && node.fullscreen_mode == Some(1) {
        return Some(node);
    }
    node.nodes
        .iter()
        .chain(node.floating_nodes.iter())
        .find_map(find_fullscreen)
}

/// A view is a node that holds a client. Containers hold nodes.
fn is_view(node: &Node) -> bool {
    node.nodes.is_empty()
        && matches!(node.node_type, NodeType::Con | NodeType::FloatingCon)
        && (node.pid.is_some() || node.app_id.is_some() || node.window_properties.is_some())
}

/// Walk a tiled subtree and push the views that are on screen.
fn tiled(node: &Node, out: &mut Vec<Window>) {
    if is_view(node) {
        out.push(content(node));
        return;
    }
    match node.layout {
        NodeLayout::Tabbed | NodeLayout::Stacked => {
            // One child is shown: the one focused most recently, which is
            // the head of `focus`. A container nothing was ever focused in
            // shows its first child, which is what sway does too.
            let shown = node
                .focus
                .first()
                .and_then(|id| node.nodes.iter().find(|c| c.id == *id))
                .or_else(|| node.nodes.first());
            if let Some(child) = shown {
                tiled(child, out);
            }
        }
        _ => {
            for child in &node.nodes {
                tiled(child, out);
            }
        }
    }
    for child in &node.floating_nodes {
        tiled(child, out);
    }
}

/// A view's content area in layout coordinates: `window_rect` is relative
/// to `rect` and leaves out the border and the title bar.
fn content(node: &Node) -> Window {
    let r = &node.rect;
    let c = &node.window_rect;
    window(node, (r.x + c.x, r.y + c.y, c.width, c.height))
}

fn window(node: &Node, (x, y, w, h): (i32, i32, i32, i32)) -> Window {
    let app = node
        .app_id
        .clone()
        .or_else(|| {
            node.window_properties
                .as_ref()
                .and_then(|p| p.class.clone())
        })
        .unwrap_or_default();
    Window {
        id: node.foreign_toplevel_identifier.clone(),
        app,
        con_id: node.id,
        x,
        y,
        w,
        h,
    }
}

/// Where a scene lands in a box of `box_w` by `box_h`: the scale and the
/// offset that fit it whole, centered.
///
/// Whole, always. Filling the box instead would crop the scene's edges, and
/// the edges are window content: a terminal's first column, a browser's
/// scrollbar. A scene whose aspect differs from the box's gets thin bands.
/// The tile never changes size for it.
pub fn fit(scene_w: i32, scene_h: i32, box_w: i32, box_h: i32) -> (f64, f64, f64) {
    if scene_w <= 0 || scene_h <= 0 || box_w <= 0 || box_h <= 0 {
        return (0.0, 0.0, 0.0);
    }
    let (sw, sh, bw, bh) = (
        f64::from(scene_w),
        f64::from(scene_h),
        f64::from(box_w),
        f64::from(box_h),
    );
    let s = (bw / sw).min(bh / sh);
    (s, (bw - sw * s) / 2.0, (bh - sh * s) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::super::place::fixture::{node, output, tree};
    use super::*;
    use serde_json::{Value, json};

    fn r(x: i32, y: i32, w: i32, h: i32) -> Value {
        json!({"x": x, "y": y, "width": w, "height": h})
    }

    /// A view at `rect`, whose content fills it.
    fn view(id: i64, ident: &str, app: &str, rect: Value) -> Value {
        let (w, h) = (rect["width"].clone(), rect["height"].clone());
        node(json!({
            "id": id, "type": "con", "pid": 100 + id, "app_id": app,
            "foreign_toplevel_identifier": ident,
            "rect": rect, "window_rect": {"x": 0, "y": 0, "width": w, "height": h},
        }))
    }

    fn container(id: i64, layout: &str, focus: Vec<i64>, children: Vec<Value>) -> Value {
        node(json!({
            "id": id, "type": "con", "layout": layout,
            "focus": focus, "nodes": children,
        }))
    }

    /// One output with one workspace `"1"` at y = 30 (below a 30 px bar).
    fn ws(tiled: Vec<Value>, floating: Vec<Value>) -> Node {
        let ws = node(json!({
            "id": 10, "type": "workspace", "num": 1, "name": "1",
            "rect": r(0, 30, 1440, 870),
            "nodes": tiled, "floating_nodes": floating,
        }));
        tree(vec![2], vec![output(2, "eDP-1", vec![10], vec![ws])])
    }

    fn ids(s: &Scene) -> Vec<&str> {
        s.windows.iter().filter_map(|w| w.id.as_deref()).collect()
    }

    #[test]
    fn a_split_shows_every_view_relative_to_the_workspace() {
        let t = ws(
            vec![
                view(20, "a", "foot", r(0, 30, 720, 870)),
                view(21, "b", "firefox", r(720, 30, 720, 870)),
            ],
            vec![],
        );
        let s = scene(&t, "1").unwrap();
        assert_eq!((s.width, s.height), (1440, 870));
        assert_eq!(ids(&s), ["a", "b"]);
        assert_eq!(
            (s.windows[1].x, s.windows[1].y),
            (720, 0),
            "the bar above y = 30 is not in the picture"
        );
    }

    #[test]
    fn the_picture_is_the_content_and_not_the_gaps() {
        // 10 px outer gaps: the views start at (10, 40) and end 10 px short.
        let t = ws(
            vec![
                view(20, "a", "foot", r(10, 40, 705, 850)),
                view(21, "b", "foot", r(725, 40, 705, 850)),
            ],
            vec![],
        );
        let s = scene(&t, "1").unwrap();
        assert_eq!((s.width, s.height), (1420, 850));
        assert_eq!((s.windows[0].x, s.windows[0].y), (0, 0));
        assert_eq!((s.windows[1].x, s.windows[1].y), (715, 0));
    }

    #[test]
    fn a_float_past_the_workspace_edge_is_still_all_in_the_picture() {
        let t = ws(
            vec![view(20, "tiled", "foot", r(0, 30, 1440, 870))],
            vec![view(40, "float", "mpv", r(1200, 700, 400, 300))],
        );
        let s = scene(&t, "1").unwrap();
        assert_eq!((s.width, s.height), (1600, 970));
    }

    #[test]
    fn a_tabbed_container_shows_only_its_focused_child() {
        let t = ws(
            vec![container(
                30,
                "tabbed",
                vec![32, 31],
                vec![
                    view(31, "hidden", "foot", r(0, 30, 1440, 870)),
                    view(32, "shown", "foot", r(0, 30, 1440, 870)),
                ],
            )],
            vec![],
        );
        assert_eq!(ids(&scene(&t, "1").unwrap()), ["shown"]);
    }

    #[test]
    fn a_stacked_container_with_no_focus_history_shows_its_first_child() {
        let t = ws(
            vec![container(
                30,
                "stacked",
                vec![],
                vec![
                    view(31, "first", "foot", r(0, 30, 1440, 870)),
                    view(32, "second", "foot", r(0, 30, 1440, 870)),
                ],
            )],
            vec![],
        );
        assert_eq!(ids(&scene(&t, "1").unwrap()), ["first"]);
    }

    #[test]
    fn floating_views_go_on_top_of_tiled_ones() {
        let t = ws(
            vec![view(20, "tiled", "foot", r(0, 30, 1440, 870))],
            vec![view(40, "float", "pavucontrol", r(400, 200, 600, 400))],
        );
        let s = scene(&t, "1").unwrap();
        assert_eq!(ids(&s), ["tiled", "float"], "last is drawn on top");
        assert_eq!((s.windows[1].x, s.windows[1].y), (400, 170));
        assert_eq!((s.width, s.height), (1440, 870), "the float is inside");
    }

    #[test]
    fn a_fullscreen_view_is_the_whole_picture() {
        let mut full = view(21, "full", "mpv", r(0, 0, 1440, 900));
        full["fullscreen_mode"] = json!(1);
        let t = ws(
            vec![view(20, "under", "foot", r(0, 30, 720, 870)), full],
            vec![],
        );
        let s = scene(&t, "1").unwrap();
        assert_eq!(ids(&s), ["full"]);
        assert_eq!(
            (
                s.windows[0].x,
                s.windows[0].y,
                s.windows[0].w,
                s.windows[0].h
            ),
            (0, 0, 1440, 900),
            "its own rect, over the bar's area too, not squeezed"
        );
        assert_eq!((s.width, s.height), (1440, 900));
    }

    #[test]
    fn the_content_rect_leaves_out_the_title_bar() {
        let mut v = view(20, "a", "foot", r(0, 30, 1440, 870));
        v["window_rect"] = r(2, 24, 1436, 844);
        let t = ws(vec![v], vec![]);
        let w = &scene(&t, "1").unwrap().windows[0];
        assert_eq!(
            (w.x, w.y, w.w, w.h),
            (0, 0, 1436, 844),
            "the picture starts at the content"
        );
    }

    #[test]
    fn an_empty_workspace_is_a_scene_with_no_windows() {
        let s = scene(&ws(vec![], vec![]), "1").unwrap();
        assert!(s.windows.is_empty());
        assert_eq!((s.width, s.height), (1440, 870), "the workspace itself");
    }

    #[test]
    fn a_missing_workspace_is_none() {
        assert!(scene(&ws(vec![], vec![]), "7").is_none());
    }

    /// Output eDP-1 at layout x 1440, showing workspace "1": a tiled window
    /// on the left half, a float over the middle.
    fn two_outputs() -> Node {
        let ws = node(json!({
            "id": 10, "type": "workspace", "num": 1, "name": "1",
            "rect": r(1440, 30, 1440, 870),
            "nodes": [view(20, "left", "foot", r(1440, 30, 720, 870))],
            "floating_nodes": [view(40, "float", "mpv", r(1840, 230, 400, 300))],
        }));
        let mut out = output(2, "eDP-1", vec![10], vec![ws]);
        out["rect"] = r(1440, 0, 1440, 900);
        tree(vec![2], vec![out])
    }

    /// By the focus lists alone: no window here says `focused`, as when the
    /// launcher has the keyboard.
    #[test]
    fn the_window_in_front_is_the_head_of_the_focus_lists() {
        let with_focus = |focus: Vec<i64>| {
            let ws = node(json!({
                "id": 10, "type": "workspace", "num": 1, "name": "1", "focus": focus,
                "nodes": [view(20, "left", "foot", r(0, 0, 720, 870))],
                "floating_nodes": [view(40, "float", "mpv", r(400, 200, 400, 300))],
            }));
            tree(vec![2], vec![output(2, "eDP-1", vec![10], vec![ws])])
        };
        assert_eq!(front_window(&with_focus(vec![20, 40])), Some(20));
        assert_eq!(front_window(&with_focus(vec![40, 20])), Some(40));
        // An empty workspace on the screen in use, whatever is elsewhere.
        assert_eq!(front_window(&with_focus(vec![])), None);
    }

    #[test]
    fn a_region_is_a_piece_of_the_window_under_its_middle() {
        // 100..300 x 100..300 on eDP-1 is layout 1540..1740, inside "left".
        let region = window_at(&two_outputs(), "eDP-1", (100.0, 100.0, 200.0, 200.0)).unwrap();
        assert_eq!(region.window.id.as_deref(), Some("left"));
        assert_eq!(region.workspace, "1");
        let (x, y, w, h) = region.frac;
        assert!((x - 100.0 / 720.0).abs() < 1e-9 && (w - 200.0 / 720.0).abs() < 1e-9);
        assert!((y - 70.0 / 870.0).abs() < 1e-9 && (h - 200.0 / 870.0).abs() < 1e-9);
    }

    #[test]
    fn a_float_on_top_wins_over_the_window_under_it() {
        // Middle at layout (2000, 330): inside "left" (1440..2160) and inside
        // the float above it (1840..2240), which is drawn on top.
        let region = window_at(&two_outputs(), "eDP-1", (500.0, 280.0, 120.0, 100.0)).unwrap();
        assert_eq!(region.window.id.as_deref(), Some("float"));
    }

    #[test]
    fn a_drag_past_the_window_edge_is_clamped_to_it() {
        // Layout 2040..2340, middle 2190: past "left", inside the float,
        // whose right edge (2240) cuts the drag short.
        let region = window_at(&two_outputs(), "eDP-1", (600.0, 400.0, 300.0, 100.0)).unwrap();
        assert_eq!(region.window.id.as_deref(), Some("float"));
        let (x, _, w, _) = region.frac;
        assert!((x + w - 1.0).abs() < 1e-9, "ends at the float's edge");
    }

    #[test]
    fn nothing_under_the_region_is_none() {
        // Right half of the output has no window.
        assert!(window_at(&two_outputs(), "eDP-1", (1200.0, 700.0, 50.0, 50.0)).is_none());
        assert!(window_at(&two_outputs(), "DP-3", (0.0, 0.0, 50.0, 50.0)).is_none());
    }

    #[test]
    fn every_window_is_listed_with_its_workspace() {
        let all = all_windows(&two_outputs());
        let ids: Vec<(&str, &str)> = all
            .iter()
            .map(|(w, ws, _)| (w.id.as_deref().unwrap_or(""), ws.as_str()))
            .collect();
        assert_eq!(ids, [("left", "1"), ("float", "1")]);
    }

    #[test]
    fn window_targets_convert_global_layout_rects_to_output_local_coords() {
        let t = two_outputs();
        let targets = window_targets(&t);
        assert_eq!(targets.len(), 2);
        // Output eDP-1 sits at layout x = 1440, y = 0, size 1440x900.
        assert_eq!(targets[0].output, "eDP-1");
        assert_eq!(targets[0].output_size, (1440, 900));
        assert_eq!(targets[0].local_rect, (0, 30, 720, 870));
        assert_eq!(targets[1].local_rect, (400, 230, 400, 300));
        assert_eq!(workspaces_in_order(&t), vec!["1"]);
    }

    #[test]
    fn a_window_is_found_by_its_identifier() {
        let (win, ws) = find_window(&two_outputs(), "float").unwrap();
        assert_eq!((win.con_id, ws.as_str()), (40, "1"));
        assert!(find_window(&two_outputs(), "gone").is_none());
    }

    #[test]
    fn fit_never_crops() {
        // Near the box's aspect, where filling it was once allowed: a
        // 1280x800 panel minus a 30 px bar. Whole, with thin bands.
        let (s, dx, dy) = fit(1280, 770, 240, 150);
        assert!((s - 240.0 / 1280.0).abs() < 1e-9, "width-bound");
        assert!(dx.abs() < 1e-9);
        assert!(dy > 0.0 && dy < 4.0, "bands of {dy} px");
        for (w, h) in [(1280, 770), (1440, 900), (1200, 1920), (3440, 1440), (7, 3)] {
            let (s, dx, dy) = fit(w, h, 240, 150);
            assert!(dx >= 0.0 && dy >= 0.0, "{w}x{h} starts outside the box");
            assert!(f64::from(w) * s <= 240.0 + 1e-9 && f64::from(h) * s <= 150.0 + 1e-9);
        }
    }

    #[test]
    fn a_portrait_workspace_is_letterboxed_and_centered() {
        let (s, dx, dy) = fit(1200, 1920, 240, 150);
        assert!((s - 150.0 / 1920.0).abs() < 1e-9);
        assert!(dx > 0.0, "bands at the sides");
        assert!(dy.abs() < 1e-9);
    }

    #[test]
    fn an_ultrawide_workspace_is_letterboxed() {
        let (_, dx, dy) = fit(3440, 1440, 240, 150);
        assert!(dx.abs() < 1e-9);
        assert!(dy > 0.0, "bands at top and bottom");
    }

    #[test]
    fn fit_of_an_empty_scene_draws_nothing() {
        assert_eq!(fit(0, 0, 320, 200), (0.0, 0.0, 0.0));
    }
}
