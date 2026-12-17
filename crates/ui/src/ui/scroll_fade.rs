//! A scrolled list that dissolves into the card at an edge it continues past,
//! instead of being cut there by a straight line.
//!
//! A list that scrolls stops where its scroller does, and whatever row
//! straddles that edge was cut by a horizontal line: on glass, a row's pill
//! and text sliced in half just above the card's rounded corners. The fade
//! is an alpha mask over the scroller, so it works over translucent glass
//! where a gradient in the card's colour could not: the row itself goes
//! transparent, and whatever is behind the card shows through.
//!
//! An edge fades only while there is more list beyond it, and by as much as
//! there is, up to [`FADE`]: a list at rest at its top has a crisp top
//! edge, and a list scrolled to its end shows its last row whole.

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib, graphene, gsk};

/// How far the fade reaches into the list: `--space-6`, a row's half.
pub const FADE: f32 = swaypplet_tokens::SPACE[5] as f32;

mod imp {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct ScrollFade {
        pub scroller: RefCell<Option<gtk4::ScrolledWindow>>,
        pub watched: RefCell<Vec<(gtk4::Adjustment, Vec<glib::SignalHandlerId>)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ScrollFade {
        const NAME: &'static str = "SwayppletScrollFade";
        type Type = super::ScrollFade;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for ScrollFade {
        fn dispose(&self) {
            for (adj, ids) in self.watched.take() {
                for id in ids {
                    adj.disconnect(id);
                }
            }
            self.scroller.take();
            crate::ui::clear_children(&*self.obj());
        }
    }

    impl WidgetImpl for ScrollFade {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let (top, bottom) = self
                .scroller
                .borrow()
                .as_ref()
                .map_or((0.0, 0.0), |s| super::overflow(&s.vadjustment()));
            let (top_a, bottom_a, reach) = super::fade_stops(top, bottom, h);
            if w <= 0.0 || h <= 0.0 || (top_a >= 1.0 && bottom_a >= 1.0) {
                self.parent_snapshot(snapshot);
                return;
            }
            // Only the mask's alpha counts (MaskMode::Alpha).
            let white = |a: f32| gdk::RGBA::WHITE.with_alpha(a);
            let at = reach / h;
            snapshot.push_mask(gsk::MaskMode::Alpha);
            snapshot.append_linear_gradient(
                &graphene::Rect::new(0.0, 0.0, w, h),
                &graphene::Point::new(0.0, 0.0),
                &graphene::Point::new(0.0, h),
                &[
                    gsk::ColorStop::new(0.0, white(top_a)),
                    gsk::ColorStop::new(at, white(1.0)),
                    gsk::ColorStop::new(1.0 - at, white(1.0)),
                    gsk::ColorStop::new(1.0, white(bottom_a)),
                ],
            );
            snapshot.pop();
            self.parent_snapshot(snapshot);
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    /// A bin around one [`gtk4::ScrolledWindow`] that fades its top and
    /// bottom edges while the list runs on past them. It measures and
    /// allocates exactly as its scroller does.
    pub struct ScrollFade(ObjectSubclass<imp::ScrollFade>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl ScrollFade {
    /// The scroller this fades.
    pub fn scroller(&self) -> Option<gtk4::ScrolledWindow> {
        self.imp().scroller.borrow().clone()
    }

    fn watch(&self, adj: &gtk4::Adjustment) {
        let imp = self.imp();
        for (old, ids) in imp.watched.take() {
            for id in ids {
                old.disconnect(id);
            }
        }
        let redraw = || {
            let weak = self.downgrade();
            move |_: &gtk4::Adjustment| {
                if let Some(this) = weak.upgrade() {
                    this.queue_draw();
                }
            }
        };
        let ids = vec![
            adj.connect_value_changed(redraw()),
            adj.connect_changed(redraw()),
        ];
        imp.watched.replace(vec![(adj.clone(), ids)]);
    }
}

/// Wrap `scroller` so its edges dissolve into the card while the list
/// continues past them (module docs). Append the returned bin where the
/// scroller would have gone.
pub fn scroll_fade(scroller: &gtk4::ScrolledWindow) -> ScrollFade {
    let bin: ScrollFade = glib::Object::new();
    // The bin stands where the scroller stood, so it grows as the scroller
    // was asked to: expand is not read through a custom widget's child.
    bin.set_hexpand(scroller.hexpands());
    bin.set_vexpand(scroller.vexpands());
    scroller.set_parent(&bin);
    bin.imp().scroller.replace(Some(scroller.clone()));
    bin.watch(&scroller.vadjustment());
    let weak = bin.downgrade();
    scroller.connect_vadjustment_notify(move |s| {
        if let Some(bin) = weak.upgrade() {
            bin.watch(&s.vadjustment());
            bin.queue_draw();
        }
    });
    bin
}

/// How far the list runs on past its top and its bottom edge, in px.
fn overflow(adj: &gtk4::Adjustment) -> (f32, f32) {
    let top = adj.value() - adj.lower();
    let bottom = adj.upper() - adj.page_size() - adj.value();
    (top.max(0.0) as f32, bottom.max(0.0) as f32)
}

/// The mask's alpha at the top and bottom edges, and how far each ramp
/// reaches, for a list `top` and `bottom` px from its ends in a viewport `h`
/// tall. An edge with nothing past it stays opaque; one with [`FADE`] or more
/// goes fully clear. The ramps never take more than a third of the height,
/// so a short list keeps a solid middle.
fn fade_stops(top: f32, bottom: f32, h: f32) -> (f32, f32, f32) {
    let reach = FADE.min(h / 3.0).max(1.0);
    let alpha = |past: f32| 1.0 - (past / reach).clamp(0.0, 1.0);
    (alpha(top), alpha(bottom), reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edge_fades_only_while_the_list_runs_on_past_it() {
        // At rest at the top of a long list: crisp top, clear bottom.
        assert_eq!(fade_stops(0.0, 400.0, 280.0), (1.0, 0.0, FADE));
        // Scrolled to the end: the last row whole.
        assert_eq!(fade_stops(400.0, 0.0, 280.0), (0.0, 1.0, FADE));
        // Half a ramp from the end: half faded.
        let (_, b, _) = fade_stops(0.0, FADE / 2.0, 280.0);
        assert!((b - 0.5).abs() < 1e-6);
        // A list that fits: nothing fades.
        assert_eq!(fade_stops(0.0, 0.0, 280.0), (1.0, 1.0, FADE));
    }

    #[test]
    fn a_short_viewport_keeps_a_solid_middle() {
        let (_, _, reach) = fade_stops(100.0, 100.0, 30.0);
        assert!((reach - 10.0).abs() < 1e-6);
    }
}
