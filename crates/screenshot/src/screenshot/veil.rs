//! A widget that draws whatever its function puts in a `gtk4::Snapshot`.
//!
//! `gtk4::DrawingArea` with render nodes instead of Cairo. The selector covers
//! a whole output and redraws on every pointer motion. A `DrawingArea` paints
//! that on the CPU into a Cairo surface the size of the output (3840×2160 on
//! a 4K screen at scale 1.5) and uploads it, every frame: 14 ms of work per
//! frame, and one frame in six missed its refresh while dragging. Colour,
//! border, texture and text nodes are drawn by the GPU renderer instead, and
//! a frame is a few hundred bytes of node tree whatever the screen size.

use gtk4::{glib, prelude::*, subclass::prelude::*};

/// What a [`Veil`] draws: the snapshot, and the widget's width and height.
type Draw = Box<dyn Fn(&gtk4::Snapshot, f32, f32)>;

mod imp {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Veil {
        pub draw: RefCell<Option<Draw>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Veil {
        const NAME: &'static str = "SwayppletScreenshotVeil";
        type Type = super::Veil;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for Veil {}

    impl WidgetImpl for Veil {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let widget = self.obj();
            if let Some(draw) = self.draw.borrow().as_ref() {
                draw(snapshot, widget.width() as f32, widget.height() as f32);
            }
        }
    }
}

glib::wrapper! {
    pub struct Veil(ObjectSubclass<imp::Veil>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Default for Veil {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Veil {
    /// Draw with `draw` from now on.
    pub fn set_draw_func(&self, draw: impl Fn(&gtk4::Snapshot, f32, f32) + 'static) {
        *self.imp().draw.borrow_mut() = Some(Box::new(draw));
        self.queue_draw();
    }

    /// Drop the draw function, and everything it captured.
    pub fn clear_draw_func(&self) {
        self.imp().draw.borrow_mut().take();
    }
}
