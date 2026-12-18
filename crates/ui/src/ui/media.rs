//! Pictures: the thumbnail frame, the picked thumbnail and its mark, the
//! choice grid, the swatch, the placeholder, the lifted picture and the
//! corners of a picture made of pieces.
//!
//! `ui::thumb()`, `ui::thumb::adopt(&picture)`, `ui::pick_thumb(child)`,
//! `ui::thumb_mark(glyph, label)`,
//! `ui::choice_grid::adopt(&flowbox)`, `ui::swatch(child)`,
//! `ui::placeholder::adopt(&w)`, `ui::lifted::adopt(&w)`,
//! `ui::corners::adopt(&w, radius, on)`.

use gtk4::Align;
use gtk4::prelude::*;

/// A rounded frame for an image, filled while it has none.
pub fn thumb() -> gtk4::Box {
    let b = gtk4::Box::builder()
        .halign(Align::Center)
        .valign(Align::Center)
        .overflow(gtk4::Overflow::Hidden)
        .build();
    thumb::adopt(&b);
    b
}

/// A thumbnail frame at `--radius-nested` (16 px), concentric with a 33 px
/// card at `--space-5` (16 px) padding.
pub fn thumb_nested() -> gtk4::Box {
    let b = thumb();
    b.add_css_class("nested");
    b
}

/// A 40 px concentric squircle well for a themed/symbolic app icon.
pub fn icon_well(icon: &impl IsA<gtk4::Widget>) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .halign(Align::Start)
        .valign(Align::Start)
        .build();
    b.add_css_class("ui-icon-well");
    icon.set_halign(Align::Center);
    icon.set_valign(Align::Center);
    b.append(icon);
    b
}

pub mod thumb {
    use gtk4::prelude::*;

    /// The thumbnail's frame on a picture the caller built.
    pub fn adopt(w: &impl IsA<gtk4::Widget>) {
        w.add_css_class("ui-thumb");
    }
}

/// A picture you choose; `set_selected` frames the chosen one.
pub fn pick_thumb(child: &impl IsA<gtk4::Widget>) -> gtk4::Button {
    let b = gtk4::Button::new();
    b.add_css_class("ui-pick-thumb");
    b.set_child(Some(child));
    b
}

/// What a picked picture stands for (a video), as a glyph in its corner:
/// the one thing drawn over a [`pick_thumb`], small enough to leave the
/// picture whole. `label` is its tooltip and what a screen reader says.
/// Put it on an overlay over the picture; it is never the selection cue.
pub fn thumb_mark(glyph: &str, label: &str) -> gtk4::Label {
    let l = gtk4::Label::new(Some(glyph));
    super::glyph::adopt(&l, super::Text::Caption, super::Tone::Fg);
    l.add_css_class("ui-thumb-mark");
    l.set_halign(Align::End);
    l.set_valign(Align::End);
    l.set_tooltip_text(Some(label));
    l.update_property(&[gtk4::accessible::Property::Label(label)]);
    l
}

pub mod choice_grid {
    use gtk4::prelude::*;

    /// A flow box whose children are picked: hover overlay, selected ring.
    pub fn adopt(g: &gtk4::FlowBox) {
        g.add_css_class("ui-choice-grid");
    }
}

/// A colour you pick, drawn by `child`; the button carries the ring.
pub fn swatch(child: &impl IsA<gtk4::Widget>) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::new();
    b.add_css_class("ui-swatch");
    b.set_child(Some(child));
    b
}

pub mod placeholder {
    use gtk4::prelude::*;

    /// Where a picture will be before its first frame.
    pub fn adopt(w: &impl IsA<gtk4::Widget>) {
        w.add_css_class("ui-placeholder");
    }
}

/// A screen you pick and drag, its live picture as `child` (Settings →
/// Displays): a toggle in a frame, so selection and focus are GTK's.
/// `screen_tile::carry` lifts it while a hand carries it.
pub mod screen_tile {
    use gtk4::prelude::*;

    pub fn new(child: &impl IsA<gtk4::Widget>) -> gtk4::ToggleButton {
        let b = gtk4::ToggleButton::new();
        b.add_css_class("ui-screen-tile");
        b.set_child(Some(child));
        b.set_cursor_from_name(Some("grab"));
        b
    }

    /// Lifted, with the grabbing hand, while carried.
    pub fn carry(b: &gtk4::ToggleButton, carried: bool) {
        if carried {
            b.add_css_class("carried");
        } else {
            b.remove_css_class("carried");
        }
        b.set_cursor_from_name(Some(if carried { "grabbing" } else { "grab" }));
    }

    /// The screen's name on a plate, the connector under it when the name
    /// is not already it; for an overlay at the tile's foot.
    pub fn plate(name: &str, connector: Option<&str>) -> gtk4::Box {
        use super::super::{Text, Tone, text};
        let plate = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        plate.add_css_class("ui-screen-plate");
        plate.set_halign(gtk4::Align::Center);
        plate.set_valign(gtk4::Align::End);
        plate.set_can_target(false);
        let n = text(name, Text::Label, Tone::Fg);
        n.set_xalign(0.5);
        n.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        plate.append(&n);
        if let Some(c) = connector {
            let c = text(c, Text::Caption, Tone::Muted);
            c.set_xalign(0.5);
            c.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            plate.append(&c);
        }
        plate
    }

    /// Where a carried tile lands, drawn before it does.
    pub fn drop_slot() -> gtk4::Box {
        let b = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        b.add_css_class("ui-drop-slot");
        b.set_can_target(false);
        b
    }
}

pub mod lifted {
    use gtk4::prelude::*;

    /// A picture lifted off what is behind it by a shadow.
    pub fn adopt(w: &impl IsA<gtk4::Widget>) {
        w.add_css_class("ui-lifted");
    }
}

pub mod corners {
    use gtk4::prelude::*;

    /// How round a picture's outer corners are, on the radius ladder (§3.6):
    /// concentric with what the picture sits in.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Radius {
        /// In a card's corner, at the card gutter: `--radius-tile`.
        Tile,
        /// A small picture in a row: `--radius-mark`.
        Mark,
    }

    impl Radius {
        /// The radius in px, for a widget that clips its own drawing to
        /// the same corners.
        pub fn px(self) -> f32 {
            match self {
                Radius::Tile => swaypplet_tokens::radius("tile") as f32,
                Radius::Mark => swaypplet_tokens::radius("mark") as f32,
            }
        }

        fn class(self) -> &'static str {
            match self {
                Radius::Tile => "r-tile",
                Radius::Mark => "r-mark",
            }
        }
    }

    /// A piece of a larger picture (a window in a workspace picture): its
    /// corners on the picture's own corners (`on`, top left first and
    /// clockwise) take `radius`, the others stay square, so the pieces
    /// together make one rounded shape.
    pub fn adopt(w: &impl IsA<gtk4::Widget>, radius: Radius, on: [bool; 4]) {
        w.add_css_class("ui-corners");
        w.add_css_class(radius.class());
        for (on, class) in on.iter().zip(["tl", "tr", "br", "bl"]) {
            if *on {
                w.add_css_class(class);
            }
        }
    }
}
