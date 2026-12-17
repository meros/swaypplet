//! `SpatialStage`: full-surface spatial container that places and spring-morphs
//! independent glass slabs and non-glass overlays via `WidgetImpl::size_allocate`
//! and `GskTransform`, syncing compositor glass outlines through
//! [`crate::effect_shape::moved`].
//!
//! Built as a direct `gtk4::Widget` subclass (never `GtkLayoutManager`),
//! matching [`crate::anim::SlideBin`]: translating or scaling a child updates
//! only its allocation transform, keeping child re-layout out of the frame
//! budget and keeping GTK's `pick()` hit-testing and `compute_bounds()` exact.

use std::cell::{Cell, RefCell};

use gtk4::{glib, graphene, prelude::*, subclass::prelude::*};

use crate::anim::{self, Spring};

/// Unit-scale spring settling tolerances (fine enough for smooth `0.88 -> 1.0`
/// transforms without dragging out tail ticks).
const SCALE_POS_EPS: f64 = 0.0005;
const SCALE_VEL_EPS: f64 = 0.005;

/// Target geometry for one child inside a [`SpatialStage`], in stage-local
/// logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    /// Target width in logical pixels; `<= 0.0` uses the child's natural width.
    pub width: f64,
    /// Target height in logical pixels; `<= 0.0` uses the child's natural height.
    pub height: f64,
    /// Uniform render scale around the child's center (`1.0` at rest).
    pub scale: f64,
}

impl Pose {
    /// Unscaled pose at `(x, y)` sized `(width, height)`.
    pub const fn rect(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
            scale: 1.0,
        }
    }

    /// Return this pose with centered uniform `scale`.
    pub const fn with_scale(mut self, scale: f64) -> Self {
        self.scale = scale;
        self
    }

    /// Post-scale visual bounding box `(x, y, width, height)` in stage
    /// coordinates (scaled symmetrically around the pose's center).
    pub fn visual_rect(&self) -> (f64, f64, f64, f64) {
        let s = self.scale.max(0.0);
        let vw = self.width.max(0.0) * s;
        let vh = self.height.max(0.0) * s;
        let vx = self.x + (self.width.max(0.0) - vw) * 0.5;
        let vy = self.y + (self.height.max(0.0) - vh) * 0.5;
        (vx, vy, vw, vh)
    }

    /// Whether two poses' visual boxes strictly overlap (touching edges do not
    /// overlap, matching `effect_shape::Shape::overlaps`).
    pub fn overlaps(&self, other: &Pose) -> bool {
        let (ax, ay, aw, ah) = self.visual_rect();
        let (bx, by, bw, bh) = other.visual_rect();
        if aw <= 0.0 || ah <= 0.0 || bw <= 0.0 || bh <= 0.0 {
            return false;
        }
        ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
    }
}

/// Check that no two poses in `poses` overlap, returning the first colliding
/// index pair `(i, j)` if any do. Glass slabs on one surface must never
/// overlap or `effect_shape::build` drops the later slab.
pub fn check_non_overlapping(poses: &[Pose]) -> Result<(), (usize, usize)> {
    for i in 0..poses.len() {
        for j in (i + 1)..poses.len() {
            if poses[i].overlaps(&poses[j]) {
                return Err((i, j));
            }
        }
    }
    Ok(())
}

/// Whether any pair in `poses` overlaps.
pub fn has_overlap(poses: &[Pose]) -> bool {
    check_non_overlapping(poses).is_err()
}

/// Stage-local visual rectangle `(x, y, width, height)` in logical pixels.
type Rect = (f64, f64, f64, f64);

/// Timed pure-`GskTransform` flight from a child's current visual rect to an
/// arbitrary target screen rect (used by CinemaScope's 1:1 Spatial Zoom on
/// `Enter`). Keeps the child's allocated `(width, height)` fixed so zero child
/// re-layout runs during the exit flight.
#[derive(Clone, Copy, Debug)]
struct FlyAnim {
    from: Rect,
    to: Rect,
    elapsed_secs: f64,
    duration_secs: f64,
}

impl FlyAnim {
    fn visual_rect(&self) -> (f64, f64, f64, f64) {
        let t = if self.duration_secs <= 0.0 {
            1.0
        } else {
            (self.elapsed_secs / self.duration_secs).clamp(0.0, 1.0)
        };
        let e = anim::accelerate(t);
        let lerp = |a: f64, b: f64| a + (b - a) * e;
        (
            lerp(self.from.0, self.to.0),
            lerp(self.from.1, self.to.1),
            lerp(self.from.2, self.to.2).max(1.0),
            lerp(self.from.3, self.to.3).max(1.0),
        )
    }

    fn is_settled(&self) -> bool {
        self.duration_secs <= 0.0 || self.elapsed_secs >= self.duration_secs
    }

    fn step(&mut self, dt_secs: f64, motion_scale: f64) -> bool {
        if motion_scale <= 0.0 || self.duration_secs <= 0.0 {
            self.elapsed_secs = self.duration_secs;
            return true;
        }
        self.elapsed_secs = (self.elapsed_secs + dt_secs.max(0.0)).min(self.duration_secs);
        self.is_settled()
    }
}

struct Entry {
    widget: gtk4::Widget,
    x: Spring,
    y: Spring,
    width: Spring,
    height: Spring,
    scale: Spring,
    fly: Option<FlyAnim>,
}

impl Entry {
    fn new(widget: gtk4::Widget, pose: Pose) -> Self {
        Self {
            widget,
            x: Spring::morph(pose.x),
            y: Spring::morph(pose.y),
            width: Spring::morph(pose.width),
            height: Spring::morph(pose.height),
            scale: Spring::morph(pose.scale).with_epsilon(SCALE_POS_EPS, SCALE_VEL_EPS),
            fly: None,
        }
    }

    fn current(&self) -> Pose {
        Pose {
            x: self.x.value(),
            y: self.y.value(),
            width: self.width.value(),
            height: self.height.value(),
            scale: self.scale.value(),
        }
    }

    fn target(&self) -> Pose {
        Pose {
            x: self.x.target(),
            y: self.y.target(),
            width: self.width.target(),
            height: self.height.target(),
            scale: self.scale.target(),
        }
    }

    fn snap(&mut self, pose: Pose) {
        self.fly = None;
        self.x.snap(pose.x);
        self.y.snap(pose.y);
        self.width.snap(pose.width);
        self.height.snap(pose.height);
        self.scale.snap(pose.scale);
    }

    fn set_target(&mut self, pose: Pose, stiffness: f64, damping: f64) {
        self.fly = None;
        for s in [
            &mut self.x,
            &mut self.y,
            &mut self.width,
            &mut self.height,
            &mut self.scale,
        ] {
            s.set_params(stiffness, damping);
        }
        self.x.set_target(pose.x);
        self.y.set_target(pose.y);
        self.width.set_target(pose.width);
        self.height.set_target(pose.height);
        self.scale.set_target(pose.scale);
    }

    fn start_fly(&mut self, to: (f64, f64, f64, f64), duration_secs: f64) {
        let cur = self.current();
        let from = self
            .fly
            .map_or_else(|| cur.visual_rect(), |f| f.visual_rect());
        // Freeze springs at their current values so base allocation stays
        // constant during the pure-GskTransform flight.
        self.x.snap(cur.x);
        self.y.snap(cur.y);
        self.width.snap(cur.width);
        self.height.snap(cur.height);
        self.scale.snap(cur.scale);
        let duration_secs = duration_secs.max(0.0);
        let elapsed_secs = if duration_secs <= 0.0 {
            duration_secs
        } else {
            0.0
        };
        self.fly = Some(FlyAnim {
            from,
            to: (to.0, to.1, to.2.max(1.0), to.3.max(1.0)),
            elapsed_secs,
            duration_secs,
        });
    }

    fn is_settled(&self) -> bool {
        if let Some(fly) = &self.fly {
            return fly.is_settled();
        }
        self.x.is_settled()
            && self.y.is_settled()
            && self.width.is_settled()
            && self.height.is_settled()
            && self.scale.is_settled()
    }

    fn step(&mut self, dt_secs: f64, motion_scale: f64) -> bool {
        if let Some(fly) = &mut self.fly {
            return fly.step(dt_secs, motion_scale);
        }
        let sx = self.x.step_with_scale(dt_secs, motion_scale);
        let sy = self.y.step_with_scale(dt_secs, motion_scale);
        let sw = self.width.step_with_scale(dt_secs, motion_scale);
        let sh = self.height.step_with_scale(dt_secs, motion_scale);
        let ss = self.scale.step_with_scale(dt_secs, motion_scale);
        sx && sy && sw && sh && ss
    }
}

type ResizeHook = Box<dyn Fn(i32, i32)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SpatialStage {
        pub(super) entries: RefCell<Vec<Entry>>,
        pub(super) tick: RefCell<Option<gtk4::TickCallbackId>>,
        pub(super) last_tick_us: Cell<Option<i64>>,
        pub(super) last_size: Cell<(i32, i32)>,
        pub(super) on_resize: RefCell<Option<ResizeHook>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpatialStage {
        const NAME: &'static str = "SwayppletSpatialStage";
        type Type = super::SpatialStage;
        type ParentType = gtk4::Widget;
        // No GtkLayoutManager: GTK delegates allocation to a layout manager
        // *instead of* `WidgetImpl::size_allocate`. Overriding `size_allocate`
        // directly lets us apply `GskTransform` translate + scale per child
        // without re-laying-out stationary children, keeping `pick()` and
        // `compute_bounds()` exact.
    }

    impl ObjectImpl for SpatialStage {
        fn dispose(&self) {
            if let Some(id) = self.tick.take() {
                id.remove();
            }
            self.last_tick_us.set(None);
            self.on_resize.borrow_mut().take();
            self.entries.borrow_mut().clear();
            crate::ui::clear_children(&*self.obj());
        }
    }

    impl WidgetImpl for SpatialStage {
        fn measure(&self, _orientation: gtk4::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            // A spatial stage fills the surface it sits in; children are
            // placed at explicit coordinates and never push the window open.
            (0, 0, -1, -1)
        }

        fn map(&self) {
            self.parent_map();
            if self.entries.borrow().iter().any(|e| !e.is_settled()) {
                self.obj().ensure_tick();
            }
        }

        fn unmap(&self) {
            if let Some(id) = self.tick.take() {
                id.remove();
            }
            self.last_tick_us.set(None);
            self.parent_unmap();
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            if self.last_size.replace((width, height)) != (width, height) {
                // Take and put back around the call so the resize hook can
                // freely call `set_pose` / `animate_to` (updating poses before
                // children allocate on this very frame) without borrowing
                // `on_resize` across re-entry.
                let hook = self.on_resize.borrow_mut().take();
                if let Some(f) = hook {
                    f(width, height);
                    let mut slot = self.on_resize.borrow_mut();
                    if slot.is_none() {
                        *slot = Some(f);
                    }
                }
            }

            let snapshot: Vec<(gtk4::Widget, Pose, Option<Rect>)> = self
                .entries
                .borrow()
                .iter()
                .map(|e| {
                    (
                        e.widget.clone(),
                        e.current(),
                        e.fly.map(|f| f.visual_rect()),
                    )
                })
                .collect();

            for (child, pose, fly_rect) in snapshot {
                if !child.should_layout() {
                    continue;
                }
                let (min_w, nat_w, _, _) = child.measure(gtk4::Orientation::Horizontal, -1);
                let target_w = if pose.width > 0.0 {
                    pose.width.round() as i32
                } else {
                    nat_w
                };
                let alloc_w = target_w.max(min_w);

                let (min_h, nat_h, _, _) = child.measure(gtk4::Orientation::Vertical, alloc_w);
                let target_h = if pose.height > 0.0 {
                    pose.height.round() as i32
                } else {
                    nat_h
                };
                let alloc_h = target_h.max(min_h);

                let transform = if let Some((vx, vy, vw, vh)) = fly_rect {
                    let sx = (vw / f64::from(alloc_w.max(1))).max(0.001) as f32;
                    let sy = (vh / f64::from(alloc_h.max(1))).max(0.001) as f32;
                    gtk4::gsk::Transform::new()
                        .translate(&graphene::Point::new(vx as f32, vy as f32))
                        .scale(sx, sy)
                } else {
                    let mut t = gtk4::gsk::Transform::new().translate(&graphene::Point::new(
                        pose.x.round() as f32,
                        pose.y.round() as f32,
                    ));
                    if (pose.scale - 1.0).abs() > 1e-4 {
                        // Avoid a singular 0-scale matrix so GTK's inverse pick
                        // transform stays well-defined.
                        let s = pose.scale.max(0.001) as f32;
                        let cx = alloc_w as f32 * 0.5;
                        let cy = alloc_h as f32 * 0.5;
                        t = t
                            .translate(&graphene::Point::new(cx, cy))
                            .scale(s, s)
                            .translate(&graphene::Point::new(-cx, -cy));
                    }
                    t
                };
                child.allocate(alloc_w, alloc_h, -1, Some(transform));
            }
        }
    }
}

glib::wrapper! {
    /// Custom GTK4 container that lays out multiple children at animated
    /// [`Pose`]s via `WidgetImpl::size_allocate` and `GskTransform`, notifying
    /// [`crate::effect_shape::moved`] on every tick.
    pub struct SpatialStage(ObjectSubclass<imp::SpatialStage>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl SpatialStage {
    pub fn new() -> Self {
        let stage: Self = glib::Object::new();
        stage.set_hexpand(true);
        stage.set_vexpand(true);
        stage
    }

    /// Add `child` to the stage, snapped immediately to `pose`. Children draw
    /// and hit-test in insertion order (last added is on top, e.g. a
    /// [`crate::ui::Reticle`]).
    pub fn add(&self, child: &impl IsA<gtk4::Widget>, pose: Pose) {
        let w = child.upcast_ref();
        w.set_parent(self);
        self.imp()
            .entries
            .borrow_mut()
            .push(Entry::new(w.clone(), pose));
        self.queue_allocate();
        crate::effect_shape::moved(self);
    }

    /// Remove `child` from the stage and unparent it.
    pub fn remove(&self, child: &impl IsA<gtk4::Widget>) {
        let w = child.upcast_ref();
        self.imp().entries.borrow_mut().retain(|e| &e.widget != w);
        if w.parent().as_ref() == Some(self.upcast_ref()) {
            w.unparent();
        }
        self.queue_allocate();
        crate::effect_shape::moved(self);
    }

    /// Snap `child` immediately to `pose`, cancelling its velocity.
    pub fn set_pose(&self, child: &impl IsA<gtk4::Widget>, pose: Pose) {
        let w = child.upcast_ref();
        let mut entries = self.imp().entries.borrow_mut();
        if let Some(entry) = entries.iter_mut().find(|e| &e.widget == w) {
            entry.snap(pose);
        }
        drop(entries);
        self.queue_allocate();
        crate::effect_shape::moved(self);
    }

    /// Spring-animate `child` to `pose` with the default critically-damped
    /// morph spring (`Spring::MORPH_STIFFNESS`). Snaps in one frame when
    /// reduced motion is active (`anim::scale() <= 0.0`).
    pub fn animate_to(&self, child: &impl IsA<gtk4::Widget>, pose: Pose) {
        let k = Spring::MORPH_STIFFNESS;
        self.animate_to_with(child, pose, k, 2.0 * k.sqrt());
    }

    /// Spring-animate `child` to `pose` with explicit `(stiffness, damping)`
    /// constants (e.g. `Spring::RETICLE_STIFFNESS, Spring::RETICLE_DAMPING`).
    pub fn animate_to_with(
        &self,
        child: &impl IsA<gtk4::Widget>,
        pose: Pose,
        stiffness: f64,
        damping: f64,
    ) {
        if anim::scale() <= 0.0 {
            self.set_pose(child, pose);
            return;
        }
        let w = child.upcast_ref();
        let mut needs_tick = false;
        {
            let mut entries = self.imp().entries.borrow_mut();
            if let Some(entry) = entries.iter_mut().find(|e| &e.widget == w) {
                entry.set_target(pose, stiffness, damping);
                needs_tick = !entry.is_settled();
            }
        }
        if needs_tick {
            self.ensure_tick();
        } else {
            self.queue_allocate();
            crate::effect_shape::moved(self);
        }
    }

    /// Fly `child` from its current visual box to `target_rect` `(x, y, w, h)`
    /// via pure `GskTransform` translate + anisotropic scale over `motion`
    /// (`anim::ms(motion)`, eased with `anim::accelerate`), keeping its base
    /// allocation constant so zero child re-layout runs during the flight.
    ///
    /// Snaps in one frame when reduced motion is active (`anim::scale() <= 0.0`).
    /// Calling [`Self::set_pose`] or [`Self::animate_to`] later clears the
    /// flight cleanly.
    pub fn fly_to_rect(
        &self,
        child: &impl IsA<gtk4::Widget>,
        target_rect: (f64, f64, f64, f64),
        motion: swaypplet_tokens::motion::Motion,
    ) {
        let duration_secs = if anim::scale() <= 0.0 {
            0.0
        } else {
            anim::ms(motion) / 1000.0
        };
        let w = child.upcast_ref();
        let mut needs_tick = false;
        {
            let mut entries = self.imp().entries.borrow_mut();
            if let Some(entry) = entries.iter_mut().find(|e| &e.widget == w) {
                entry.start_fly(target_rect, duration_secs);
                needs_tick = !entry.is_settled();
            }
        }
        if needs_tick {
            self.ensure_tick();
        } else {
            self.queue_allocate();
            crate::effect_shape::moved(self);
        }
    }

    /// Current interpolated pose of `child`, if present on this stage.
    pub fn pose(&self, child: &impl IsA<gtk4::Widget>) -> Option<Pose> {
        let w = child.upcast_ref();
        self.imp()
            .entries
            .borrow()
            .iter()
            .find(|e| &e.widget == w)
            .map(Entry::current)
    }

    /// Target pose of `child`, if present on this stage.
    pub fn target_pose(&self, child: &impl IsA<gtk4::Widget>) -> Option<Pose> {
        let w = child.upcast_ref();
        self.imp()
            .entries
            .borrow()
            .iter()
            .find(|e| &e.widget == w)
            .map(Entry::target)
    }

    /// Current poses of all children in stacking order.
    pub fn poses(&self) -> Vec<Pose> {
        self.imp()
            .entries
            .borrow()
            .iter()
            .map(Entry::current)
            .collect()
    }

    /// Whether any child spring is still in flight.
    pub fn is_animating(&self) -> bool {
        self.imp().entries.borrow().iter().any(|e| !e.is_settled())
    }

    /// Register a callback invoked during `size_allocate` whenever the stage's
    /// allocated `(width, height)` changes (before children are allocated, so
    /// responsive poses land on the very first frame with no jump).
    pub fn connect_resize(&self, f: impl Fn(i32, i32) + 'static) {
        *self.imp().on_resize.borrow_mut() = Some(Box::new(f));
    }

    /// Advance all child springs by `dt_secs` at `motion_scale`, queueing
    /// allocation and notifying `effect_shape`. Hidden children snap straight
    /// to target so they never keep the tick callback alive. Returns `true`
    /// once every child has settled.
    pub fn advance(&self, dt_secs: f64, motion_scale: f64) -> bool {
        let mut all_settled = true;
        for entry in self.imp().entries.borrow_mut().iter_mut() {
            if !entry.widget.should_layout() {
                if !entry.is_settled() {
                    let target = entry.target();
                    entry.snap(target);
                }
                continue;
            }
            if !entry.step(dt_secs, motion_scale) {
                all_settled = false;
            }
        }
        self.queue_allocate();
        crate::effect_shape::moved(self);
        all_settled
    }

    fn ensure_tick(&self) {
        let imp = self.imp();
        if imp.tick.borrow().is_some() {
            return;
        }
        imp.last_tick_us.set(None);
        let id = self.add_tick_callback(|stage, clock| {
            let now = clock.frame_time();
            let dt = match stage.imp().last_tick_us.replace(Some(now)) {
                Some(prev) if now > prev => ((now - prev) as f64 / 1_000_000.0).min(0.1),
                _ => 1.0 / 60.0,
            };
            let settled = stage.advance(dt, anim::scale());
            if settled {
                stage.imp().tick.take();
                stage.imp().last_tick_us.set(None);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        imp.tick.replace(Some(id));
    }
}

impl Default for SpatialStage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn pose_overlap_and_visual_rect_handle_touching_and_scaled_slabs() {
        let a = Pose::rect(0.0, 0.0, 100.0, 50.0);
        let touching = Pose::rect(100.0, 0.0, 100.0, 50.0);
        let overlapping = Pose::rect(99.0, 0.0, 100.0, 50.0);
        assert!(!a.overlaps(&touching));
        assert!(a.overlaps(&overlapping));
        assert_eq!(check_non_overlapping(&[a, touching]), Ok(()));
        assert_eq!(
            check_non_overlapping(&[a, touching, overlapping]),
            Err((0, 2))
        );
        assert!(has_overlap(&[a, overlapping]));

        // Centered scale shrinks visual rect symmetrically: a 100x50 box at
        // (0,0) scaled 0.5 occupies (25, 12.5, 50, 25).
        let shrunk = a.with_scale(0.5);
        assert_eq!(shrunk.visual_rect(), (25.0, 12.5, 50.0, 25.0));
        // An unscaled box at x=80 overlaps `a`, but does not overlap `shrunk`
        // whose right visual edge is 75.
        let right = Pose::rect(80.0, 0.0, 40.0, 50.0);
        assert!(a.overlaps(&right));
        assert!(!shrunk.overlaps(&right));
    }

    #[test]
    fn spatial_stage_allocates_transforms_and_hits_multi_slab_layout() {
        crate::gtk_test::run("SpatialStage layout and picking", || {
            let stage = SpatialStage::new();
            let viewfinder = crate::ui::vbox(0);
            crate::ui::card::adopt(&viewfinder, crate::ui::Card::Floating);
            let left = crate::ui::vbox(0);
            crate::ui::card::adopt(&left, crate::ui::Card::Floating);
            let right = crate::ui::vbox(0);
            crate::ui::card::adopt(&right, crate::ui::Card::Floating);

            let p_vf = Pose::rect(300.0, 80.0, 600.0, 52.0);
            let p_left = Pose::rect(100.0, 152.0, 480.0, 320.0);
            let p_right = Pose::rect(600.0, 152.0, 500.0, 320.0).with_scale(0.5);
            assert_eq!(check_non_overlapping(&[p_vf, p_left, p_right]), Ok(()));

            stage.add(&viewfinder, p_vf);
            stage.add(&left, p_left);
            stage.add(&right, p_right);
            let _ = stage.measure(gtk4::Orientation::Horizontal, -1);
            let _ = stage.measure(gtk4::Orientation::Vertical, 1200);
            stage.allocate(1200, 800, -1, None);

            let b_vf = viewfinder
                .compute_bounds(&stage)
                .expect("viewfinder bounds");
            assert_eq!(
                (b_vf.x(), b_vf.y(), b_vf.width(), b_vf.height()),
                (300.0, 80.0, 600.0, 52.0)
            );
            let b_left = left.compute_bounds(&stage).expect("left bounds");
            assert_eq!(
                (b_left.x(), b_left.y(), b_left.width(), b_left.height()),
                (100.0, 152.0, 480.0, 320.0)
            );
            // Right slab is scaled 0.5 around its center (600+250, 152+160) ->
            // visual rect (725, 232, 250, 160).
            let b_right = right.compute_bounds(&stage).expect("right bounds");
            assert_eq!(
                (b_right.x(), b_right.y(), b_right.width(), b_right.height()),
                (725.0, 232.0, 250.0, 160.0)
            );

            // Hit-test via `compute_point`: inside scaled slab hits, outside misses.
            let hit_right = |x: f32, y: f32| {
                stage
                    .compute_point(&right, &graphene::Point::new(x, y))
                    .is_some_and(|p| {
                        (0.0..right.width() as f32).contains(&p.x())
                            && (0.0..right.height() as f32).contains(&p.y())
                    })
            };
            assert!(hit_right(850.0, 300.0));
            assert!(!hit_right(610.0, 160.0));

            // Spring morph advances deterministically and settles cleanly.
            let target = Pose::rect(300.0, 680.0, 600.0, 52.0);
            stage.animate_to(&viewfinder, target);
            assert_eq!(stage.target_pose(&viewfinder), Some(target));
            for _ in 0..120 {
                if stage.advance(1.0 / 60.0, 1.0) {
                    break;
                }
            }
            assert!(!stage.is_animating());
            assert_eq!(stage.pose(&viewfinder), Some(target));
            stage.allocate(1200, 800, -1, None);
            let b_after = viewfinder.compute_bounds(&stage).expect("moved bounds");
            assert_eq!(b_after.y(), 680.0);
        });
    }

    #[test]
    fn spatial_stage_resize_hook_updates_pose_before_first_child_allocation() {
        crate::gtk_test::run("SpatialStage resize hook", || {
            let stage = SpatialStage::new();
            let pill = crate::ui::vbox(0);
            stage.add(&pill, Pose::rect(0.0, 0.0, 480.0, 52.0));

            let calls = Rc::new(Cell::new(0usize));
            let stage_weak = stage.downgrade();
            let pill_weak = pill.downgrade();
            let calls_c = calls.clone();
            stage.connect_resize(move |w, h| {
                calls_c.set(calls_c.get() + 1);
                if let (Some(stage), Some(pill)) = (stage_weak.upgrade(), pill_weak.upgrade()) {
                    let x = (f64::from(w) - 480.0) * 0.5;
                    let y = f64::from(h) * 0.24;
                    stage.set_pose(&pill, Pose::rect(x, y, 480.0, 52.0));
                }
            });

            let _ = stage.measure(gtk4::Orientation::Horizontal, -1);
            let _ = stage.measure(gtk4::Orientation::Vertical, 1000);
            stage.allocate(1000, 1000, -1, None);
            assert_eq!(calls.get(), 1);
            let b = pill.compute_bounds(&stage).expect("bounds");
            assert_eq!((b.x(), b.y()), (260.0, 240.0));

            // Same size does not refire resize hook.
            let _ = stage.measure(gtk4::Orientation::Horizontal, -1);
            let _ = stage.measure(gtk4::Orientation::Vertical, 1000);
            stage.allocate(1000, 1000, -1, None);
            assert_eq!(calls.get(), 1);
        });
    }

    #[test]
    fn fly_to_rect_maps_child_bounds_to_target_rect_via_gsk_transform() {
        crate::gtk_test::run("SpatialStage fly_to_rect", || {
            let stage = SpatialStage::new();
            let card = crate::ui::vbox(0);
            crate::ui::card::adopt(&card, crate::ui::Card::Floating);

            let start = Pose::rect(400.0, 200.0, 480.0, 320.0);
            stage.add(&card, start);
            let _ = stage.measure(gtk4::Orientation::Horizontal, -1);
            let _ = stage.measure(gtk4::Orientation::Vertical, 1440);
            stage.allocate(1440, 900, -1, None);

            // Fly to a left-half tiled window rect (0, 30, 720, 870).
            let target = (0.0, 30.0, 720.0, 870.0);
            stage.fly_to_rect(&card, target, swaypplet_tokens::motion::EXIT);
            // Advance past the 200 ms exit duration.
            for _ in 0..30 {
                if stage.advance(1.0 / 60.0, 1.0) {
                    break;
                }
            }
            assert!(!stage.is_animating());
            stage.allocate(1440, 900, -1, None);

            let b = card.compute_bounds(&stage).expect("zoomed bounds");
            assert!((f64::from(b.x()) - target.0).abs() < 0.5, "x={}", b.x());
            assert!((f64::from(b.y()) - target.1).abs() < 0.5, "y={}", b.y());
            assert!(
                (f64::from(b.width()) - target.2).abs() < 0.5,
                "w={}",
                b.width()
            );
            assert!(
                (f64::from(b.height()) - target.3).abs() < 0.5,
                "h={}",
                b.height()
            );

            // Resetting pose clears the flight transform cleanly.
            stage.set_pose(&card, start);
            stage.allocate(1440, 900, -1, None);
            let b_reset = card.compute_bounds(&stage).expect("reset bounds");
            assert_eq!(
                (b_reset.x(), b_reset.y(), b_reset.width(), b_reset.height()),
                (400.0, 200.0, 480.0, 320.0)
            );
        });
    }

    #[test]
    fn a_dropped_spatial_stage_is_freed_with_its_children() {
        crate::gtk_test::run("SpatialStage freed", || {
            let stage = SpatialStage::new();
            let slab = crate::ui::vbox(0);
            crate::ui::card::adopt(&slab, crate::ui::Card::Floating);
            slab.append(&crate::ui::row("x", "Title", "Sub").root);
            stage.add(&slab, Pose::rect(10.0, 20.0, 400.0, 200.0));
            stage.animate_to(&slab, Pose::rect(100.0, 120.0, 400.0, 200.0));
            drop(slab);
            crate::gtk_test::assert_freed("spatial stage", stage);
        });
    }
}
