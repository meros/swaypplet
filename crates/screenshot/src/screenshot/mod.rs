//! Screenshots: freeze, select, keep.
//!
//! Three external programs used to cover this ground, badly. `slurp` drew the
//! selection on a live screen, `grim` captured a *different* moment through a
//! shell pipeline nobody watched, and `hyprpicker` — a Hyprland tool — was
//! carried for one colour-pick button. The panel spawned them and forgot them:
//! no shutter, no preview, no way to get a file and a clipboard entry from one
//! gesture, nothing to annotate with.
//!
//! One flow replaces all of it. Capture first (`capture`), select on the
//! frozen image (`select`), then save, copy, and post the card that offers
//! what to do next (`deliver`) — with the annotation editor (`annotate`) one
//! button away on that card.
//!
//! ```text
//!   take(Region) ─→ capture every output ─→ selector surfaces ─→ crop
//!                                                                 │
//!                            ┌────────────────────────────────────┘
//!                            ↓
//!             copy + save + card ──[Annotate]──→ editor ──→ copy + save + card
//!                                 ──[Open]────→ default PNG handler
//!                                 ──[Delete]──→ unlink
//! ```
//!
//! One selector at a time (`claim`): the shortcut pressed again while a
//! selector is up, or while its capture is still in flight, does nothing,
//! instead of freezing the dimmed selector into a second one. And the
//! selector is also the recorder's front door: Tab (or the switch at the top)
//! turns the drag into a recording of that region, and the same shortcut
//! pressed during a recording stops it.

pub mod annotate;
pub mod capture;
pub mod deliver;
pub mod record;
pub mod select;
mod veil;
pub mod window;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use swaypplet_notifyd::store::StoreRef;

/// What the owner asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shot {
    /// Drag a rectangle; a click without a drag takes the whole output.
    Region,
    /// The focused output, no selector.
    Screen,
    /// Report the colour under the pointer instead of keeping an image.
    Pick,
    /// Record video of a selected region.
    Record,
    /// Pick one window, from any workspace, from a live grid.
    Window,
}

impl Shot {
    pub fn parse(arg: Option<&str>) -> Shot {
        match arg {
            Some("screen") | Some("output") => Shot::Screen,
            Some("pick") | Some("color") | Some("colour") => Shot::Pick,
            Some("record") | Some("rec") | Some("video") => Shot::Record,
            Some("window") => Shot::Window,
            _ => Shot::Region,
        }
    }
}

/// Notifications this module posted, so their buttons know which file they
/// are talking about.
///
/// Bounded, because a card that has scrolled out of history has no button
/// left to press and its entry is dead weight.
const REMEMBERED: usize = 8;

#[derive(Default)]
struct Cards {
    order: Vec<u32>,
    paths: HashMap<u32, PathBuf>,
}

impl Cards {
    fn remember(&mut self, id: u32, path: PathBuf) {
        self.order.push(id);
        self.paths.insert(id, path);
        while self.order.len() > REMEMBERED {
            let evicted = self.order.remove(0);
            self.paths.remove(&evicted);
        }
    }
}

thread_local! {
    static CARDS: RefCell<Cards> = RefCell::new(Cards::default());
    /// A selector or window picker is on screen, or its capture is in flight.
    static BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The one selector slot, held from the request until the answer.
///
/// Released on drop, so every path out of a selector (an answer, a cancel,
/// a capture that failed) gives it back without having to remember to.
pub struct Claim(());

impl Drop for Claim {
    fn drop(&mut self) {
        BUSY.with(|b| b.set(false));
    }
}

/// Take the selector slot, or `None` when a selector already has it.
pub fn claim() -> Option<Claim> {
    BUSY.with(|b| (!b.replace(true)).then_some(Claim(())))
}

/// Wire the card buttons up. Called once, at startup, alongside the store.
pub fn install(app: &gtk4::Application, store: &StoreRef) {
    let app = app.clone();
    let store_for_actions = store.clone();
    store
        .borrow()
        .connect_action(move |id, key| {
            let Some(path) = CARDS.with(|c| c.borrow().paths.get(&id).cloned()) else {
                return; // someone else's notification
            };
            match key {
                "open" => deliver::open(&path),
                "delete" => deliver::delete(&path),
                "annotate" => match deliver::load_png(&path) {
                    Ok(image) => {
                        let store = store_for_actions.clone();
                        // The annotated version is a new shot, not an edit of
                        // the old one: the original file stays where it is,
                        // which is the only behaviour that cannot lose work.
                        annotate::open(&app, image, move |edited| {
                            keep(&store, edited);
                        });
                    }
                    Err(e) => log::warn!("screenshot: {e}"),
                },
                _ => {}
            }
        })
        .forever();
}

/// Take a shot or start a recording.
///
/// During a recording every request stops it instead. A selector opened then
/// would be recorded into the video, and "press it again to stop" is the
/// shortest way out of a recording there is.
pub fn take(app: &gtk4::Application, store: &StoreRef, shot: Shot) {
    if record::is_recording() {
        record::stop();
        return;
    }

    let store = store.clone();
    let app_for_editor = app.clone();
    if shot == Shot::Window {
        window::pick(app, move |image| {
            let Some(image) = image else { return };
            if swaypplet_model::store::current().capture().annotate {
                keep(&store, image.clone());
                let store = store.clone();
                annotate::open(&app_for_editor, image, move |edited| {
                    keep(&store, edited);
                });
            } else {
                keep(&store, image);
            }
        });
        return;
    }
    let mode = match shot {
        Shot::Pick => select::Mode::Pick,
        Shot::Record => select::Mode::Record,
        _ => select::Mode::Region,
    };

    // `Screen` still goes through the selector: it is what holds the frozen
    // image, and Enter on it is one keystroke. Skipping it would mean a
    // second capture path that could disagree with the first.
    select::shot(app, mode, move |selection| {
        let Some(selection) = selection else {
            return;
        };
        // The mode the selector ended in, not the one it opened in: Tab
        // switches between a shot and a recording on the way.
        match selection.mode {
            select::Mode::Pick => pick(&store, &selection),
            select::Mode::Record => record::start(&store, &selection),
            select::Mode::Region => {
                // The Capture group's "annotate every shot": the editor
                // opens on the shot just kept, and what it produces is a
                // second shot. Kept first, so a closed editor loses nothing.
                if swaypplet_model::store::current().capture().annotate {
                    keep(&store, selection.image.clone());
                    let store = store.clone();
                    annotate::open(&app_for_editor, selection.image, move |edited| {
                        keep(&store, edited);
                    });
                } else {
                    keep(&store, selection.image);
                }
            }
        }
    });
}

/// Save, copy, and post the card — remembering which file the card is for.
fn keep(store: &StoreRef, image: capture::Image) {
    deliver::finish(store, image, |id, path| {
        if let Some(path) = path {
            CARDS.with(|c| c.borrow_mut().remember(id, path));
        }
    });
}

/// A picked colour goes to the clipboard as `#rrggbb` and says so.
///
/// Text, not an image: a colour is a value you paste into a stylesheet, and
/// hyprpicker's `-a` flag existed to say exactly that.
fn pick(store: &StoreRef, selection: &select::Selection) {
    let Some((r, g, b)) = selection.image.pixel(0, 0) else {
        return;
    };
    let hex = format!("#{r:02x}{g:02x}{b:02x}");

    if let Some(display) = gtk4::gdk::Display::default() {
        use gtk4::prelude::DisplayExt;
        display.clipboard().set_text(&hex);
    }

    swaypplet_notifyd::store::store_add(
        store,
        swaypplet_notifyd::Notification {
            app_name: "Colour picker".into(),
            summary: hex.clone(),
            body: format!("rgb({r}, {g}, {b}) — copied"),
            expire_timeout: 5000,
            ..Default::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_shot_is_a_region() {
        assert!(Shot::parse(None) == Shot::Region);
        assert!(Shot::parse(Some("region")) == Shot::Region);
        assert!(Shot::parse(Some("nonsense")) == Shot::Region);
    }

    #[test]
    fn screen_and_pick_are_named() {
        assert!(Shot::parse(Some("screen")) == Shot::Screen);
        assert!(Shot::parse(Some("output")) == Shot::Screen);
        assert!(Shot::parse(Some("pick")) == Shot::Pick);
        assert!(Shot::parse(Some("colour")) == Shot::Pick);
    }

    #[test]
    fn a_second_selector_cannot_open_over_the_first() {
        let first = claim();
        assert!(first.is_some());
        assert!(claim().is_none(), "nested selector refused");
        drop(first);
        assert!(claim().is_some(), "free again once the first answered");
    }

    #[test]
    fn the_card_map_forgets_the_oldest_first() {
        let mut cards = Cards::default();
        for id in 0..(REMEMBERED as u32 + 2) {
            cards.remember(id, PathBuf::from(format!("/tmp/{id}.png")));
        }
        assert_eq!(cards.paths.len(), REMEMBERED);
        assert!(!cards.paths.contains_key(&0), "oldest evicted");
        assert!(
            cards.paths.contains_key(&(REMEMBERED as u32 + 1)),
            "newest kept"
        );
    }
}
