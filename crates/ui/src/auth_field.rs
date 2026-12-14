//! The authentication field and its caption — the whole of the auth card.
//!
//! Design and rationale: `docs/AUTH_CARD.md`. The short version is that the
//! lock screen, the greeter and the polkit dialog used to be a stack of rows,
//! one per thing that could ever need saying, each allocated whether or not it
//! had anything to say. Geometry never moved — that rule is stated in
//! docs/AUTH_CARD.md and it stays — but the resting card was a password box
//! with two empty bands under it.
//!
//! **A card's geometry is decided when it is built and never changes again.**
//! Anything that can arrive late is laid out from the first frame and only
//! painted or not; anything that genuinely varies card-to-card is settled
//! before the surface is presented, where a size change costs nothing. This
//! module is where that rule is now kept, because the reserved-row machinery
//! it replaced (`src/slot.rs`) had no callers left once the rows were gone.
//!
//! So the rows collapse into one object. [`AuthField`] is a box that carries
//! all the chrome a text entry used to carry — border, fill, focus, the
//! fingerprint arm pulse, the reject flash — with the entry inside it reduced
//! to a text node, a mark at each edge, and [`Caption`] underneath: two
//! reserved lines that are never empty.
//!
//! Reserved space stops reading as a hole the moment its default tenant is
//! real text. That is the entire idea.
//!
//! ## The honesty rule
//!
//! **The card names only methods that are accepting input at this instant.**
//!
//! The caption says "Enter your password" while fprintd is enumerating, while
//! the device is claimed elsewhere, while the user has no enrolled prints, and
//! forever on a machine with no reader. It names the reader only between
//! `EngineEvent::Ready` and `EngineEvent::Unavailable`. There is no starting-up
//! state, and the fingerprint mark paints nothing until the reader arms — a
//! ghosted whorl was considered and rejected, because it is the card gesturing
//! at a reader that cannot read.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gtk4::prelude::*;

/// How long a transient caption holds before the resting sentence returns.
///
/// Long enough to read a four-word hint without hurrying, short enough that
/// the card is not still explaining a finger the user has already lifted.
const DWELL: Duration = Duration::from_millis(2000);

/// The words for Caps Lock. There is no mark any more: see [`AuthField`].
const CAPS_TEXT: &str = "Caps Lock is on";

/// What the caption is currently saying, in priority order. The order is
/// total and static: an error outranks the Caps Lock edge, which outranks a
/// biometric hint, which outranks the resting sentence.
///
/// No queue and no dwell arithmetic. Two of the four have timers, both
/// [`DWELL`], and neither can preempt an error; an error holds until the next
/// keypress, and a keypress means the user has chosen the password path.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Rank {
    #[default]
    Resting = 0,
    Hint = 1,
    Caps = 2,
    Status = 3,
}

/// Caps Lock, as a card should report it.
///
/// `SWAYPPLET_PREVIEW_CAPS=1` (or `0`) stands in for the key: the headless
/// render harness has no keyboard to latch, and the Caps Lock line is one of
/// the states whose arrival has to be shown not to move the card.
pub fn caps_lock_on() -> bool {
    if let Ok(v) = std::env::var("SWAYPPLET_PREVIEW_CAPS") {
        return v == "1";
    }
    keyboard().is_some_and(|kb| kb.is_caps_locked())
}

/// Call `f` with `owner` and Caps Lock's new state ([`caps_lock_on`]) each
/// time the keyboard reports a change, while `owner` lives. The keyboard
/// says so as it happens, so nothing polls. A display with no keyboard
/// never calls it. The keyboard outlives every card, so the handler is
/// disconnected when `owner` goes; `f` gets `owner` rather than holding it.
pub fn watch_caps_lock<O: IsA<glib::Object>>(owner: &O, f: impl Fn(&O, bool) + 'static) {
    if let Some(kb) = keyboard() {
        let weak = owner.downgrade();
        let id = kb.connect_caps_lock_state_notify(move |_| {
            if let Some(owner) = weak.upgrade() {
                f(&owner, caps_lock_on());
            }
        });
        let _ = owner.add_weak_ref_notify_local(move || kb.disconnect(id));
    }
}

/// [`watch_caps_lock`] for the rest of the process: for a card built once
/// (the lock's, the greeter's, the polkit agent's).
pub fn on_caps_lock_change_forever(f: impl Fn(bool) + 'static) {
    if let Some(kb) = keyboard() {
        kb.connect_caps_lock_state_notify(move |_| f(caps_lock_on()));
    }
}

fn keyboard() -> Option<gdk4::Device> {
    gdk4::Display::default()
        .and_then(|d| d.default_seat())
        .and_then(|seat| seat.keyboard())
}

/// How a caption line is coloured, and how a card's status is meant. Not the
/// same axis as [`Rank`]: a status can be an error or an ordinary progress
/// note, and both outrank a hint.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Tone {
    #[default]
    Info,
    Error,
    Success,
}

impl Tone {
    /// The caption's resting level is faint: it is a caption. An error and a
    /// success are status, in their status colour and strong.
    fn style(self) -> (crate::ui::Tone, bool) {
        match self {
            Tone::Info => (crate::ui::Tone::Faint, false),
            Tone::Error => (crate::ui::Tone::Danger, true),
            Tone::Success => (crate::ui::Tone::Success, true),
        }
    }
}

/// The field: one bordered box holding the face ring, an entry, and nothing
/// else.
///
/// It used to carry two glyph marks as well — a fingerprint whorl at the
/// leading edge and a Caps Lock arrow at the trailing one. Both are gone. They
/// were never given a CSS rule, so they painted in GTK's default label colour:
/// two dark blobs on a dark card, which is not an indicator, it is a smudge.
/// Neither was carrying much either. What the reader is doing is already in
/// the caption's resting sentence, which names the methods accepting input
/// right now and does so in words; Caps Lock still marks its edge in the
/// caption and, where it actually matters, composes onto the rejection
/// (`Wrong password · Caps Lock is on`) rather than leaving the reader to join
/// a failed attempt to a lit glyph.
///
/// Every state this shows is a paint property. Nothing in here is ever
/// `set_visible`, and the box's height is a constant of the field
/// component's CSS, so no state can move it. The field component's help line
/// is never used: [`Caption`] is this field's help, and unlike the
/// component's it is reserved from the first frame.
#[derive(Clone)]
pub struct AuthField {
    root: gtk4::Box,
    submit: Option<gtk4::Button>,
}

impl AuthField {
    /// Wrap `input` in the pill auth field with trailing Caps Lock and armed
    /// fingerprint affordances (no inline submit button — for surfaces that
    /// carry their own primary action, like polkit).
    pub fn new(input: &impl IsA<gtk4::Widget>) -> Self {
        let built = crate::ui::auth_input(input, false);
        Self {
            root: built.root,
            submit: built.submit,
        }
    }

    /// Wrap `input` in the pill auth field with an inline submit arrow button
    /// that fades in as soon as the user types (for lock and greeter cards).
    pub fn new_with_submit(input: &impl IsA<gtk4::Widget>, on_submit: impl Fn() + 'static) -> Self {
        let built = crate::ui::auth_input(input, true);
        if let Some(btn) = &built.submit {
            btn.connect_clicked(move |_| on_submit());
        }
        Self {
            root: built.root,
            submit: built.submit,
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    /// The reader has armed, or stood down. Starts or stops the field's border
    /// pulse and lights the trailing fingerprint mark; never touches layout.
    pub fn set_fp_armed(&self, armed: bool) {
        crate::ui::set_field_state(&self.root, crate::ui::FieldState::Armed, armed);
    }

    /// Hold the armed pulse on its resting frame, or let it breathe again.
    /// The field still reads as armed either way; only the loop stops, so a
    /// lock screen nobody is in front of stops drawing frames. Taking it off
    /// restarts the loop at the frame it held, so neither edge jumps.
    pub fn set_fp_still(&self, still: bool) {
        crate::ui::set_field_state(&self.root, crate::ui::FieldState::Still, still);
    }

    /// Caps Lock is latched: keeps the persistent warning pill lit inside the
    /// field for as long as the key stays on.
    pub fn set_caps(&self, on: bool) {
        crate::ui::set_field_state(&self.root, crate::ui::FieldState::Caps, on);
    }

    /// Whether the entry currently holds typed text: reveals the inline submit
    /// arrow and enables clicks on it without changing layout.
    pub fn set_has_text(&self, has_text: bool) {
        crate::ui::set_field_state(&self.root, crate::ui::FieldState::HasText, has_text);
        if let Some(btn) = &self.submit {
            btn.set_can_target(has_text);
        }
    }

    /// PAM is working. A border and a word, not a card-wide dimming: greying
    /// the whole card for a field-scale event reads as a fault on a card this
    /// small.
    pub fn set_busy(&self, busy: bool) {
        crate::ui::set_field_state(&self.root, crate::ui::FieldState::Busy, busy);
        if let Some(btn) = &self.submit {
            btn.set_sensitive(!busy);
        }
    }

    /// Rejected. A paint-only flash on the field, alongside the card's shake.
    pub fn flash_reject(&self) {
        use crate::ui::{FieldState, set_field_state};
        let root = self.root.clone();
        set_field_state(&root, FieldState::Reject, false);
        glib::idle_add_local_once(move || {
            set_field_state(&root, FieldState::Reject, true);
        });
    }
}

/// The caption: two reserved lines under the field that are never empty.
///
/// Top-aligned on purpose. A one-line message centred in a two-line band
/// leaves blank space bounded above and below, which is a hole; top-aligned,
/// the same slack falls against the card's bottom padding, where it reads as
/// margin.
#[derive(Clone)]
pub struct Caption {
    label: gtk4::Label,
    /// What the card says when it has nothing else to say. Recomputed from the
    /// surface and whether a reader is armed, and it is the floor under every
    /// transient rather than a competitor to them.
    resting: std::rc::Rc<RefCell<String>>,
    shown: std::rc::Rc<Cell<Rank>>,
    /// Bumped whenever something new is shown, so a dwell timer armed for a
    /// message that has since been replaced expires without doing anything.
    epoch: std::rc::Rc<Cell<u64>>,
}

impl Caption {
    pub fn new(max_width_chars: i32) -> Self {
        let label = gtk4::Label::builder()
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            // `lines` only takes effect with wrapping AND ellipsizing on, and
            // together they are what stops any string claiming a third line.
            // `min-height` in the stylesheet is a floor, not a cap; this is
            // the cap.
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .lines(2)
            .max_width_chars(max_width_chars)
            .xalign(0.0)
            .yalign(0.0)
            .valign(gtk4::Align::Start)
            .build();
        label.add_css_class("auth-caption");
        crate::ui::set_text_style(&label, crate::ui::Text::Label, crate::ui::Tone::Faint);
        crate::ui::live_caption::adopt(&label);
        Self {
            label,
            resting: Default::default(),
            shown: Default::default(),
            epoch: Default::default(),
        }
    }

    pub fn widget(&self) -> &gtk4::Label {
        &self.label
    }

    /// Centre the caption horizontally (for the lock and greeter cards, which
    /// sit on a single central axis), keeping top vertical alignment so the
    /// reserved second line still falls against the card's bottom padding.
    pub fn set_centered(&self, centered: bool) {
        if centered {
            self.label.set_xalign(0.5);
            self.label.set_justify(gtk4::Justification::Center);
        } else {
            self.label.set_xalign(0.0);
            self.label.set_justify(gtk4::Justification::Left);
        }
    }

    /// Set the sentence the caption falls back to, and show it if nothing
    /// louder is up. This is where the honesty rule is enforced: callers pass
    /// the wording for the methods that are accepting input right now.
    pub fn set_resting(&self, text: &str) {
        if *self.resting.borrow() == text {
            return;
        }
        *self.resting.borrow_mut() = text.to_string();
        if self.shown.get() == Rank::Resting {
            self.paint(text, Tone::Info);
        }
    }

    /// A hint from a method that is still running — fprintd's "centre your
    /// finger", the camera's "didn't see you". Holds for [`DWELL`], then the
    /// resting sentence returns — unless something louder has taken the
    /// line meanwhile. One rank for every biometric: a finger hint and a
    /// face hint are the same kind of thing and never need to outrank each
    /// other.
    pub fn hint(&self, text: &str) {
        self.transient(Rank::Hint, text, Tone::Info);
    }

    /// Caps Lock just changed. The words hold for [`DWELL`] and then give the
    /// line back. They used to be the short half of a pair — a mark in the
    /// field stayed lit for as long as the key was latched — but the mark is
    /// gone, and a permanent sentence about a shift key would sit on top of
    /// everything else the caption has to say. What catches the case that
    /// matters is [`Caption::status`], which composes the warning onto a
    /// rejection.
    pub fn caps_edge(&self) {
        self.transient(Rank::Caps, CAPS_TEXT, Tone::Info);
    }

    /// A status from PAM, greetd or the surface itself. Holds until cleared —
    /// an error is cleared by the next keypress, because a keypress means the
    /// user has chosen the password path and no longer needs telling.
    ///
    /// `caps` composes the Caps Lock warning onto an error rather than
    /// evicting it: a rejected password with Caps Lock on is one fact, and
    /// printing it as two rows left the reader to join them up.
    pub fn status(&self, text: &str, tone: Tone, caps: bool) {
        if text.is_empty() {
            self.clear(Rank::Status);
            return;
        }
        let escaped = glib::markup_escape_text(text);
        let markup = if caps && tone == Tone::Error {
            format!("{escaped}  \u{b7}  <span alpha=\"75%\">{CAPS_TEXT}</span>")
        } else {
            escaped.to_string()
        };
        self.epoch.set(self.epoch.get().wrapping_add(1));
        self.shown.set(Rank::Status);
        self.paint_markup(&markup, tone);
        // The full text stays reachable when two lines were not enough.
        self.label
            .set_tooltip_text((text.len() > 80).then_some(text));
    }

    /// Drop back to the resting sentence if `rank` is what is currently up.
    fn clear(&self, rank: Rank) {
        if self.shown.get() != rank {
            return;
        }
        self.epoch.set(self.epoch.get().wrapping_add(1));
        self.shown.set(Rank::Resting);
        self.label.set_tooltip_text(None);
        let resting = self.resting.borrow().clone();
        self.paint(&resting, Tone::Info);
    }

    /// Clear a status. Named for the caller's benefit: this is the keypress
    /// path, and `Rank` is private.
    pub fn clear_status(&self) {
        self.clear(Rank::Status);
    }

    fn transient(&self, rank: Rank, text: &str, tone: Tone) {
        if self.shown.get() > rank {
            return;
        }
        self.epoch.set(self.epoch.get().wrapping_add(1));
        let epoch = self.epoch.get();
        self.shown.set(rank);
        self.paint(text, tone);

        let this = self.clone();
        glib::timeout_add_local_once(DWELL, move || {
            // Someone else has spoken since; their timer owns the line now.
            if this.epoch.get() == epoch {
                this.clear(rank);
            }
        });
    }

    fn paint(&self, text: &str, tone: Tone) {
        self.paint_markup(&glib::markup_escape_text(text), tone);
    }

    fn paint_markup(&self, markup: &str, tone: Tone) {
        let (level, strong) = tone.style();
        crate::ui::set_text_style(&self.label, crate::ui::Text::Label, level);
        crate::ui::set_weight(
            &self.label,
            if strong {
                crate::ui::Weight::Strong
            } else {
                crate::ui::Weight::Regular
            },
        );
        self.label.set_markup(markup);
    }
}
