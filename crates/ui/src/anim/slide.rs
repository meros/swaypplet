//! A widget that moves its child without a new layout.

use gtk4::{glib, graphene, prelude::*, subclass::prelude::*};

use super::{animations_enabled, duration, ms, standard};

mod imp {
    use super::*;
    use std::cell::{Cell, RefCell};

    pub struct SlideBin {
        pub d: Cell<f64>,
        pub horizontal: Cell<bool>,
        pub scale: Cell<f64>,
        pub tick: RefCell<Option<gtk4::TickCallbackId>>,
    }

    impl Default for SlideBin {
        fn default() -> Self {
            Self {
                d: Cell::new(0.0),
                horizontal: Cell::new(false),
                scale: Cell::new(1.0),
                tick: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SlideBin {
        const NAME: &'static str = "PostureSlideBin";
        type Type = super::SlideBin;
        type ParentType = gtk4::Widget;
        // No layout manager: GTK hands allocation to a widget's layout
        // manager *instead of* its `size_allocate`, so with a BinLayout here
        // the transform below was never applied and the card was drawn and
        // picked at its layout position (the picking test failed as soon as
        // it ran with a display). Measure is passed through by hand instead.
    }

    impl ObjectImpl for SlideBin {
        fn dispose(&self) {
            crate::ui::clear_children(&*self.obj());
        }
    }

    impl WidgetImpl for SlideBin {
        // What BinLayout did: the children's request mode and the largest
        // of their sizes, so the bin measures exactly as its child does.
        fn request_mode(&self) -> gtk4::SizeRequestMode {
            self.obj()
                .first_child()
                .map_or(gtk4::SizeRequestMode::ConstantSize, |c| c.request_mode())
        }

        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (mut min, mut nat, mut min_base, mut nat_base) = (0, 0, -1, -1);
            let mut child = self.obj().first_child();
            while let Some(c) = child {
                if c.should_layout() {
                    let (cm, cn, cmb, cnb) = c.measure(orientation, for_size);
                    min = min.max(cm);
                    nat = nat.max(cn);
                    min_base = min_base.max(cmb);
                    nat_base = nat_base.max(cnb);
                }
                child = c.next_sibling();
            }
            (min, nat, min_base, nat_base)
        }

        // The offset and the scale are the child's allocation transform, not
        // a paint-time translate: GTK picks a pointer's target through the
        // same transforms it draws with, so the card takes clicks where it
        // is drawn. A paint-only move left it hit-tested at its layout
        // position while the input region followed the pixels, and a
        // notification slotted below the top of its column took no click.
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let d = self.d.get() as f32;
            let offset = if self.horizontal.get() {
                graphene::Point::new(d, 0.0)
            } else {
                graphene::Point::new(0.0, d)
            };
            let mut transform = gtk4::gsk::Transform::new().translate(&offset);
            let scale = self.scale.get() as f32;
            if scale != 1.0 {
                // Shrink symmetrically around the card's horizontal center,
                // keeping collapsed cards centered behind the stack on both
                // left- and right-anchored corners.
                let cx = width as f32 * 0.5;
                transform = transform
                    .translate(&graphene::Point::new(cx, 0.0))
                    .scale(scale, scale)
                    .translate(&graphene::Point::new(-cx, 0.0));
            }
            let widget = self.obj();
            let mut child = widget.first_child();
            while let Some(c) = child {
                if c.should_layout() {
                    c.allocate(width, height, baseline, Some(transform.clone()));
                }
                child = c.next_sibling();
            }
        }
    }
}

glib::wrapper! {
    /// Bin that places its child offset by an animatable distance, and
    /// optionally scaled, without touching layout: measure and the child's
    /// size pass through unchanged, and the move is the child's allocation
    /// transform, so drawing, picking and `compute_bounds` all see it and
    /// the surface never resizes. Anything
    /// translated past the surface edge is clipped by the fixed-size layer
    /// surface, so the child can start off its resting position and settle
    /// into place.
    ///
    /// One axis each, so two of them nest cleanly: a card's slot in a stack
    /// is vertical placement, and its entrance is a horizontal settle, and
    /// neither animation can then tread on the other's tick.
    pub struct SlideBin(ObjectSubclass<imp::SlideBin>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl SlideBin {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Offset along x instead of y.
    pub fn horizontal() -> Self {
        let bin: Self = glib::Object::new();
        bin.imp().horizontal.set(true);
        bin
    }

    pub fn set_child(&self, child: &impl IsA<gtk4::Widget>) {
        child.set_parent(self);
    }

    /// The offset the child is drawn at right now.
    pub fn offset(&self) -> f64 {
        self.imp().d.get()
    }

    /// Set the offset immediately, cancelling any running settle. Also how a
    /// caller that owns the clock — [`Reveal`], which drives this off the
    /// fade's tick — puts down one frame's offset.
    pub fn jump_to(&self, dy: f64) {
        if let Some(id) = self.imp().tick.take() {
            id.remove();
        }
        self.imp().d.set(dy);
        self.queue_allocate();
        crate::effect_shape::moved(self);
    }

    /// Render at `scale`, pinned to the trailing edge. Only the child's
    /// transform changes, so this cannot resize anything or move the surface.
    pub fn set_scale(&self, scale: f64) {
        if self.imp().scale.get() == scale {
            return;
        }
        self.imp().scale.set(scale);
        self.queue_allocate();
        crate::effect_shape::moved(self);
    }

    /// Animate the offset to `target` over `ms` on [`standard`], the curve
    /// between two on-screen states — a card changing slots, a drag springing
    /// back, a nudge. An entrance or an exit is not one of those and does not
    /// come through here: [`Reveal`] drives the settle from the fade's own
    /// tick so the two share a clock and a curve. Retargeting mid-flight
    /// continues from the current offset.
    pub fn slide_to(&self, target: f64, ms: f64) {
        self.slide_over(target, ms, standard);
    }

    /// [`slide_to`](Self::slide_to) on `motion`'s length and `curve`: a
    /// page arriving settles on `enter` with [`decelerate`], one leaving
    /// on `exit` with [`accelerate`]. Reduced
    /// motion makes it one frame.
    pub fn slide_to_with(
        &self,
        target: f64,
        motion: posture_tokens::motion::Motion,
        curve: fn(f64) -> f64,
    ) {
        self.slide_over(target, ms(motion), curve);
    }

    fn slide_over(&self, target: f64, ms: f64, curve: fn(f64) -> f64) {
        let imp = self.imp();
        if let Some(id) = imp.tick.take() {
            id.remove();
        }
        let from = imp.d.get();
        if from == target {
            return;
        }
        let start = glib::monotonic_time();
        let id = self.add_tick_callback(move |bin, _| {
            let t = (((glib::monotonic_time() - start) as f64 / 1000.0) / ms).clamp(0.0, 1.0);
            bin.imp().d.set(from + (target - from) * curve(t));
            bin.queue_allocate();
            crate::effect_shape::moved(bin);
            if t >= 1.0 {
                bin.imp().tick.take();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        imp.tick.replace(Some(id));
    }
}

impl Default for SlideBin {
    fn default() -> Self {
        Self::new()
    }
}

/// Onset nudge travel/duration (battery critical).
const NUDGE_PX: f64 = -3.0;
const NUDGE_MS: f64 = 100.0;

/// One onset transient, then static rest (docs/BAR.md P2). `slide_to` has no
/// completion callback, so the return leg rides a timeout. Reduced motion
/// skips it entirely — the state classes carry the change.
pub fn nudge(slide: &SlideBin) {
    if !animations_enabled() {
        return;
    }
    let onset = duration(NUDGE_MS);
    slide.slide_to(NUDGE_PX, onset);
    let slide = slide.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(onset as u64), move || {
        slide.slide_to(0.0, ms(posture_tokens::motion::EXIT));
    });
}
