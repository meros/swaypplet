//! Pins mark: where pinned workspaces live in the bar (`jump/pin.rs`).
//!
//! A dim pin glyph in the right cluster while anything is pinned, with the
//! count beside it from two up; zero width when nothing is. Filled while the
//! pins float on screen, hollow while they are tucked into the bar. It
//! reveals at the structural 200 ms when the first pin lands and leaves the
//! same way with the last (BAR_VISION P2: motion at onset only; P10: the
//! last unpin is its stand-down).
//!
//! A click opens the read-layer popover (`popover.rs`): every pin, live,
//! with a button to go there, one to move it to a place of its own
//! (`jump/spot.rs`), one to let a moved pin follow focus again, one to
//! unpin, and a tuck that takes the
//! floating pins away without unpinning anything. Everything is a button,
//! so nothing needs a pointer to dwell (P8). The pictures stream only while
//! the popover is open.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use super::popover;
use swaypplet_jump::jump::{card, card::Live};
use swaypplet_jump::jump::{feed, pin};
use swaypplet_ui::ui;

const PIN: &str = "\u{f0403}";
const PIN_OUTLINE: &str = "\u{f0931}";

/// A pin's picture in the popover, 16:10.
const ROW_W: i32 = 192;
const ROW_H: i32 = 120;
/// Enough to read as live in a popover that is open for a glance.
const ROW_FPS: u32 = 15;

/// The mark's parts. The revealer owns it, through a handler of its own;
/// everything else holds it weakly, and it holds the revealer and the mark
/// weakly, since the handlers that reach it live on the mark and its card.
struct Ui {
    revealer: glib::WeakRef<gtk4::Revealer>,
    glyph: gtk4::Label,
    count: gtk4::Label,
    btn: glib::WeakRef<gtk4::Button>,
    pop: gtk4::Popover,
    body: gtk4::Box,
    live: Rc<RefCell<Live>>,
    feed: RefCell<Option<feed::Feed>>,
}

pub fn build() -> gtk4::Widget {
    let glyph = gtk4::Label::new(Some(PIN));
    let count = gtk4::Label::new(None);
    ui::set_text_style(&count, ui::Text::Caption, ui::Tone::Fg);
    let inner = ui::hbox(1);
    inner.append(&glyph);
    inner.append(&count);
    // Dim and achromatic like the media mark; a level lower still while the
    // pins are tucked.
    let btn = ui::mark(&inner, false);
    btn.add_css_class("bar-pinmark");
    btn.set_tooltip_text(Some("Pinned workspaces"));
    let revealer = swaypplet_ui::ui::revealer(
        gtk4::RevealerTransitionType::SlideLeft,
        swaypplet_tokens::motion::EXPAND,
    );
    revealer.set_child(Some(&btn));

    let (pop, body) = popover::chassis(&btn);
    let ui = Rc::new(Ui {
        revealer: revealer.downgrade(),
        glyph,
        count,
        btn: btn.downgrade(),
        pop: pop.clone(),
        body,
        live: Rc::default(),
        feed: RefCell::new(None),
    });

    {
        let ui = ui.clone();
        revealer.connect_destroy(move |_| {
            let _ = &ui;
        });
    }
    {
        let ui = Rc::downgrade(&ui);
        btn.connect_clicked(move |_| {
            if let Some(ui) = ui.upgrade() {
                fill(&ui);
                ui.pop.popup();
            }
        });
    }
    {
        let ui = Rc::downgrade(&ui);
        pop.connect_closed(move |_| {
            if let Some(ui) = ui.upgrade() {
                ui.feed.replace(None);
            }
        });
    }

    // Tied to the mark; weak, as the mark owns the state.
    let weak = Rc::downgrade(&ui);
    pin::watch(&revealer, move |_| {
        if let Some(ui) = weak.upgrade() {
            update(&ui);
            if ui.pop.is_visible() {
                fill(&ui);
            }
        }
    });
    update(&ui);

    // Harness hook: the nested session in dev/render.sh has no pointer, so
    // `SWAYPPLET_PINS_OPEN=1` opens the popover on its own once pins exist,
    // down the same path a click takes.
    if std::env::var("SWAYPPLET_PINS_OPEN").is_ok_and(|v| !v.is_empty()) {
        let weak = Rc::downgrade(&ui);
        let opened = std::cell::Cell::new(false);
        pin::watch(&revealer, move |_| {
            let Some(ui) = weak.upgrade() else { return };
            if opened.get() || pin::pinned().is_empty() {
                return;
            }
            opened.set(true);
            // After the mark has revealed, so the popover has a parent on
            // screen.
            glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
                fill(&ui);
                ui.pop.popup();
            });
        });
    }
    revealer.upcast()
}

/// The mark: shown while anything is pinned, filled or hollow, and a count.
fn update(ui: &Ui) {
    let (Some(revealer), Some(btn)) = (ui.revealer.upgrade(), ui.btn.upgrade()) else {
        return;
    };
    let pinned = pin::pinned();
    revealer.set_reveal_child(!pinned.is_empty());
    let tucked = pin::tucked();
    ui.glyph.set_label(if tucked { PIN_OUTLINE } else { PIN });
    ui::set_quiet(&btn, tucked);
    ui.count.set_visible(pinned.len() > 1);
    ui.count.set_label(&pinned.len().to_string());
}

/// Build the popover's rows from the tree, and start their pictures.
fn fill(ui: &Rc<Ui>) {
    let names = pin::pinned();
    let ui = ui.clone();
    swaypplet_base_core::spawn::spawn_work(
        move || {
            let tree = swaypplet_base_core::sway::ipc::connect()
                .ok()?
                .get_tree()
                .ok()?;
            Some(
                names
                    .into_iter()
                    .map(|n| {
                        let s = swaypplet_jump::jump::scene::scene(&tree, &n);
                        (n, s)
                    })
                    .collect::<Vec<_>>(),
            )
        },
        move |scenes| {
            let Some(scenes) = scenes else { return };
            rows(&ui, &scenes);
        },
    );
}

fn rows(ui: &Rc<Ui>, scenes: &[(String, Option<swaypplet_jump::jump::scene::Scene>)]) {
    let Some(btn) = ui.btn.upgrade() else {
        return;
    };
    ui::clear_children(&ui.body);
    ui.body.append(&popover::title("PINNED"));

    *ui.live.borrow_mut() = Live::default();
    for (name, scene) in scenes {
        let row = ui::hbox(3);
        row.add_css_class("bar-pinned-row");
        let picture = card::preview(
            scene.as_ref(),
            ROW_W,
            ROW_H,
            card::device_scale(&btn),
            card::Corners::Mark,
            &mut ui.live.borrow_mut(),
        );
        row.append(&picture);

        let side = ui::vbox(3);
        side.set_valign(gtk4::Align::Center);
        let label = ui::text(
            &swaypplet_base_core::sway::workspace::label_for_name(name),
            ui::Text::Body,
            ui::Tone::Fg,
        );
        swaypplet_ui::ui::set_weight(&label, swaypplet_ui::ui::Weight::Strong);
        side.append(&label);
        let go = ui::button_with(
            ui::Face::Label("Go there"),
            ui::Kind::Secondary,
            ui::Size::Small,
        );
        let shift = ui::button_with(
            ui::Face::Label("Move"),
            ui::Kind::Secondary,
            ui::Size::Small,
        );
        let fixed = pin::handle().is_some_and(|p| p.is_fixed(name));
        let follow = fixed.then(|| {
            ui::button_with(
                ui::Face::Label("Follow focus"),
                ui::Kind::Secondary,
                ui::Size::Small,
            )
        });
        let unpin = ui::button_with(
            ui::Face::Label("Unpin"),
            ui::Kind::Secondary,
            ui::Size::Small,
        );
        let mut actions = vec![(&go, "go"), (&shift, "move")];
        if let Some(follow) = &follow {
            actions.push((follow, "follow"));
        }
        actions.push((&unpin, "unpin"));
        for (b, action) in actions {
            let name = name.clone();
            b.connect_clicked(move |b| {
                let Some(pins) = pin::handle() else { return };
                match action {
                    "go" => {
                        popover::close_card(b);
                        pins.go(&name);
                    }
                    // The sheet covers every screen: the popover goes first.
                    "move" => {
                        popover::close_card(b);
                        pins.move_pin(&name);
                    }
                    "follow" => pins.follow_focus(&name),
                    _ => pins.unpin(&name),
                }
            });
            side.append(b);
        }
        row.append(&side);
        ui.body.append(&row);
    }

    let tucked = pin::tucked();
    let tuck = ui::button_with(
        ui::Face::Label(if tucked {
            "Show pins on screen"
        } else {
            "Tuck pins into the bar"
        }),
        ui::Kind::Secondary,
        ui::Size::Small,
    );
    tuck.connect_clicked(move |_| {
        if let Some(pins) = pin::handle() {
            pins.set_tucked(!tucked);
        }
    });
    ui.body.append(&tuck);

    let wants = ui.live.borrow().wants(None, card::device_scale(&btn));
    ui.feed.replace(None);
    ui.feed.replace(feed::subscribe(wants, ROW_FPS, &ui.live));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bar is built again when its output comes back: the dropped bar's
    /// pin mark, popover and all, must be freed.
    #[test]
    fn a_dropped_pin_mark_is_freed() {
        swaypplet_ui::gtk_test::run("pin mark freed", || {
            swaypplet_ui::gtk_test::assert_freed("pin mark", build());
        });
    }
}
