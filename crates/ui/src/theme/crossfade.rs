//! The theme fade as a picture: every window cross-fades from the frame it
//! last drew to the frame the new stylesheet draws.
//!
//! The token fade (`fade.rs`) moves the colours themselves, so every frame
//! of it is a custom property on `:root` changing, and that restyles every
//! widget in the process: 3–6 ms with the bar alone, 25–60 ms with the Helm
//! open on every page (the Helm spec's §14 risk, measured by
//! `dev/frame-bench.sh --steps theme`). Here the stylesheet changes once,
//! at the start, and the frames after it restyle nothing: each window keeps
//! the render node it drew last ([`ThemeWindow`]), and while a fade runs it
//! draws a `GskCrossFadeNode` from that node to its live content, which GTK
//! snapshots once and then reuses from its node cache.
//!
//! The blend is the renderer's, premultiplied, so the translucent glass
//! panes fade as they would composited, and Cairo-drawn tokens (the Look
//! pane's scales) fade with the CSS beside them rather than jumping.
//!
//! Only a window built as a [`ThemeWindow`] can do it. Every layer surface
//! is one (`shell::layer`); a process with any other window on screen (the
//! polkit card, the screenshot annotator) keeps the token fade, so nothing
//! on screen ever jumps.

use std::cell::{Cell, RefCell};

use gtk4::{glib, gsk, prelude::*, subclass::prelude::*};

thread_local! {
    /// The running cross-fade: its driver and its eased progress.
    static RUN: RefCell<Option<crate::anim::Frames>> = const { RefCell::new(None) };
    static PROGRESS: Cell<f64> = const { Cell::new(1.0) };
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ThemeWindow {
        /// What this window put on screen last, while it is mapped.
        pub last: RefCell<Option<gsk::RenderNode>>,
        /// The picture a running fade starts from.
        pub from: RefCell<Option<gsk::RenderNode>>,
        /// The picture a running fade goes to, once it holds still.
        pub to: RefCell<Option<super::Target>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ThemeWindow {
        const NAME: &'static str = "SwayppletThemeWindow";
        type Type = super::ThemeWindow;
        type ParentType = gtk4::Window;
    }

    impl ObjectImpl for ThemeWindow {}

    impl WidgetImpl for ThemeWindow {
        fn unmap(&self) {
            // Hidden, its last frame is stale and only holds memory; shown
            // again mid-fade, it shows the new look straight away.
            self.last.take();
            self.from.take();
            self.to.take();
            self.parent_unmap();
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let inner = gtk4::Snapshot::new();
            self.parent_snapshot(&inner);
            let Some(now) = inner.to_node() else {
                self.last.take();
                return;
            };
            let p = PROGRESS.with(Cell::get);
            let node = match self.from.borrow().as_ref() {
                Some(from) if p < 1.0 => {
                    let to = super::target(&self.obj(), &self.to, &now);
                    gsk::CrossFadeNode::new(from, &to, p as f32).upcast()
                }
                _ => now,
            };
            snapshot.append_node(&node);
            *self.last.borrow_mut() = Some(node);
        }
    }

    impl WindowImpl for ThemeWindow {}
}

glib::wrapper! {
    /// A window that can cross-fade the theme (module docs).
    pub struct ThemeWindow(ObjectSubclass<imp::ThemeWindow>)
        @extends gtk4::Window, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget,
            gtk4::Native, gtk4::Root, gtk4::ShortcutManager;
}

impl ThemeWindow {
    pub fn new(app: &gtk4::Application) -> Self {
        glib::Object::builder().property("application", app).build()
    }
}

fn mapped() -> Vec<gtk4::Window> {
    gtk4::Window::list_toplevels()
        .into_iter()
        .filter(|w| w.is_mapped())
        .filter_map(|w| w.downcast::<gtk4::Window>().ok())
        .collect()
}

fn theme_windows() -> impl Iterator<Item = ThemeWindow> {
    gtk4::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<ThemeWindow>().ok())
}

/// End a running cross-fade where it is: every window shows its live
/// content. Idempotent.
pub(super) fn finish() {
    let Some(run) = RUN.with(|r| r.borrow_mut().take()) else {
        return;
    };
    run.cancel();
    finish_windows();
}

/// Start a cross-fade over `ms` from what every window shows now, when the
/// windows on screen can all do one. Call it *before* the new stylesheet
/// is loaded. Answers whether it started; when it did not, nothing changed.
pub(super) fn start(ms: f64) -> bool {
    let on_screen = mapped();
    if on_screen.is_empty() || on_screen.iter().any(|w| !w.is::<ThemeWindow>()) {
        return false;
    }
    let windows: Vec<ThemeWindow> = on_screen
        .into_iter()
        .filter_map(|w| w.downcast::<ThemeWindow>().ok())
        .collect();
    // A window that has not drawn yet has nothing to fade from.
    if windows.iter().any(|w| w.imp().last.borrow().is_none()) {
        return false;
    }
    // On top of a running fade, `last` is the blend on screen, so the new
    // one starts where the screen is.
    finish();
    let weak: Vec<_> = windows.iter().map(|w| w.downgrade()).collect();
    let redraw = move || {
        for w in weak.iter().filter_map(glib::WeakRef::upgrade) {
            w.queue_draw();
        }
    };
    let tick = redraw.clone();
    let Some(driver) = crate::anim::Frames::start(
        ms,
        move |t| {
            PROGRESS.with(|p| p.set(crate::anim::standard(t)));
            tick();
        },
        || {
            RUN.with(|r| r.borrow_mut().take());
            finish_windows();
        },
    ) else {
        return false;
    };
    for w in &windows {
        let last = w.imp().last.borrow().clone();
        *w.imp().from.borrow_mut() = last.map(|n| flatten(w, &n).unwrap_or(n));
        w.imp().to.take();
    }
    PROGRESS.with(|p| p.set(0.0));
    RUN.with(|r| *r.borrow_mut() = Some(driver));
    redraw();
    true
}

/// The live content a fade goes to, by the nodes it is made of, and that
/// content drawn once into a texture after it has held still for a frame.
///
/// Without it every frame of the fade renders the whole live tree into an
/// offscreen to blend it (7–10 ms with the Helm's resting card). Render
/// nodes never change, and GTK hands an unchanged widget's node back as the
/// same object, so a window whose top nodes are the same objects as last
/// frame draws the same picture: it is drawn once and blended from then on.
/// Anything that moves (a CSS transition, a clock, the pointer) makes new
/// nodes, and that frame draws live again.
pub struct Target {
    parts: Vec<gsk::RenderNode>,
    scale: i32,
    flat: Option<gsk::RenderNode>,
}

/// The nodes a picture is made of: a container's children, or itself.
fn parts(node: &gsk::RenderNode) -> Vec<gsk::RenderNode> {
    match node.downcast_ref::<gsk::ContainerNode>() {
        Some(c) => (0..c.n_children()).map(|i| c.child(i)).collect(),
        None => vec![node.clone()],
    }
}

fn same(a: &[gsk::RenderNode], b: &[gsk::RenderNode]) -> bool {
    use glib::translate::ToGlibPtr;
    let ptr = |n: &gsk::RenderNode| -> *mut gsk::ffi::GskRenderNode { n.to_glib_none().0 };
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| ptr(x) == ptr(y))
}

fn target(
    window: &ThemeWindow,
    cache: &RefCell<Option<Target>>,
    now: &gsk::RenderNode,
) -> gsk::RenderNode {
    let parts = parts(now);
    let scale = window.surface().map_or(1, |s| s.scale_factor());
    let mut cache = cache.borrow_mut();
    match cache.as_mut() {
        Some(t) if t.scale == scale && same(&t.parts, &parts) => {
            if t.flat.is_none() {
                t.flat = Some(flatten(window, now).unwrap_or_else(|| now.clone()));
            }
            t.flat.clone().unwrap_or_else(|| now.clone())
        }
        _ => {
            *cache = Some(Target {
                parts,
                scale,
                flat: None,
            });
            now.clone()
        }
    }
}

/// `node` drawn once into a texture of this window's renderer, so the
/// frames of the fade blend a picture rather than draw the old tree again.
fn flatten(window: &ThemeWindow, node: &gsk::RenderNode) -> Option<gsk::RenderNode> {
    let renderer = window.renderer()?;
    let s = window.surface()?.scale() as f32;
    let b = node.bounds();
    if b.width() <= 0.0 || b.height() <= 0.0 {
        return None;
    }
    let scaled = gsk::TransformNode::new(node, Some(&gsk::Transform::new().scale(s, s)));
    let viewport = gtk4::graphene::Rect::new(b.x() * s, b.y() * s, b.width() * s, b.height() * s);
    let texture = renderer.render_texture(scaled, Some(&viewport));
    Some(gsk::TextureNode::new(&texture, &b).upcast())
}

fn finish_windows() {
    PROGRESS.with(|p| p.set(1.0));
    for w in theme_windows() {
        w.imp().to.take();
        if w.imp().from.take().is_some() {
            w.queue_draw();
        }
    }
}
