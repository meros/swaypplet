//! Buttons: a kind (what pressing it does), a size, and a face (what it
//! shows).
//!
//! `ui::button(label, kind)` for the common case, `ui::button_with(face,
//! kind, size)` for anything else, `ui::toggle_button(..)` for one that
//! stays down, `ui::button::adopt(&b, kind, size)` for a button GTK or the
//! caller built; `ui::set_button_kind`, `ui::set_armed` at runtime.

use gtk4::prelude::*;

use super::class::{swap, toggle};

/// What pressing it does, as the fill says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Flat,
    Destructive,
}

impl Kind {
    pub const ALL: [Kind; 4] = [
        Kind::Primary,
        Kind::Secondary,
        Kind::Flat,
        Kind::Destructive,
    ];

    fn class(self) -> Option<&'static str> {
        match self {
            Kind::Primary => Some("primary"),
            Kind::Flat => Some("flat"),
            Kind::Destructive => Some("destructive"),
            Kind::Secondary => None,
        }
    }
}

/// How much room it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// A control's height, body text.
    Normal,
    /// A dense place (a popover's footer, a notification's actions): label
    /// size, lower.
    Small,
    /// A row's height: a button in a card's corner (a dialog's answers), so
    /// its capsule is concentric with the card at the gutter (§3.6).
    Large,
}

/// What the button shows.
#[derive(Clone, Copy, Debug)]
pub enum Face<'a> {
    /// Words.
    Label(&'a str),
    /// A glyph from the icon font, on a square button. A glyph says nothing
    /// to someone who does not know it, so the tooltip names it.
    Glyph { glyph: &'a str, tooltip: &'a str },
    /// Any widget (a styled glyph, a picture) on a square button, named by
    /// the tooltip.
    Icon {
        child: &'a gtk4::Widget,
        tooltip: &'a str,
    },
    /// Any widget on the normal shape (a glyph and words on one line).
    Child(&'a gtk4::Widget),
}

impl Face<'_> {
    fn apply(self, b: &gtk4::Button) {
        match self {
            Face::Label(l) => b.set_label(l),
            // A glyph says nothing to a screen reader either: the tooltip
            // is its name (H-K5), not the glyph's code point.
            Face::Glyph { glyph, tooltip } => {
                b.set_label(glyph);
                b.add_css_class("icon");
                name_by(b, tooltip);
            }
            Face::Icon { child, tooltip } => {
                b.set_child(Some(child));
                b.add_css_class("icon");
                name_by(b, tooltip);
            }
            Face::Child(child) => b.set_child(Some(child)),
        }
    }
}

/// Style a button the caller (or GTK) built as a component button.
pub fn adopt(b: &(impl IsA<gtk4::Button> + IsA<gtk4::Widget>), kind: Kind, size: Size) {
    b.add_css_class("ui-btn");
    if let Some(c) = kind.class() {
        b.add_css_class(c);
    }
    match size {
        Size::Normal => {}
        Size::Small => b.add_css_class("small"),
        Size::Large => b.add_css_class("large"),
    }
}

/// A button of words, at the normal size.
pub fn button(label: &str, kind: Kind) -> gtk4::Button {
    button_with(Face::Label(label), kind, Size::Normal)
}

/// A wordless face's tooltip, as its tooltip and its accessible name.
fn name_by(b: &gtk4::Button, tooltip: &str) {
    debug_assert!(
        !tooltip.trim().is_empty(),
        "a glyph or icon button needs a name"
    );
    b.set_tooltip_text(Some(tooltip));
    b.update_property(&[gtk4::accessible::Property::Label(tooltip)]);
}

pub fn button_with(face: Face, kind: Kind, size: Size) -> gtk4::Button {
    let b = gtk4::Button::new();
    face.apply(&b);
    adopt(&b, kind, size);
    b
}

/// A button that stays down: a tool in a toolbar. Checked, a flat one takes
/// the accent.
pub fn toggle_button(face: Face, kind: Kind, size: Size) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::new();
    face.apply(b.upcast_ref());
    adopt(&b, kind, size);
    b
}

/// Restyle a button as another kind in place ("Forget" turning into its
/// destructive confirmation).
pub fn set_button_kind(b: &(impl IsA<gtk4::Button> + IsA<gtk4::Widget>), kind: Kind) {
    swap(b, Kind::ALL.iter().filter_map(|k| k.class()), kind.class());
}

/// How long an armed button waits for its second press: one window for
/// every ask, the Helm's and settings' alike (spec §7.1, R3-7).
pub const ARMED: std::time::Duration = std::time::Duration::from_secs(3);

/// A button that asks before it acts: its first press arms it (its face
/// becomes `question` on the danger fill), and a second press within
/// [`ARMED`] runs `act`; otherwise it disarms and shows its own face again.
/// For an action that throws something away or ends the session, where the
/// first press is the question.
///
/// A label face is replaced by the question; a glyph face keeps its glyph
/// (it has no room for words) and asks through its tooltip. Either way the
/// question is the button's accessible label while it is armed. Esc takes
/// the question back (the Esc ladder's first step), and focus stays.
pub fn arm(button: &gtk4::Button, question: &str, act: impl Fn(&gtk4::Button) + 'static) {
    arm_watched(button, question, |_| {}, act);
}

/// [`arm`], telling `watch` when the button arms (`true`) and when the
/// question goes (`false`: it lapsed, Esc took it back, or it acted), for a
/// line that says more while it asks (the Helm's enders: which apps have
/// windows open).
pub fn arm_watched(
    button: &gtk4::Button,
    question: &str,
    watch: impl Fn(bool) + 'static,
    act: impl Fn(&gtk4::Button) + 'static,
) {
    use std::cell::RefCell;
    use std::rc::Rc;
    let watch: Rc<dyn Fn(bool)> = Rc::new(watch);

    /// The face it had, to put back.
    struct Was {
        label: Option<String>,
        tooltip: Option<String>,
    }
    /// Armed: what to put back, and the lapse that will.
    type Armed = Option<(Was, glib::SourceId)>;
    let armed: Rc<RefCell<Armed>> = Rc::default();
    let question = question.to_string();

    // Put the face back. The lapse is removed here, so a quick re-arm gets
    // its full window rather than the rest of the last one.
    let disarm = {
        let armed = armed.clone();
        let watch = watch.clone();
        move |b: &gtk4::Button, lapsed: bool| -> bool {
            let Some((was, lapse)) = armed.borrow_mut().take() else {
                return false;
            };
            if !lapsed {
                lapse.remove();
            }
            set_armed(b, false);
            watch(false);
            if let Some(text) = was.label {
                b.set_label(&text);
            }
            b.set_tooltip_text(was.tooltip.as_deref());
            b.update_property(&[gtk4::accessible::Property::Label(
                &was.tooltip
                    .or(b.label().map(|l| l.to_string()))
                    .unwrap_or_default(),
            )]);
            true
        }
    };

    {
        let keys = gtk4::EventControllerKey::new();
        let disarm = disarm.clone();
        keys.connect_key_pressed(move |c, key, _, _| {
            if key != gtk4::gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            match c.widget().and_then(|w| w.downcast::<gtk4::Button>().ok()) {
                Some(b) if disarm(&b, false) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        button.add_controller(keys);
    }

    button.connect_clicked(move |b| {
        let watch = &watch;
        if disarm(b, false) {
            act(b);
            return;
        }
        // A label face says the question; a glyph keeps its glyph.
        let label = b.label().map(|l| l.to_string());
        let was = Was {
            label: label.clone(),
            tooltip: b.tooltip_text().map(|t| t.to_string()),
        };
        if label.is_some() {
            b.set_label(&question);
        }
        b.set_tooltip_text(Some(&question));
        b.update_property(&[gtk4::accessible::Property::Label(&question)]);
        set_armed(b, true);
        watch(true);
        let lapse = {
            let (b, disarm) = (b.clone(), disarm.clone());
            glib::timeout_add_local_once(ARMED, move || {
                disarm(&b, true);
            })
        };
        *armed.borrow_mut() = Some((was, lapse));
    });
}

/// Arm a destructive button for its confirming second press, or disarm it.
pub fn set_armed(b: &(impl IsA<gtk4::Button> + IsA<gtk4::Widget>), armed: bool) {
    toggle(b, "armed", armed);
}

#[cfg(test)]
mod names {
    /// Every glyph or icon button in the workspace has a name: a face whose
    /// tooltip is empty would give a screen reader nothing (H-K5).
    #[test]
    fn every_wordless_face_is_named() {
        let root = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("run through cargo"),
        )
        .join("..");
        let mut bad = Vec::new();
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    if !p.ends_with("target") {
                        stack.push(p);
                    }
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let src = std::fs::read_to_string(&p).unwrap_or_default();
                    for (i, line) in src.lines().enumerate() {
                        let t = line.trim();
                        if t.starts_with("tooltip: \"\"") || t.contains("tooltip: \"\" }") {
                            bad.push(format!("{}:{}", p.display(), i + 1));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "unnamed glyph or icon faces: {bad:?}");
    }
}
