//! Fields: the entry, the dropdown, and the auth field's states.
//!
//! `ui::field(label, &input)`, `ui::entry::adopt(&input, FieldSize)`,
//! `ui::text_area(lines)`, `ui::dropdown(choices)`, `ui::dropdown::adopt(&d)`;
//! `ui::set_field_state` at runtime.

use gtk4::prelude::*;

use super::class::toggle;
use super::{hbox, icons, vbox};

pub struct Field {
    pub root: gtk4::Box,
}

/// A labelled input: the label (empty for none) over the entry.
pub fn field(label: &str, input: &impl IsA<gtk4::Widget>) -> Field {
    let root = vbox(2);
    root.add_css_class("ui-field");
    if !label.is_empty() {
        let l = gtk4::Label::new(Some(label));
        l.add_css_class("ui-field-label");
        l.set_xalign(0.0);
        root.append(&l);
    }
    entry::adopt(input, FieldSize::Normal);
    root.append(input);
    Field { root }
}

/// How much an entry says "this is what the surface is for".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldSize {
    Normal,
    /// The field a surface is for (the launcher's search): a row tall, its
    /// text a step up.
    Large,
    /// Pill-shaped authentication field with room for overlaid trailing
    /// affordances (lock, greeter, polkit).
    Auth,
}

pub mod entry {
    use gtk4::prelude::*;

    use super::FieldSize;

    /// Style an entry (a password entry, a search entry) the caller built.
    pub fn adopt(input: &impl IsA<gtk4::Widget>, size: FieldSize) {
        input.add_css_class("ui-entry");
        match size {
            FieldSize::Normal => {}
            FieldSize::Large => input.add_css_class("large"),
            FieldSize::Auth => input.add_css_class("auth"),
        }
    }

    /// The ghost: an empty field that shows what would be typed to be
    /// where you are (`:power`), in mono and faint, as its placeholder; or,
    /// with `None`, its own placeholder `plain` again (spec §3.1, R2-13).
    pub fn set_ghost(input: &gtk4::SearchEntry, ghost: Option<&str>, plain: &str) {
        super::super::class::toggle(input, "ghost", ghost.is_some());
        input.set_placeholder_text(Some(ghost.unwrap_or(plain)));
    }

    /// Borderless entry variant for embedding directly inside a floating glass
    /// pill (`ui::viewfinder`): strips the entry's own fill, shadow, and
    /// padding while preserving title-scale typography and accent caret.
    pub fn set_bare(input: &impl IsA<gtk4::Widget>, bare: bool) {
        super::super::class::toggle(input, "bare", bare);
    }
}

/// Several lines of text: a text view in a scroller that wears the entry's
/// fill and hairline. `lines` is the height it opens at, in body lines; it
/// scrolls past that rather than growing the card.
pub fn text_area(lines: i32) -> (gtk4::ScrolledWindow, gtk4::TextView) {
    let view = gtk4::TextView::builder()
        .wrap_mode(gtk4::WrapMode::WordChar)
        .accepts_tab(false)
        .build();
    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .child(&view)
        .build();
    // A body line is about 22 px at the type scale's body size.
    scroller.set_min_content_height(lines.max(1) * 22);
    scroller.add_css_class("ui-text-area");
    (scroller, view)
}

/// A dropdown over `choices`, control-sized.
pub fn dropdown(choices: &[&str]) -> gtk4::DropDown {
    let d = gtk4::DropDown::from_strings(choices);
    dropdown::adopt(&d);
    d
}

pub mod dropdown {
    use gtk4::prelude::*;

    /// Style a dropdown the caller built (over its own model) as a control
    /// on the card.
    pub fn adopt(d: &gtk4::DropDown) {
        d.add_css_class("ui-dropdown");
    }
}

/// Parts of an authentication input built by [`auth_input`].
pub struct AuthInput {
    pub root: gtk4::Box,
    pub submit: Option<gtk4::Button>,
}

/// Pill-shaped authentication input with overlaid trailing affordances:
/// persistent Caps Lock badge, armed fingerprint glyph (zero ink when unarmed),
/// and an optional circular submit arrow that appears while typing. Every
/// affordance is opacity-only inside a `GtkOverlay` so geometry never shifts.
pub fn auth_input(input: &impl IsA<gtk4::Widget>, with_submit: bool) -> AuthInput {
    let root = vbox(0);
    root.add_css_class("ui-field");
    root.set_hexpand(true);
    input.as_ref().set_hexpand(true);
    entry::adopt(input, FieldSize::Auth);

    let overlay = gtk4::Overlay::new();
    overlay.set_hexpand(true);
    overlay.set_child(Some(input));

    let actions = hbox(2);
    actions.add_css_class("ui-auth-actions");
    actions.set_halign(gtk4::Align::End);
    actions.set_valign(gtk4::Align::Center);

    let caps = gtk4::Label::new(Some("CAPS"));
    caps.add_css_class("ui-auth-caps");
    caps.set_can_focus(false);
    caps.set_can_target(false);
    actions.append(&caps);

    // Fingerprint mark and submit button share the trailing slot via an
    // overlay so swapping between them costs zero horizontal pixels.
    let slot = gtk4::Overlay::new();
    slot.set_valign(gtk4::Align::Center);
    let fp = gtk4::Label::new(Some(icons::FINGERPRINT));
    fp.add_css_class("ui-auth-fp");
    fp.set_can_focus(false);
    fp.set_can_target(false);
    slot.set_child(Some(&fp));

    let submit = if with_submit {
        let btn = gtk4::Button::with_label("\u{2192}");
        btn.add_css_class("ui-auth-submit");
        btn.set_can_focus(false);
        btn.set_can_target(false);
        btn.set_valign(gtk4::Align::Center);
        slot.add_overlay(&btn);
        Some(btn)
    } else {
        None
    };

    actions.append(&slot);
    overlay.add_overlay(&actions);
    root.append(&overlay);
    AuthInput { root, submit }
}

/// What an auth field says about the methods behind it (a component state
/// of `ui::field`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldState {
    /// A reader is accepting a finger: the field breathes.
    Armed,
    /// Armed, and nobody has touched anything for a while: the breathing
    /// holds on its resting frame. Only means something with `Armed`.
    Still,
    /// The stack is checking: a steady accent hairline.
    Busy,
    /// Rejected: one danger flash. Re-adding it restarts the flash.
    Reject,
    /// Caps Lock is latched: lights the persistent badge inside the field.
    Caps,
    /// The entry holds at least one character: reveals the inline submit
    /// button and steps the fingerprint mark aside.
    HasText,
}

impl FieldState {
    fn class(self) -> &'static str {
        match self {
            FieldState::Armed => "armed",
            FieldState::Still => "still",
            FieldState::Busy => "busy",
            FieldState::Reject => "reject",
            FieldState::Caps => "caps",
            FieldState::HasText => "has-text",
        }
    }
}

/// Turn a state of a `ui::field` (its `root`) on or off.
pub fn set_field_state(field: &impl IsA<gtk4::Widget>, state: FieldState, on: bool) {
    toggle(field, state.class(), on);
}
