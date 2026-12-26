//! Tell sway where a picture of what is about to appear is on screen, so
//! the window grows out of it (the compositor's `handoff` command).
//!
//! The command takes layout coordinates, and a widget only knows where it
//! is inside its surface. Layer shell does not tell a client where the
//! compositor put its surface either, so [`Placement::origin`] works it out the
//! way wlroots places one: inside the output, or inside the output's usable
//! area when the surface does not claim an exclusive zone of its own, then
//! by its anchors and margins.
//!
//! A sway without the patch answers the command with an error, and nothing
//! else happens: the transition is sway's ordinary one. That is why the
//! hand-off never shares a `;` list with the command it precedes: sway stops
//! a list at its first unknown command.

use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, LayerShell};

/// A rectangle in layout coordinates.
pub type Rect = (f64, f64, f64, f64);

/// What placing a layer surface needs from its window, read on the GTK
/// thread; the sway half of the answer ([`usable_area`]) is a round trip and
/// is asked on a worker.
struct Placement {
    /// The output's geometry.
    monitor: Rect,
    /// The output to ask sway about, when the surface claims no exclusive
    /// zone of its own and so sits inside what the others (the bar) leave.
    connector: Option<String>,
    size: (f64, f64),
    /// Anchored, and the margin, per edge: left, right, top, bottom.
    edges: [(bool, f64); 4],
}

impl Placement {
    /// `None` when that cannot be known (not a layer surface, not on an
    /// output yet).
    fn of(window: &gtk4::Window) -> Option<Self> {
        if !window.is_layer_window() {
            return None;
        }
        let surface = window.surface()?;
        let monitor = surface.display().monitor_at_surface(&surface)?;
        let geo = monitor.geometry();
        let edge = |e: Edge| (window.is_anchor(e), f64::from(window.margin(e)));
        Some(Placement {
            monitor: (
                f64::from(geo.x()),
                f64::from(geo.y()),
                f64::from(geo.width()),
                f64::from(geo.height()),
            ),
            connector: (window.exclusive_zone() == 0)
                .then(|| monitor.connector())
                .flatten()
                .map(|c| c.to_string()),
            size: (f64::from(window.width()), f64::from(window.height())),
            edges: [
                edge(Edge::Left),
                edge(Edge::Right),
                edge(Edge::Top),
                edge(Edge::Bottom),
            ],
        })
    }

    /// Where the surface sits in the output layout, the way wlroots places
    /// one: inside the output, or inside `usable` (the output's usable area)
    /// when the surface has no exclusive zone, then by its anchors and
    /// margins.
    fn origin(&self, usable: Option<Rect>) -> (f64, f64) {
        let bounds = usable.unwrap_or(self.monitor);
        let axis = |start: f64, len: f64, size: f64, (a, ma): (bool, f64), (b, mb): (bool, f64)| {
            match (a, b) {
                (true, false) => start + ma,
                (false, true) => start + len - size - mb,
                // Both or neither: centred in what is left between the margins.
                _ => start + ma + (len - ma - mb - size) / 2.0,
            }
        };
        let [left, right, top, bottom] = self.edges;
        (
            axis(bounds.0, bounds.2, self.size.0, left, right),
            axis(bounds.1, bounds.3, self.size.1, top, bottom),
        )
    }
}

/// The output's usable area: the rect sway gives the workspace shown there.
/// Blocking; runs on a worker.
fn usable_area(connector: &str) -> Option<Rect> {
    let workspaces = posture_base_core::sway::ipc::connect()
        .ok()?
        .get_workspaces()
        .ok()?;
    let ws = workspaces
        .iter()
        .find(|ws| ws.output == connector && ws.visible)?;
    Some((
        f64::from(ws.rect.x),
        f64::from(ws.rect.y),
        f64::from(ws.rect.width),
        f64::from(ws.rect.height),
    ))
}

/// `widget`'s box relative to its window, and the window's placement: the
/// GTK half of the widget's box in layout coordinates.
fn widget_box(widget: &impl IsA<gtk4::Widget>) -> Option<(Placement, Rect)> {
    let window = widget.root()?.downcast::<gtk4::Window>().ok()?;
    let placement = Placement::of(&window)?;
    let a = widget.compute_point(&window, &gtk4::graphene::Point::new(0.0, 0.0))?;
    let b = widget.compute_point(
        &window,
        &gtk4::graphene::Point::new(widget.width() as f32, widget.height() as f32),
    )?;
    let (w, h) = (f64::from(b.x() - a.x()), f64::from(b.y() - a.y()));
    (w >= 1.0 && h >= 1.0).then(|| (placement, (f64::from(a.x()), f64::from(a.y()), w, h)))
}

fn fmt(r: Rect) -> String {
    format!(
        "{} {} {} {}",
        r.0.round(),
        r.1.round(),
        r.2.round().max(1.0),
        r.3.round().max(1.0)
    )
}

/// The next new window opens out of `widget`.
///
/// The widget is measured here, on the GTK thread; the usable-area query and
/// the command go to a worker, one after the other, as they went before.
pub fn open_from(widget: &impl IsA<gtk4::Widget>) {
    let Some((placement, (x, y, w, h))) = widget_box(widget) else {
        return;
    };
    posture_base_core::spawn::spawn_work(
        move || {
            // One that lists its features and not this one does not have it.
            if posture_base_core::sway::features::known_or_ask()
                .is_some_and(|f| f.denies("handoff"))
            {
                return Ok(());
            }
            let usable = placement.connector.as_deref().and_then(usable_area);
            let (ox, oy) = placement.origin(usable);
            posture_base_core::sway::ipc::run_command_blocking(&format!(
                "handoff open {}",
                fmt((ox + x, oy + y, w, h))
            ))
        },
        |result| {
            if let Err(msg) = result {
                log::warn!("{msg}");
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 200x100 surface on a 1920x1080 output at x 1920, anchored by
    /// `edges` (left, right, top, bottom) with 10 px margins on each.
    fn placed(edges: [bool; 4]) -> Placement {
        Placement {
            monitor: (1920.0, 0.0, 1920.0, 1080.0),
            connector: None,
            size: (200.0, 100.0),
            edges: edges.map(|on| (on, 10.0)),
        }
    }

    #[test]
    fn an_anchored_edge_puts_the_surface_at_its_margin() {
        // Top left.
        assert_eq!(
            placed([true, false, true, false]).origin(None),
            (1930.0, 10.0)
        );
        // Bottom right: the far edge, less the size and the margin.
        assert_eq!(
            placed([false, true, false, true]).origin(None),
            (1920.0 + 1920.0 - 200.0 - 10.0, 1080.0 - 100.0 - 10.0)
        );
    }

    #[test]
    fn both_edges_or_neither_centre_the_surface() {
        let centre = (
            1920.0 + 10.0 + (1920.0 - 20.0 - 200.0) / 2.0,
            10.0 + (1080.0 - 20.0 - 100.0) / 2.0,
        );
        assert_eq!(placed([false; 4]).origin(None), centre);
        assert_eq!(placed([true; 4]).origin(None), centre);
    }

    #[test]
    fn the_usable_area_replaces_the_output_when_given() {
        // A 30 px bar along the top of the output.
        let usable = (1920.0, 30.0, 1920.0, 1050.0);
        assert_eq!(
            placed([true, false, true, false]).origin(Some(usable)),
            (1930.0, 40.0)
        );
    }
}
