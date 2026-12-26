//! The card: what may be shared on the left, a large live picture of the
//! selected one on the right.
//!
//! One thing is captured at a time, the one selected, so a list of twenty
//! windows costs what a list of one does. The capture starts once the card
//! is on its output and ends with it.
//!
//! The screen the card opens on cannot be captured with the card up: the
//! card would be in its own picture, and each frame would be cause for the
//! next. One frame of it is taken just before the card opens, and its live
//! windows are laid over that at their places (`jump::card::desktop`).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{gdk, glib};

use posture_base_core::locked;
use posture_base_core::service::Subscription;
use posture_jump::jump::card::{self, Corners, Live};
use posture_jump::jump::live::{self, Stream, Want};
use posture_jump::jump::scene::{Scene, Window};
use posture_screenshot::screenshot::{capture, deliver};
use posture_ui::shell::{KeyboardMode, Namespace, Surface, layer};
use posture_ui::ui;
use posture_ui::window_view;

use crate::choice::{Choice, Item};
use crate::facts::{self, Apps, Facts, Here, Snapshot};
use crate::offer::Source;

/// How long the compositor and the desktop files may take before the card
/// opens with what the portal said alone.
const READ: Duration = Duration::from_millis(1000);
/// How long the frame of the card's own screen may take before the card
/// opens without it.
const STILL: Duration = Duration::from_millis(350);
/// How long the slower way to that frame may take after the first one gave
/// none.
const COPY: Duration = Duration::from_millis(700);
/// Keys and clicks are not an answer until the card has been up this long:
/// an Enter meant for the page that asked must not share the first screen.
const ARM: Duration = Duration::from_millis(500);
/// A held arrow key passes items faster than a capture starts.
const REST: Duration = Duration::from_millis(70);
/// How often the open windows are looked at for one that closed.
const LOOK: Duration = Duration::from_millis(600);

/// The list's width and the picture's widest, in layout pixels.
const LIST_W: i32 = 372;
const STAGE_W: i32 = 640;
const STAGE_MIN: i32 = 280;
/// What the card needs beside the picture's height: gutters, title, words,
/// buttons.
const CHROME_H: i32 = 300;

type Done = Box<dyn FnOnce(Option<usize>)>;

/// A chooser from the request to the answer, whether or not its card is up
/// yet.
pub struct Chooser {
    sources: Vec<Source>,
    /// What was picked a moment ago: the card opens on it.
    before: Option<usize>,
    /// Taken by the answer; later ones are not given.
    done: RefCell<Option<Done>>,
    card: RefCell<Option<Rc<Card>>>,
    lock: RefCell<Option<Subscription>>,
}

/// Open a chooser over `sources`. `shown` runs when it is on screen, and
/// `done` once: with the index of the picked source, or `None` for no.
pub fn open(
    app: &gtk4::Application,
    sources: Vec<Source>,
    before: Option<usize>,
    shown: impl FnOnce() + 'static,
    done: impl FnOnce(Option<usize>) + 'static,
) -> Rc<Chooser> {
    let chooser = Rc::new(Chooser {
        sources,
        before,
        done: RefCell::new(Some(Box::new(done))),
        card: RefCell::new(None),
        lock: RefCell::new(None),
    });
    if locked::is_locked() {
        log::info!("share: the session is locked; answered no");
        chooser.finish(None);
        return chooser;
    }
    // A lock that comes while it is up answers no.
    let weak = Rc::downgrade(&chooser);
    chooser.lock.replace(Some(locked::subscribe(move || {
        if locked::is_locked()
            && let Some(c) = weak.upgrade()
        {
            c.finish(None);
        }
    })));
    glib::spawn_future_local(present(chooser.clone(), app.clone(), Box::new(shown)));
    chooser
}

impl Chooser {
    /// Answer, once, and take the card and its captures away.
    pub fn finish(&self, answer: Option<usize>) {
        let Some(done) = self.done.borrow_mut().take() else {
            return;
        };
        let card = self.card.borrow_mut().take();
        if let Some(card) = card {
            card.close();
        }
        self.lock.replace(None);
        done(answer);
    }

    fn over(&self) -> bool {
        self.done.borrow().is_none()
    }
}

async fn present(chooser: Rc<Chooser>, app: gtk4::Application, shown: Box<dyn FnOnce()>) {
    let started = Instant::now();
    let snapshot = {
        let (tx, rx) = async_channel::bounded::<Snapshot>(1);
        let sources = chooser.sources.clone();
        posture_base_core::spawn::spawn_work(
            move || facts::read(&sources),
            move |s| {
                let _ = tx.try_send(s);
            },
        );
        match glib::future_with_timeout(READ, rx.recv()).await {
            Ok(Ok(s)) => s,
            _ => {
                log::warn!("share: the compositor did not answer; shown by the portal's words");
                facts::snapshot(&chooser.sources, None, &[], &Apps::new())
            }
        }
    };
    let read = started.elapsed();
    if chooser.over() {
        return;
    }
    let Snapshot {
        mut facts,
        here,
        private,
    } = snapshot;
    for f in &mut facts {
        if let Some(key) = &f.key {
            f.title = posture_devices::display_name(Some(key), &f.title);
        }
        f.title = one_line(&f.title);
    }
    let monitor = here
        .as_ref()
        .and_then(|h| layer::monitor_by_connector(&h.connector));
    let room = monitor.as_ref().map_or((1440, 900), |m| {
        let g = m.geometry();
        (g.width(), g.height())
    });
    let stage = stage_size(room);

    let own_screen = here.as_ref().filter(|h| {
        chooser
            .sources
            .iter()
            .any(|s| matches!(s, Source::Screen { connector, .. } if *connector == h.connector))
    });
    let still = match own_screen {
        Some(h) => {
            let scale = monitor.as_ref().map_or(1.0, |m| m.scale());
            still_of(h, stage, scale).await
        }
        None => None,
    };
    if chooser.over() {
        return;
    }

    let card = Card::build(&chooser, facts, (here, private), still, stage, room);
    let surface = Surface::builder(&app, Namespace::Launcher)
        .fill()
        .keyboard(KeyboardMode::Exclusive)
        .card(ui::Card::Floating)
        .monitor(monitor.as_ref())
        .build();
    card.mount(&chooser, surface);
    chooser.card.replace(Some(card.clone()));
    card.show();
    shown();
    log::info!(
        "share: {} offered, up in {} ms (read in {})",
        chooser.sources.len(),
        started.elapsed().as_millis(),
        read.as_millis()
    );
}

/// The picture's box on a screen of `room`: 16:10, and smaller where the
/// card would not fit.
fn stage_size((w, h): (i32, i32)) -> (i32, i32) {
    let widest = (w - LIST_W - 160).min((h - CHROME_H - 40) * 16 / 10);
    let sw = widest.clamp(STAGE_MIN, STAGE_W);
    (sw, sw * 10 / 16)
}

/// The screen's picture inside the stage, in its own shape.
fn fit((w, h): (i32, i32), (bw, bh): (i32, i32)) -> (i32, i32) {
    let (s, _, _) = posture_jump::jump::scene::fit(w, h, bw, bh);
    (
        ((f64::from(w) * s).floor() as i32).max(1),
        ((f64::from(h) * s).floor() as i32).max(1),
    )
}

/// One frame of the screen the card is about to open on. Without it the
/// picture is only the windows, on a bare ground where the wallpaper and the
/// bar are.
async fn still_of(here: &Here, stage: (i32, i32), scale: f64) -> Option<gdk::Texture> {
    let (w, h) = fit((here.rect.2, here.rect.3), stage);
    let device = |v: i32| (f64::from(v) * scale).ceil() as u32;
    let (tx, rx) = async_channel::unbounded();
    let _stream = Stream::start_wants(
        vec![Want {
            id: live::output_id(&here.connector),
            crop: None,
            size: (device(w), device(h)),
        }],
        tx,
    );
    match glib::future_with_timeout(STILL, rx.recv()).await {
        Ok(Ok(frame)) => {
            if let Some((_, texture)) = card::texture(frame) {
                return Some(texture);
            }
        }
        _ => log::info!("share: no live frame of {} in time", here.connector),
    }
    // The live way needs a graphics card with 3D. A copy in memory, as a
    // screenshot is one, needs none.
    let (tx, rx) = async_channel::bounded(1);
    let connector = here.connector.clone();
    posture_base_core::spawn::spawn_work(
        move || capture::output(&connector),
        move |image| {
            let _ = tx.try_send(image);
        },
    );
    match glib::future_with_timeout(COPY, rx.recv()).await {
        Ok(Ok(Ok(image))) => Some(deliver::texture(&image).upcast()),
        Ok(Ok(Err(e))) => {
            log::info!("share: no copy of {}: {e}", here.connector);
            None
        }
        _ => {
            log::info!("share: no copy of {} in time", here.connector);
            None
        }
    }
}

/// A title on one line: what is between its words is a space, whatever the
/// window put there.
fn one_line(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

struct Row {
    root: gtk4::Box,
    title: gtk4::Label,
    note: gtk4::Label,
}

impl Row {
    /// Bring its line and its look up to what is known of it.
    fn say(&self, f: &Facts) {
        self.note.set_label(f.note());
        self.note.set_visible(!f.note().is_empty());
        self.root.set_sensitive(!f.private);
    }
}

struct Card {
    surface: RefCell<Option<Surface>>,
    view: gtk4::Box,
    entry: gtk4::SearchEntry,
    list: gtk4::Box,
    scroller: gtk4::ScrolledWindow,
    rows: Vec<Row>,
    /// "Screens" and "Windows", hidden with their last row.
    heads: [gtk4::Label; 2],
    note: gtk4::Label,
    stage: gtk4::Box,
    title: gtk4::Label,
    detail: gtk4::Label,
    share: gtk4::Button,
    cancel: gtk4::Button,

    sources: Vec<Source>,
    facts: RefCell<Vec<Facts>>,
    here: Option<Here>,
    /// Every private window: a share of a screen covers it.
    private: RefCell<HashSet<String>>,
    still: Option<gdk::Texture>,
    stage_size: (i32, i32),
    choice: RefCell<Choice>,

    stream: RefCell<Option<Stream>>,
    /// The windows of the picture on the stage that the compositor draws
    /// itself; then nothing is captured.
    views: RefCell<Vec<window_view::View>>,
    /// The last frame of everything seen, so going back to an item shows it
    /// at once. Large, so it goes with the card.
    seen: Rc<RefCell<HashMap<String, gdk::Texture>>>,
    /// Counts what was put on the stage: a capture asked for starts only if
    /// nothing else was since.
    turn: Cell<u64>,
    up_since: Cell<Option<Instant>>,
    looking: Cell<bool>,
    watch: RefCell<Option<glib::SourceId>>,
}

impl Card {
    fn build(
        chooser: &Rc<Chooser>,
        facts: Vec<Facts>,
        (here, private): (Option<Here>, HashSet<String>),
        still: Option<gdk::Texture>,
        stage_size: (i32, i32),
        room: (i32, i32),
    ) -> Rc<Card> {
        let screens = facts.iter().any(|f| f.screen);
        let windows = facts.iter().any(|f| !f.screen);
        let (what, ask) = match (screens, windows) {
            (true, false) => (
                "Share a screen",
                "An app is asking to see one of your screens.",
            ),
            (false, true) => (
                "Share a window",
                "An app is asking to see one of your windows.",
            ),
            _ => (
                "Share a screen or a window",
                "An app is asking to see a screen or a window.",
            ),
        };

        let before = (chooser.before).filter(|i| facts.get(*i).is_some_and(|f| !f.private));
        let ask = match before {
            Some(_) => format!("{ask} What you picked last is selected."),
            None => ask.to_string(),
        };

        let head = ui::vbox(0);
        head.add_css_class("share-head");
        head.append(&ui::text(what, ui::Text::TitleSm, ui::Tone::Fg));
        head.append(&ui::text(&ask, ui::Text::Label, ui::Tone::Muted));

        let entry = gtk4::SearchEntry::builder()
            .hexpand(true)
            .search_delay(0)
            .build();
        ui::entry::adopt(&entry, ui::FieldSize::Normal);

        let list = ui::vbox(0);
        let heads = [
            ui::overline("Screens", ui::Tone::Muted),
            ui::overline("Windows", ui::Tone::Muted),
        ];
        let rows: Vec<Row> = facts.iter().map(row).collect();
        for (screen, head) in [(true, &heads[0]), (false, &heads[1])] {
            head.add_css_class("share-group");
            list.append(head);
            for (row, _) in rows.iter().zip(&facts).filter(|(_, f)| f.screen == screen) {
                list.append(&row.root);
            }
        }
        let note = ui::text("", ui::Text::Body, ui::Tone::Faint);
        note.add_css_class("share-note");
        note.set_wrap(true);
        list.append(&note);
        let scroller = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();

        let left = ui::vbox(3);
        left.set_size_request(LIST_W.min(room.0 / 2), -1);
        left.append(&entry);
        left.append(&ui::scroll_fade(&scroller));

        // Its own ground, so a tall window or none leaves no hole in the card.
        let stage = ui::group(0);
        stage.set_size_request(stage_size.0, stage_size.1);
        let title = ui::text("", ui::Text::Body, ui::Tone::Fg);
        ui::set_weight(&title, ui::Weight::Strong);
        title.set_wrap(true);
        title.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        title.set_lines(2);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title.set_max_width_chars(1);
        title.set_hexpand(true);
        let detail = ui::text("", ui::Text::Label, ui::Tone::Muted);
        detail.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        let words = ui::vbox(0);
        words.add_css_class("share-words");
        words.append(&title);
        words.append(&detail);

        let cancel = ui::button("Cancel", ui::Kind::Secondary);
        let share = ui::button("Share", ui::Kind::Primary);
        // The field keeps the keyboard: typing filters wherever one clicked.
        for b in [&cancel, &share] {
            b.set_focusable(false);
        }
        let foot = ui::hbox(3);
        foot.set_halign(gtk4::Align::End);
        foot.append(&cancel);
        foot.append(&share);

        let right = ui::vbox(3);
        right.append(&stage);
        right.append(&words);
        let gap = ui::vbox(0);
        gap.set_vexpand(true);
        right.append(&gap);
        right.append(&foot);

        let body = ui::hbox(4);
        body.append(&left);
        body.append(&right);
        let view = ui::vbox(4);
        view.append(&head);
        view.append(&body);

        let items = facts
            .iter()
            .map(|f| Item {
                words: words_of(f),
                gone: false,
                private: f.private,
            })
            .collect();
        let mut choice = Choice::new(items);
        if let Some(i) = before {
            choice.select(i);
        }
        let card = Rc::new(Card {
            surface: RefCell::new(None),
            view,
            entry,
            list,
            scroller,
            rows,
            heads,
            note,
            stage,
            title,
            detail,
            share,
            cancel,
            sources: chooser.sources.clone(),
            facts: RefCell::new(facts),
            here,
            private: RefCell::new(private),
            still,
            stage_size,
            choice: RefCell::new(choice),
            stream: RefCell::new(None),
            views: RefCell::default(),
            seen: Rc::default(),
            turn: Cell::new(0),
            up_since: Cell::new(None),
            looking: Cell::new(false),
            watch: RefCell::new(None),
        });

        let weak = Rc::downgrade(&card);
        card.entry.connect_search_changed(move |entry| {
            if let Some(card) = weak.upgrade() {
                card.filter(&entry.text());
            }
        });
        for (i, row) in card.rows.iter().enumerate() {
            let click = gtk4::GestureClick::new();
            let (card, chooser) = (Rc::downgrade(&card), Rc::downgrade(chooser));
            click.connect_released(move |_, presses, _, _| {
                let (Some(card), Some(chooser)) = (card.upgrade(), chooser.upgrade()) else {
                    return;
                };
                card.select(i);
                if presses >= 2 {
                    card.accept(&chooser);
                }
            });
            row.root.add_controller(click);
        }
        let (weak, answer) = (Rc::downgrade(&card), Rc::downgrade(chooser));
        card.share.connect_clicked(move |_| {
            if let (Some(card), Some(chooser)) = (weak.upgrade(), answer.upgrade()) {
                card.accept(&chooser);
            }
        });
        let answer = Rc::downgrade(chooser);
        card.cancel.connect_clicked(move |_| {
            if let Some(chooser) = answer.upgrade() {
                chooser.finish(None);
            }
        });
        card
    }

    /// Put the card on its surface, with the keys and the way out.
    fn mount(self: &Rc<Self>, chooser: &Rc<Chooser>, surface: Surface) {
        surface.root().set_hexpand(true);
        surface.root().set_vexpand(true);
        let glass = surface.card();
        glass.set_halign(gtk4::Align::Center);
        glass.set_valign(gtk4::Align::Center);
        glass.set_vexpand(true);
        glass.add_css_class("share-card");
        glass.append(&self.view);
        surface.set_content(&self.view);

        let answer = Rc::downgrade(chooser);
        surface.connect_backdrop_click(move || {
            if let Some(chooser) = answer.upgrade() {
                chooser.finish(None);
            }
        });

        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let (weak, answer) = (Rc::downgrade(self), Rc::downgrade(chooser));
        keys.connect_key_pressed(move |_, key, _, _| {
            let (Some(card), Some(chooser)) = (weak.upgrade(), answer.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            match key {
                gdk::Key::Escape => chooser.finish(None),
                gdk::Key::Down | gdk::Key::Tab => card.step(1),
                gdk::Key::Up | gdk::Key::ISO_Left_Tab => card.step(-1),
                gdk::Key::Return | gdk::Key::KP_Enter => card.accept(&chooser),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        surface.window().add_controller(keys);
        // Closed from outside (its output went, the compositor did): a no.
        let answer = Rc::downgrade(chooser);
        surface.window().connect_close_request(move |_| {
            if let Some(chooser) = answer.upgrade() {
                chooser.finish(None);
            }
            glib::Propagation::Proceed
        });
        self.surface.replace(Some(surface));
    }

    fn show(self: &Rc<Self>) {
        self.refresh();
        if let Some(surface) = &*self.surface.borrow() {
            surface.show();
            surface.window().present();
        }
        self.entry.grab_focus();
        self.up_since.set(Some(Instant::now()));
        self.stage_selected(Duration::ZERO);

        let weak = Rc::downgrade(self);
        self.watch
            .replace(Some(glib::timeout_add_local(LOOK, move || {
                match weak.upgrade() {
                    Some(card) => {
                        card.look();
                        glib::ControlFlow::Continue
                    }
                    None => glib::ControlFlow::Break,
                }
            })));
    }

    fn close(&self) {
        self.turn.set(self.turn.get() + 1);
        self.stream.replace(None);
        self.views.take();
        self.seen.borrow_mut().clear();
        if let Some(watch) = self.watch.take() {
            watch.remove();
        }
        // Taken before it drops: the surface's own handlers hold the card.
        let surface = self.surface.borrow_mut().take();
        drop(surface);
    }

    // ── The list ────────────────────────────────────────────────────────

    fn filter(self: &Rc<Self>, query: &str) {
        // The field also says so when it is first shown.
        if self.choice.borrow().query() == query {
            return;
        }
        self.choice.borrow_mut().filter(query);
        self.refresh();
        self.stage_selected(REST);
    }

    fn step(self: &Rc<Self>, delta: i32) {
        self.choice.borrow_mut().step(delta);
        self.refresh();
        self.stage_selected(REST);
    }

    fn select(self: &Rc<Self>, item: usize) {
        if self.choice.borrow().selected() == Some(item) {
            return;
        }
        self.choice.borrow_mut().select(item);
        self.refresh();
        self.stage_selected(Duration::ZERO);
    }

    /// Answer with the selected item, or stay when there is none.
    fn accept(self: &Rc<Self>, chooser: &Rc<Chooser>) {
        // Enter can come before the field says its text changed.
        self.filter(&self.entry.text());
        if self.up_since.get().is_none_or(|t| t.elapsed() < ARM) || locked::is_locked() {
            return;
        }
        let selected = self.choice.borrow().selected();
        if let Some(item) = selected {
            chooser.finish(Some(item));
        }
    }

    /// Draw the list as the choice has it.
    fn refresh(&self) {
        let choice = self.choice.borrow();
        let facts = self.facts.borrow();
        let mut shown = [false; 2];
        for (i, row) in self.rows.iter().enumerate() {
            let visible = choice.visible().contains(&i);
            row.root.set_visible(visible);
            ui::set_selected(&row.root, choice.selected() == Some(i));
            shown[usize::from(!facts[i].screen)] |= visible;
        }
        for (head, shown) in self.heads.iter().zip(shown) {
            head.set_visible(shown);
        }
        self.note.set_visible(choice.visible().is_empty());
        self.note.set_label(if choice.query().trim().is_empty() {
            "There is nothing to share."
        } else {
            "No match. Enter shares nothing."
        });
        if let Some(selected) = choice.selected() {
            let first = choice.visible().first() == Some(&selected);
            self.reveal(selected, first);
        }
    }

    /// Scroll the list so `item` is in it; the first one brings its heading.
    fn reveal(&self, item: usize, first: bool) {
        let adj = self.scroller.vadjustment();
        if first {
            adj.set_value(0.0);
            return;
        }
        let Some(b) = self.rows[item].root.compute_bounds(&self.list) else {
            return;
        };
        let fade = f64::from(ui::SCROLL_FADE);
        adj.clamp_page(
            (f64::from(b.y()) - fade).max(0.0),
            f64::from(b.y() + b.height()) + fade,
        );
    }

    /// See which windows closed or changed title. Off the main thread, one
    /// look at a time.
    fn look(self: &Rc<Self>) {
        if self.looking.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        posture_base_core::spawn::spawn_work(
            || {
                let (tree, private) = facts::tree()?;
                Some((facts::titles(&tree), private))
            },
            move |now| {
                let Some(card) = weak.upgrade() else { return };
                card.looking.set(false);
                if let Some((titles, private)) = now {
                    card.follow(&titles, private);
                }
            },
        );
    }

    /// Bring the list up to the windows open now, by identifier.
    fn follow(self: &Rc<Self>, titles: &HashMap<String, String>, private: HashSet<String>) {
        let mut closed = false;
        let mut turned = false;
        let selected = self.choice.borrow().selected();
        for (i, source) in self.sources.iter().enumerate() {
            let Source::Window { id, .. } = source else {
                continue;
            };
            let mut facts = self.facts.borrow_mut();
            let mut choice = self.choice.borrow_mut();
            // Opened before the compositor answered: found now, if it is there.
            facts[i].found |= titles.contains_key(id);
            if !facts[i].found || !choice.is_open(i) {
                continue;
            }
            let Some(title) = titles.get(id) else {
                choice.close(i);
                closed = true;
                continue;
            };
            if facts[i].private != private.contains(id) {
                facts[i].private = !facts[i].private;
                self.rows[i].say(&facts[i]);
                choice.set_private(i, facts[i].private);
                choice.reword(i, words_of(&facts[i]));
                turned = true;
            }
            let title = one_line(title);
            if !title.is_empty() && title != facts[i].title {
                self.rows[i].title.set_label(&title);
                self.rows[i].root.set_tooltip_text(Some(&title));
                if selected == Some(i) {
                    self.title.set_label(&title);
                }
                facts[i].title = title;
                choice.reword(i, words_of(&facts[i]));
            }
        }
        let covers = self.private.replace(private.clone()) != private;
        if closed || turned {
            self.refresh();
        }
        let now = self.choice.borrow().selected();
        match selected {
            Some(was) if now.is_none() => {
                self.stage_selected(Duration::ZERO);
                self.title.set_label(if self.choice.borrow().is_open(was) {
                    "That window is private now."
                } else {
                    "That window has closed."
                });
            }
            // The picture of a screen has the private windows covered.
            Some(item) if covers && self.facts.borrow()[item].screen => {
                self.stage_selected(Duration::ZERO);
            }
            _ => {}
        }
    }

    // ── The picture ─────────────────────────────────────────────────────

    /// Put the selected item on the stage, and capture it live unless
    /// another one is selected within `rest`.
    fn stage_selected(self: &Rc<Self>, rest: Duration) {
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        self.stream.replace(None);
        self.views.take();
        ui::clear_children(&self.stage);

        let selected = self.choice.borrow().selected();
        self.share.set_sensitive(selected.is_some());
        let Some(item) = selected else {
            self.title.set_label("Nothing is selected.");
            self.detail.set_label("");
            self.share.set_label("Share");
            return;
        };
        let facts = self.facts.borrow()[item].clone();
        self.title.set_label(&facts.title);
        self.title.set_tooltip_text(Some(&facts.title));
        let covers = facts.screen && !self.private.borrow().is_empty();
        self.detail.set_label(&match covers {
            true => format!("{} \u{00b7} private windows are covered", facts.detail),
            false => facts.detail.clone(),
        });
        self.share.set_label(if facts.screen {
            "Share screen"
        } else {
            "Share window"
        });

        let mut live = Live::private();
        let picture = self.picture(item, &facts, &mut live);
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        picture.set_halign(gtk4::Align::Center);
        picture.set_valign(gtk4::Align::Center);
        self.stage.append(&picture);
        for id in live.window_ids() {
            if let Some(texture) = self.seen.borrow().get(&id) {
                live.show(&id, texture);
            }
        }
        if live.window_ids().is_empty() {
            return;
        }
        if !locked::is_locked()
            && let Some(views) = live.draw_by_compositor(None)
        {
            self.views.replace(views);
            return;
        }
        let live = Rc::new(live);
        if rest.is_zero() {
            self.capture(live);
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(rest, move || {
            if let Some(card) = weak.upgrade().filter(|c| c.turn.get() == turn) {
                card.capture(live);
            }
        });
    }

    fn capture(self: &Rc<Self>, live: Rc<Live>) {
        if locked::is_locked() {
            return;
        }
        let wants = live.wants(None, self.scale());
        let (tx, rx) = async_channel::unbounded::<live::Frame>();
        self.stream.replace(Some(Stream::start_wants(wants, tx)));
        let seen = self.seen.clone();
        let (weak, turn, asked) = (Rc::downgrade(self), self.turn.get(), Instant::now());
        glib::spawn_future_local(async move {
            let mut first = true;
            while let Ok(frame) = rx.recv().await {
                // Nothing of a card that is gone or has moved on is kept.
                if weak.upgrade().is_none_or(|c| c.turn.get() != turn) {
                    break;
                }
                let id = frame.id.clone();
                if let Some(texture) = live.frame(frame) {
                    seen.borrow_mut().insert(id, texture);
                }
                if std::mem::take(&mut first) {
                    log::info!("share: live in {} ms", asked.elapsed().as_millis());
                }
            }
        });
    }

    /// Device pixels to one of GTK's where the card is.
    fn scale(&self) -> f64 {
        match &*self.surface.borrow() {
            Some(s) if s.window().is_mapped() => card::device_scale(s.window()),
            Some(s) => s.monitor().map_or(1.0, |m| m.scale()),
            None => 1.0,
        }
    }

    /// The picture of one item: its icon until a frame lands on it, and for
    /// good where the compositor captures no windows.
    fn picture(&self, item: usize, facts: &Facts, live: &mut Live) -> gtk4::Widget {
        let (sw, sh) = self.stage_size;
        let id = match &self.sources[item] {
            Source::Screen { connector, .. } => {
                if let Some(here) = self.here.as_ref().filter(|h| h.connector == *connector)
                    && let Some((w, h)) = facts.size
                {
                    return card::desktop(
                        here.scene.as_ref(),
                        here.rect,
                        fit((w, h), self.stage_size),
                        self.scale(),
                        self.still.as_ref(),
                        &self.private.borrow(),
                        live,
                    );
                }
                live::output_id(connector)
            }
            Source::Window { id, .. } => id.clone(),
        };
        // Its own shape, never larger than it is. One of unknown size gets
        // the whole stage and keeps the icon.
        let (w, h) = facts.size.unwrap_or(self.stage_size);
        let window = Window {
            id: facts.size.is_some().then_some(id),
            app: facts.icon.clone(),
            con_id: 0,
            x: 0,
            y: 0,
            w,
            h,
        };
        let scene = Scene {
            x: 0,
            y: 0,
            width: w,
            height: h,
            windows: vec![window],
        };
        let (bw, bh) = fit((w, h), (sw.min(w), sh.min(h)));
        card::preview(Some(&scene), bw, bh, self.scale(), Corners::Tile, live)
    }
}

/// What the filter finds an item by.
fn words_of(f: &Facts) -> String {
    let kind = if f.screen { "screen" } else { "window" };
    let private = if f.private { "private" } else { "" };
    format!("{} {} {kind} {private}", f.title, f.detail)
}

fn row(f: &Facts) -> Row {
    let r = ui::row(
        if f.screen { ui::icons::DISPLAY } else { "" },
        &f.title,
        f.note(),
    );
    if !f.screen {
        let image = match gio::Icon::for_string(&f.icon) {
            Ok(icon) if !f.icon.is_empty() && known(&icon) => gtk4::Image::from_gicon(&icon),
            _ => gtk4::Image::from_icon_name("application-x-executable"),
        };
        image.set_pixel_size(24);
        r.set_icon_image(&image);
    }
    r.root.add_css_class("activatable");
    r.root.set_tooltip_text(Some(&f.title));
    // The selection moves in one frame, as on every keyed card.
    ui::set_instant(&r.root, true);
    let row = Row {
        root: r.root,
        title: r.title,
        note: r.subtitle,
    };
    row.say(f);
    row
}

/// Whether the theme has this icon; a file is taken at its word.
fn known(icon: &gio::Icon) -> bool {
    match gdk::Display::default() {
        Some(d) => gtk4::IconTheme::for_display(&d).has_gicon(icon),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use posture_ui::gtk_test;

    type Answers = Rc<RefCell<Vec<Option<usize>>>>;

    /// A chooser and its card over two windows and a screen, on no surface.
    fn chooser() -> (Rc<Chooser>, Rc<Card>, Answers) {
        chooser_after(None)
    }

    fn chooser_after(before: Option<usize>) -> (Rc<Chooser>, Rc<Card>, Answers) {
        let answers = Answers::default();
        let said = answers.clone();
        let window = |id: &str| Source::Window {
            id: id.into(),
            title: String::new(),
        };
        let chooser = Rc::new(Chooser {
            sources: vec![
                Source::Screen {
                    connector: "eDP-1".into(),
                    description: String::new(),
                },
                window("p-1"),
                window("p-2"),
            ],
            before,
            done: RefCell::new(Some(Box::new(move |a| said.borrow_mut().push(a)))),
            card: RefCell::new(None),
            lock: RefCell::new(None),
        });
        // Without a size there is nothing to capture, so no connection.
        let facts = [
            ("Built-in display", true),
            ("alpha", false),
            ("beta", false),
        ]
        .map(|(title, screen)| Facts {
            screen,
            title: title.into(),
            found: !screen,
            ..Facts::default()
        })
        .to_vec();
        let card = Card::build(
            &chooser,
            facts,
            Default::default(),
            None,
            (640, 400),
            (1440, 900),
        );
        chooser.card.replace(Some(card.clone()));
        (chooser, card, answers)
    }

    /// Up long enough for an answer to count.
    fn arm(card: &Card) {
        card.up_since.set(Instant::now().checked_sub(ARM * 2));
    }

    #[test]
    fn an_enter_that_was_already_on_its_way_shares_nothing() {
        gtk_test::run("share: arming", || {
            let (chooser, card, answers) = chooser();
            card.accept(&chooser);
            card.up_since.set(Some(Instant::now()));
            card.accept(&chooser);
            assert!(answers.borrow().is_empty());
            arm(&card);
            card.accept(&chooser);
            assert_eq!(*answers.borrow(), [Some(0)]);
        });
    }

    #[test]
    fn enter_on_no_match_shares_nothing_and_stays() {
        gtk_test::run("share: no match", || {
            let (chooser, card, answers) = chooser();
            arm(&card);
            card.entry.set_text("zzz");
            card.accept(&chooser);
            assert!(answers.borrow().is_empty() && !chooser.over());
            assert!(!card.share.is_sensitive());
            card.entry.set_text("bet");
            card.accept(&chooser);
            assert_eq!(*answers.borrow(), [Some(2)]);
        });
    }

    #[test]
    fn the_selected_window_closing_leaves_nothing_to_answer() {
        gtk_test::run("share: closed window", || {
            let (chooser, card, answers) = chooser();
            arm(&card);
            card.step(1);
            // p-1 is gone, and p-2 has a new title.
            card.follow(
                &HashMap::from([("p-2".to_string(), "gamma\nray".to_string())]),
                HashSet::new(),
            );
            assert!(!card.rows[1].root.is_visible());
            assert_eq!(card.rows[2].title.label(), "gamma ray");
            card.accept(&chooser);
            assert!(answers.borrow().is_empty());
            card.step(-1);
            card.accept(&chooser);
            assert_eq!(*answers.borrow(), [Some(2)]);
        });
    }

    #[test]
    fn a_window_that_becomes_private_is_seen_and_not_shared() {
        gtk_test::run("share: private window", || {
            let (chooser, card, answers) = chooser();
            let titles = HashMap::from([
                ("p-1".to_string(), "alpha".to_string()),
                ("p-2".to_string(), "beta".to_string()),
            ]);
            arm(&card);
            card.step(1);
            card.follow(&titles, HashSet::from(["p-1".to_string()]));
            let row = &card.rows[1];
            assert!(row.root.is_visible() && !row.root.is_sensitive());
            assert!(row.note.label().starts_with("Private"));
            assert_eq!(card.title.label(), "That window is private now.");
            card.accept(&chooser);
            card.select(1);
            card.accept(&chooser);
            assert!(answers.borrow().is_empty());
            // The keys pass it by, and a screen says what its share is without.
            card.step(1);
            assert_eq!(card.choice.borrow().selected(), Some(0));
            assert!(card.detail.label().contains("private windows are covered"));
            card.step(1);
            assert_eq!(card.choice.borrow().selected(), Some(2));
            // Shared again, it can be picked again.
            card.follow(&titles, HashSet::new());
            assert!(card.rows[1].root.is_sensitive());
            card.select(1);
            card.accept(&chooser);
            assert_eq!(*answers.borrow(), [Some(1)]);
        });
    }

    #[test]
    fn a_private_window_is_marked_when_the_compositor_answers_late() {
        gtk_test::run("share: late answer", || {
            let (chooser, card, answers) = chooser();
            for f in card.facts.borrow_mut().iter_mut() {
                f.found = false;
            }
            arm(&card);
            // p-2 is not in the tree yet: not known to have closed.
            card.follow(
                &HashMap::from([("p-1".to_string(), "alpha".to_string())]),
                HashSet::from(["p-1".to_string()]),
            );
            assert!(!card.rows[1].root.is_sensitive());
            assert!(card.rows[2].root.is_visible());
            card.select(1);
            card.accept(&chooser);
            assert!(!answers.borrow().contains(&Some(1)));
        });
    }

    #[test]
    fn asked_again_the_last_pick_is_selected_and_not_answered() {
        gtk_test::run("share: again", || {
            let (chooser, card, answers) = chooser_after(Some(2));
            assert_eq!(card.choice.borrow().selected(), Some(2));
            assert!(answers.borrow().is_empty());
            // Its window closing leaves nothing selected, as for any other.
            arm(&card);
            card.follow(
                &HashMap::from([("p-1".to_string(), "alpha".to_string())]),
                HashSet::new(),
            );
            card.accept(&chooser);
            assert!(answers.borrow().is_empty());
            let (_, card, _) = chooser_after(Some(9));
            assert_eq!(card.choice.borrow().selected(), Some(0));
        });
    }

    #[test]
    fn a_lock_or_a_way_out_answers_no_once() {
        gtk_test::run("share: no", || {
            let (chooser, card, answers) = chooser();
            arm(&card);
            locked::set(true);
            card.accept(&chooser);
            locked::set(false);
            assert!(answers.borrow().is_empty());
            chooser.finish(None);
            chooser.finish(Some(1));
            card.accept(&chooser);
            assert_eq!(*answers.borrow(), [None]);
        });
    }

    #[test]
    fn an_answered_chooser_frees_its_card() {
        gtk_test::run("share: freed", || {
            let (chooser, card, _) = chooser();
            let view = card.view.clone();
            card.entry.set_text("a");
            chooser.finish(Some(1));
            drop((card, chooser));
            gtk_test::assert_freed("share card", view);
        });
    }

    #[test]
    fn the_picture_fits_small_screens() {
        assert_eq!(stage_size((1440, 900)), (640, 400));
        assert_eq!(stage_size((1024, 640)).1 + CHROME_H + 40, 640);
        assert_eq!(stage_size((640, 400)).0, STAGE_MIN);
    }

    #[test]
    fn a_title_is_one_line() {
        assert_eq!(one_line("a\r\n b\t\u{1b}[31mc "), "a b [31mc");
        assert_eq!(one_line("  "), "");
    }
}
