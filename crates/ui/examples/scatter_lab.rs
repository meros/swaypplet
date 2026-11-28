//! The lab for `swaypplet_ui::scatter`: a stand-in Helm card over a
//! backdrop, a scrubber, play buttons and a slider for every knob.
//!
//! Interactive, in any Wayland session:
//!
//!     cargo run -p swaypplet-ui --example scatter_lab
//!
//! Keys: space plays the exit or the entrance (whichever is next), `l` loops,
//! `c` prints the current params as a Rust literal.
//!
//! Headless frames, for a contact sheet (dev/scatter-lab.sh wraps this in a
//! nested sway):
//!
//!     scatter_lab --dump DIR [--frames N] [--preset mist|smoke|dust] [--set tile=8,...]... [--frost]
//!
//! writes DIR/exit-NN.png and DIR/enter-NN.png, N poses of each at evenly
//! spaced progress (the transition's timeline is linear in progress, so this
//! is evenly spaced in time too), at the output's scale, then quits.

use gtk4::prelude::*;
use gtk4::{gdk, glib, graphene};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use swaypplet_ui::scatter::{Params, ScatterBin};
use swaypplet_ui::ui;

/// One knob: its label, its range, and how it reads and writes Params.
struct Knob {
    name: &'static str,
    min: f64,
    max: f64,
    step: f64,
    get: fn(&Params) -> f64,
    set: fn(&mut Params, f64),
}

const KNOBS: &[Knob] = &[
    Knob {
        name: "tile",
        min: 3.0,
        max: 32.0,
        step: 1.0,
        get: |p| p.tile,
        set: |p, v| p.tile = v,
    },
    Knob {
        name: "spread",
        min: 0.0,
        max: 240.0,
        step: 1.0,
        get: |p| p.spread,
        set: |p, v| p.spread = v,
    },
    Knob {
        name: "jitter",
        min: 0.0,
        max: 1.0,
        step: 0.01,
        get: |p| p.jitter,
        set: |p, v| p.jitter = v,
    },
    Knob {
        name: "swirl",
        min: -1.0,
        max: 1.0,
        step: 0.01,
        get: |p| p.swirl,
        set: |p, v| p.swirl = v,
    },
    Knob {
        name: "drift_x",
        min: -120.0,
        max: 120.0,
        step: 1.0,
        get: |p| p.drift_x,
        set: |p, v| p.drift_x = v,
    },
    Knob {
        name: "drift_y",
        min: -120.0,
        max: 120.0,
        step: 1.0,
        get: |p| p.drift_y,
        set: |p, v| p.drift_y = v,
    },
    Knob {
        name: "stagger",
        min: 0.0,
        max: 0.9,
        step: 0.01,
        get: |p| p.stagger,
        set: |p, v| p.stagger = v,
    },
    Knob {
        name: "rim_first",
        min: 0.0,
        max: 1.0,
        step: 0.01,
        get: |p| p.rim_first,
        set: |p, v| p.rim_first = v,
    },
    Knob {
        name: "end_scale",
        min: 0.0,
        max: 4.0,
        step: 0.01,
        get: |p| p.end_scale,
        set: |p, v| p.end_scale = v,
    },
    Knob {
        name: "round",
        min: 0.0,
        max: 1.0,
        step: 0.01,
        get: |p| p.round,
        set: |p, v| p.round = v,
    },
    Knob {
        name: "spin",
        min: 0.0,
        max: 180.0,
        step: 1.0,
        get: |p| p.spin,
        set: |p, v| p.spin = v,
    },
    Knob {
        name: "fade",
        min: 0.2,
        max: 4.0,
        step: 0.05,
        get: |p| p.fade,
        set: |p, v| p.fade = v,
    },
    Knob {
        name: "glow",
        min: 0.0,
        max: 1.0,
        step: 0.01,
        get: |p| p.glow,
        set: |p, v| p.glow = v,
    },
    Knob {
        name: "blur",
        min: 0.0,
        max: 40.0,
        step: 0.5,
        get: |p| p.blur,
        set: |p, v| p.blur = v,
    },
    Knob {
        name: "rise",
        min: 0.0,
        max: 300.0,
        step: 1.0,
        get: |p| p.rise,
        set: |p, v| p.rise = v,
    },
    Knob {
        name: "curl",
        min: 0.0,
        max: 80.0,
        step: 0.5,
        get: |p| p.curl,
        set: |p, v| p.curl = v,
    },
    Knob {
        name: "curl_freq",
        min: 0.0,
        max: 4.0,
        step: 0.05,
        get: |p| p.curl_freq,
        set: |p, v| p.curl_freq = v,
    },
    Knob {
        name: "desat",
        min: 0.0,
        max: 1.0,
        step: 0.01,
        get: |p| p.desat,
        set: |p, v| p.desat = v,
    },
    Knob {
        name: "haze",
        min: 0.0,
        max: 1.0,
        step: 0.01,
        get: |p| p.haze,
        set: |p, v| p.haze = v,
    },
    Knob {
        name: "soft",
        min: 0.0,
        max: 2.0,
        step: 0.05,
        get: |p| p.soft,
        set: |p, v| p.soft = v,
    },
    Knob {
        name: "grain",
        min: 0.0,
        max: 1.0,
        step: 0.01,
        get: |p| p.grain,
        set: |p, v| p.grain = v,
    },
    Knob {
        name: "bleed",
        min: 0.0,
        max: 2.0,
        step: 0.1,
        get: |p| p.bleed,
        set: |p, v| p.bleed = v,
    },
];

/// Durations the lab plays, ms. Start on the shell's own scale.
struct Timing {
    enter: Cell<f64>,
    exit: Cell<f64>,
    stretch: Cell<f64>,
}

fn apply_set(params: &mut Params, spec: &str) {
    for pair in spec.split(',').filter(|s| !s.is_empty()) {
        let Some((k, v)) = pair.split_once('=') else {
            eprintln!("--set: '{pair}' is not key=value");
            continue;
        };
        let Ok(v) = v.trim().parse::<f64>() else {
            eprintln!("--set: '{v}' is not a number");
            continue;
        };
        match KNOBS.iter().find(|k2| k2.name == k.trim()) {
            Some(knob) => (knob.set)(params, v),
            None => eprintln!("--set: no knob '{k}'"),
        }
    }
}

fn literal(p: &Params) -> String {
    let fields: Vec<String> = KNOBS
        .iter()
        .map(|k| format!("{}: {:.2}", k.name, (k.get)(p)))
        .collect();
    format!("Params {{ {} }}", fields.join(", "))
}

/// A stand-in for the Helm: the same component classes, so the same type,
/// tint, radius and density, with none of the services behind them.
fn mock_card() -> gtk4::Box {
    let card = ui::vbox(3);
    // The glass card's classes without `ui::card::adopt`, which would ask the
    // compositor to shape a glass outline this toplevel does not have.
    card.add_css_class("ui-card");
    card.add_css_class("helm-card");
    card.set_size_request(420, -1);

    let ribbon = ui::hbox(2);
    ribbon.add_css_class("helm-telemetry-ribbon");
    let clock = ui::text("14:32", ui::Text::TitleSm, ui::Tone::Fg);
    clock.set_hexpand(true);
    clock.set_xalign(0.0);
    ribbon.append(&clock);
    ribbon.append(&ui::text(
        "󰁹 82 %   󰖩 home   󰂯 2",
        ui::Text::Label,
        ui::Tone::Muted,
    ));
    card.append(&ribbon);

    let entry = gtk4::Entry::new();
    entry.set_placeholder_text(Some("Search apps, settings, pages"));
    entry.add_css_class("launcher-entry");
    // The lab's keys are the lab's.
    entry.set_can_focus(false);
    card.append(&entry);

    let results = ui::vbox(1);
    for (glyph, title, sub) in [
        ("󰈹", "Firefox", "Web browser"),
        ("󰨞", "Code", "Text editor"),
        ("󰆍", "Terminal", "foot"),
        ("󰉋", "Files", "Nautilus"),
    ] {
        let row = ui::hbox(3);
        row.append(&ui::text(glyph, ui::Text::Title, ui::Tone::Accent));
        let words = ui::vbox(0);
        let t = ui::text(title, ui::Text::Body, ui::Tone::Fg);
        t.set_xalign(0.0);
        let s = ui::text(sub, ui::Text::Caption, ui::Tone::Muted);
        s.set_xalign(0.0);
        words.append(&t);
        words.append(&s);
        row.append(&words);
        ui::pad(&row, 2);
        results.append(&row);
    }
    card.append(&results);

    let volume = ui::slider_row("󰕾", 0.0, 100.0, 1.0);
    volume.scale.set_value(64.0);
    card.append(&volume.root);
    let light = ui::slider_row("󰃠", 0.0, 100.0, 1.0);
    light.scale.set_value(40.0);
    card.append(&light.root);

    let deck = ui::hbox(2);
    deck.add_css_class("helm-action-deck");
    deck.set_homogeneous(true);
    for (g, t) in [
        ("󰖩", "Wi-Fi"),
        ("󰂯", "Bluetooth"),
        ("󰂛", "Quiet"),
        ("󰖔", "Night"),
    ] {
        let tile = ui::tile_toggle(g, t);
        if t != "Quiet" {
            tile.set_active(true);
        }
        deck.append(&tile);
    }
    card.append(&deck);
    card
}

/// The backdrop: a busy wallpaper-ish gradient with fine detail, because a
/// fade over a flat colour hides exactly what is being judged.
fn backdrop() -> gtk4::DrawingArea {
    let area = gtk4::DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_draw_func(|_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let g = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, h);
        g.add_color_stop_rgb(0.0, 0.10, 0.16, 0.30);
        g.add_color_stop_rgb(0.5, 0.42, 0.20, 0.38);
        g.add_color_stop_rgb(1.0, 0.86, 0.48, 0.30);
        let _ = cr.set_source(&g);
        let _ = cr.paint();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
        let mut y = 0.0;
        while y < h {
            let mut x = if (y / 24.0) as i64 % 2 == 0 {
                0.0
            } else {
                24.0
            };
            while x < w {
                cr.rectangle(x, y, 24.0, 24.0);
                x += 48.0;
            }
            y += 24.0;
        }
        let _ = cr.fill();
    });
    area
}

struct Lab {
    bin: ScatterBin,
    /// A stand-in for the compositor's frost behind the card. With it on,
    /// the lab also does what `Reveal::scatter` does with the alpha
    /// modifier: card and plate at `surface_alpha`, the mist compensating.
    plate: gtk4::DrawingArea,
    show_frost: Rc<Cell<bool>>,
    stage: gtk4::Overlay,
    scrub: gtk4::Scale,
    readout: gtk4::Label,
    timing: Timing,
    tick: RefCell<Option<gtk4::TickCallbackId>>,
    looping: Cell<bool>,
    /// Which way the next press of play goes.
    next_exit: Cell<bool>,
}

impl Lab {
    /// Put progress `p` on screen.
    fn pose(&self, p: f64) {
        self.bin.set_progress(p);
        let on = self.show_frost.get();
        self.bin.set_compensate(on);
        self.bin.set_opacity(if on {
            swaypplet_ui::scatter::surface_alpha(p)
        } else {
            1.0
        });
        self.plate.queue_draw();
    }

    fn play(self: &Rc<Self>, exit: bool) {
        if let Some(id) = self.tick.take() {
            id.remove();
        }
        let ms = if exit {
            self.timing.exit.get()
        } else {
            self.timing.enter.get()
        } * self.timing.stretch.get();
        let start = glib::monotonic_time();
        let this = self.clone();
        self.next_exit.set(!exit);
        let id = self.stage.add_tick_callback(move |_, _| {
            let t = ((glib::monotonic_time() - start) as f64 / 1000.0 / ms).clamp(0.0, 1.0);
            let p = if exit { t } else { 1.0 - t };
            this.pose(p);
            this.scrub.set_value(p);
            let (us, n) = this.bin.last_frame();
            this.readout.set_text(&format!(
                "p {p:.2}   last snapshot {:.2} ms   {n} / {} particles",
                us as f64 / 1000.0,
                this.bin.tile_count()
            ));
            if t >= 1.0 {
                this.tick.take();
                if this.looping.get() {
                    let again = this.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(500),
                        move || {
                            if again.looping.get() {
                                again.play(!exit);
                            }
                        },
                    );
                }
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        self.tick.replace(Some(id));
    }
}

fn knob_row(lab: &Rc<Lab>, knob: &'static Knob) -> (gtk4::Box, gtk4::Scale) {
    let row = ui::vbox(0);
    let label = ui::text(knob.name, ui::Text::Caption, ui::Tone::Muted);
    label.set_xalign(0.0);
    row.append(&label);
    let scale =
        gtk4::Scale::with_range(gtk4::Orientation::Horizontal, knob.min, knob.max, knob.step);
    scale.set_value((knob.get)(&lab.bin.params()));
    scale.set_draw_value(true);
    scale.set_value_pos(gtk4::PositionType::Right);
    scale.set_digits(if knob.step < 1.0 { 2 } else { 0 });
    let l = lab.clone();
    scale.connect_value_changed(move |s| {
        let mut p = l.bin.params();
        (knob.set)(&mut p, s.value());
        l.bin.set_params(p);
    });
    row.append(&scale);
    (row, scale)
}

fn number_row(
    title: &str,
    min: f64,
    max: f64,
    step: f64,
    v: f64,
    f: impl Fn(f64) + 'static,
) -> gtk4::Box {
    let row = ui::vbox(0);
    let label = ui::text(title, ui::Text::Caption, ui::Tone::Muted);
    label.set_xalign(0.0);
    row.append(&label);
    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, min, max, step);
    scale.set_value(v);
    scale.set_draw_value(true);
    scale.set_value_pos(gtk4::PositionType::Right);
    scale.set_digits(if step < 1.0 { 1 } else { 0 });
    scale.connect_value_changed(move |s| f(s.value()));
    row.append(&scale);
    row
}

/// Render the stage as it is now into a PNG.
fn grab(stage: &gtk4::Overlay, path: &std::path::Path) -> Result<(), String> {
    let w = stage.width() as f32;
    let h = stage.height() as f32;
    // At device scale, so a HiDPI run keeps its detail.
    let scale = stage.scale_factor().max(1) as f32;
    let paintable = gtk4::WidgetPaintable::new(Some(stage));
    let snap = gtk4::Snapshot::new();
    snap.scale(scale, scale);
    paintable.snapshot(&snap, w as f64, h as f64);
    let node = snap.to_node().ok_or("empty stage")?;
    let renderer = stage
        .native()
        .and_then(|n| n.renderer())
        .ok_or("no renderer")?;
    let tex = renderer.render_texture(
        &node,
        Some(&graphene::Rect::new(0.0, 0.0, w * scale, h * scale)),
    );
    tex.save_to_png(path).map_err(|e| e.to_string())
}

/// Step the bin through both directions at fixed times and write each frame.
/// Each pose is grabbed in the frame clock's after-paint, once a real frame
/// has drawn it: a tick runs before layout and paint, when the stage has no
/// render node for the pose yet.
fn dump(lab: Rc<Lab>, dir: std::path::PathBuf, frames: usize, window: gtk4::ApplicationWindow) {
    std::fs::create_dir_all(&dir).expect("create dump dir");
    let mut plan: Vec<(String, f64)> = Vec::new();
    for i in 0..frames {
        let t = i as f64 / (frames - 1).max(1) as f64;
        plan.push((format!("exit-{i:02}.png"), t));
    }
    for i in 0..frames {
        let t = i as f64 / (frames - 1).max(1) as f64;
        plan.push((format!("enter-{i:02}.png"), 1.0 - t));
    }
    let plan = Rc::new(RefCell::new(plan.into_iter()));
    fn step(
        lab: Rc<Lab>,
        dir: std::path::PathBuf,
        plan: Rc<RefCell<std::vec::IntoIter<(String, f64)>>>,
        window: gtk4::ApplicationWindow,
    ) {
        let next = plan.borrow_mut().next();
        let Some((name, p)) = next else {
            println!("dumped to {}", dir.display());
            window.close();
            return;
        };
        lab.pose(p);
        // Grab after the frame that drew this pose has painted: a tick runs
        // before layout and paint, when the stage has no render node yet.
        let Some(clock) = window.frame_clock() else {
            eprintln!("no frame clock");
            window.close();
            return;
        };
        let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
        let h2 = handler.clone();
        let l = lab.clone();
        let id = clock.connect_after_paint(move |clock| {
            if let Some(id) = h2.take() {
                clock.disconnect(id);
            }
            if let Err(e) = grab(&l.stage, &dir.join(&name)) {
                eprintln!("{name}: {e}");
            }
            let (us, n) = l.bin.last_frame();
            println!(
                "{name} p={p:.3} snapshot={:.2}ms particles={n}",
                us as f64 / 1000.0
            );
            let (l2, d2, p2, w2) = (l.clone(), dir.clone(), plan.clone(), window.clone());
            glib::idle_add_local_once(move || step(l2, d2, p2, w2));
        });
        handler.replace(Some(id));
        lab.stage.queue_draw();
        clock.request_phase(gdk::FrameClockPhase::PAINT);
    }
    step(lab, dir, plan, window);
}

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    // A flag's value is the next argument, unless that is another flag:
    // `--dump --frames 4` is a missing directory, not one named --frames.
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .filter(|v| !v.starts_with("--"))
            .cloned()
    };
    for name in ["--dump", "--frames", "--preset"] {
        if args.iter().any(|a| a == name) && flag(name).is_none() {
            eprintln!("{name} needs a value");
            return glib::ExitCode::FAILURE;
        }
    }
    let dump_dir = flag("--dump").map(std::path::PathBuf::from);
    let frames: usize = flag("--frames")
        .and_then(|s| s.parse().ok())
        .unwrap_or(12)
        .max(2);
    let mut params = match flag("--preset").as_deref() {
        Some("dust") => Params::dust(),
        Some("smoke") => Params::smoke(),
        Some("mist") | None => Params::mist(),
        Some(other) => {
            eprintln!("--preset: no preset '{other}' (mist, smoke, dust)");
            return glib::ExitCode::FAILURE;
        }
    };
    // Every --set, in order, so the script can pass several.
    for spec in args.windows(2).filter(|w| w[0] == "--set").map(|w| &w[1]) {
        apply_set(&mut params, spec);
    }
    let show_frost = Rc::new(Cell::new(args.iter().any(|a| a == "--frost")));

    let app = gtk4::Application::builder()
        .application_id("dev.swaypplet.ScatterLab")
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| {
        swaypplet_ui::theme::load_css();
        let window = gtk4::ApplicationWindow::new(app);
        window.set_title(Some("scatter lab"));
        window.set_default_size(if dump_dir.is_some() { 760 } else { 1200 }, 760);

        let bin = ScatterBin::new();
        bin.set_params(params);
        bin.set_child(&mock_card());
        bin.set_halign(gtk4::Align::Center);
        bin.set_valign(gtk4::Align::Center);

        let stage = gtk4::Overlay::new();
        stage.set_child(Some(&backdrop()));
        // The frost stand-in: a pale rounded plate where the compositor's
        // glass would be, at the surface alpha the real one gets.
        let plate = gtk4::DrawingArea::new();
        plate.set_can_target(false);
        {
            let (bin, show, stage_w) = (bin.clone(), show_frost.clone(), stage.downgrade());
            plate.set_draw_func(move |_, cr, _, _| {
                let Some(stage) = stage_w.upgrade() else {
                    return;
                };
                if !show.get() {
                    return;
                }
                let Some(r) = bin.compute_bounds(&stage) else {
                    return;
                };
                let a = swaypplet_ui::scatter::surface_alpha(bin.progress());
                if a <= 0.0 {
                    return;
                }
                let rad = 18.0;
                let (x, y, w, h) = (
                    r.x() as f64,
                    r.y() as f64,
                    r.width() as f64,
                    r.height() as f64,
                );
                cr.new_sub_path();
                cr.arc(x + w - rad, y + rad, rad, -std::f64::consts::FRAC_PI_2, 0.0);
                cr.arc(
                    x + w - rad,
                    y + h - rad,
                    rad,
                    0.0,
                    std::f64::consts::FRAC_PI_2,
                );
                cr.arc(
                    x + rad,
                    y + h - rad,
                    rad,
                    std::f64::consts::FRAC_PI_2,
                    std::f64::consts::PI,
                );
                cr.arc(
                    x + rad,
                    y + rad,
                    rad,
                    std::f64::consts::PI,
                    1.5 * std::f64::consts::PI,
                );
                cr.close_path();
                cr.set_source_rgba(0.85, 0.88, 0.95, 0.35 * a);
                let _ = cr.fill();
            });
        }
        stage.add_overlay(&plate);
        stage.add_overlay(&bin);
        stage.set_hexpand(true);

        let scrub = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, 0.0, 1.0, 0.001);
        scrub.set_hexpand(true);
        let readout = ui::text("", ui::Text::Caption, ui::Tone::Muted);
        readout.set_xalign(0.0);

        let lab = Rc::new(Lab {
            bin: bin.clone(),
            plate: plate.clone(),
            show_frost: show_frost.clone(),
            stage: stage.clone(),
            scrub: scrub.clone(),
            readout: readout.clone(),
            timing: Timing {
                enter: Cell::new(swaypplet_ui::anim::ms(swaypplet_tokens::motion::ENTER)),
                exit: Cell::new(swaypplet_ui::anim::ms(swaypplet_tokens::motion::EXIT)),
                stretch: Cell::new(1.0),
            },
            tick: RefCell::new(None),
            looping: Cell::new(false),
            next_exit: Cell::new(true),
        });

        if let Some(dir) = dump_dir.clone() {
            window.set_child(Some(&stage));
            window.present();
            let (l, w) = (lab.clone(), window.clone());
            // Let the first frames land (fonts, layout) before the first grab.
            glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
                dump(l, dir, frames, w)
            });
            return;
        }

        // ── Controls ──
        let controls = ui::vbox(2);
        ui::pad(&controls, 3);
        controls.set_size_request(320, -1);

        let play_row = ui::hbox(2);
        let exit_btn = ui::button("Exit ▶", ui::Kind::Primary);
        let enter_btn = ui::button("◀ Enter", ui::Kind::Secondary);
        let loop_btn = gtk4::ToggleButton::with_label("Loop");
        play_row.append(&enter_btn);
        play_row.append(&exit_btn);
        play_row.append(&loop_btn);
        controls.append(&play_row);
        {
            let l = lab.clone();
            exit_btn.connect_clicked(move |_| l.play(true));
            let l = lab.clone();
            enter_btn.connect_clicked(move |_| l.play(false));
            let l = lab.clone();
            loop_btn.connect_toggled(move |b| {
                l.looping.set(b.is_active());
                if b.is_active() {
                    l.play(l.next_exit.get());
                }
            });
        }

        let scrub_label = ui::text("progress (scrub)", ui::Text::Caption, ui::Tone::Muted);
        scrub_label.set_xalign(0.0);
        controls.append(&scrub_label);
        controls.append(&scrub);
        {
            let l = lab.clone();
            scrub.connect_change_value(move |_, _, v| {
                if let Some(id) = l.tick.take() {
                    id.remove();
                }
                l.pose(v.clamp(0.0, 1.0));
                let (us, n) = l.bin.last_frame();
                l.readout.set_text(&format!(
                    "p {v:.2}   last snapshot {:.2} ms   {n} / {} particles",
                    us as f64 / 1000.0,
                    l.bin.tile_count()
                ));
                glib::Propagation::Proceed
            });
        }
        controls.append(&readout);

        let frost_check =
            gtk4::CheckButton::with_label("show the frost (stand-in for the compositor's)");
        frost_check.set_active(show_frost.get());
        {
            let l = lab.clone();
            frost_check.connect_toggled(move |c| {
                l.show_frost.set(c.is_active());
                l.pose(l.bin.progress());
            });
        }
        controls.append(&frost_check);

        {
            let l = lab.clone();
            controls.append(&number_row(
                "slow motion ×",
                1.0,
                20.0,
                0.5,
                1.0,
                move |v| l.timing.stretch.set(v),
            ));
            let l = lab.clone();
            controls.append(&number_row(
                "enter ms",
                100.0,
                800.0,
                10.0,
                l.timing.enter.get(),
                {
                    let l = l.clone();
                    move |v| l.timing.enter.set(v)
                },
            ));
            controls.append(&number_row(
                "exit ms",
                100.0,
                800.0,
                10.0,
                l.timing.exit.get(),
                {
                    let l = l.clone();
                    move |v| l.timing.exit.set(v)
                },
            ));
        }

        let presets = ui::hbox(2);
        let mist_btn = ui::button("Mist", ui::Kind::Secondary);
        let smoke_btn = ui::button("Smoke", ui::Kind::Secondary);
        let dust_btn = ui::button("Dust", ui::Kind::Secondary);
        presets.append(&mist_btn);
        presets.append(&smoke_btn);
        presets.append(&dust_btn);
        controls.append(&presets);
        let mut scales = Vec::new();
        for knob in KNOBS {
            let (row, scale) = knob_row(&lab, knob);
            controls.append(&row);
            scales.push((knob, scale));
        }
        let scales = Rc::new(scales);
        for (btn, preset) in [
            (&mist_btn, Params::mist as fn() -> Params),
            (&smoke_btn, Params::smoke),
            (&dust_btn, Params::dust),
        ] {
            let (l, scales) = (lab.clone(), scales.clone());
            btn.connect_clicked(move |_| {
                let p = preset();
                l.bin.set_params(p);
                for (knob, scale) in scales.iter() {
                    scale.set_value((knob.get)(&p));
                }
            });
        }

        let copy = ui::button("Print params", ui::Kind::Flat);
        {
            let l = lab.clone();
            copy.connect_clicked(move |b| {
                let s = literal(&l.bin.params());
                println!("{s}");
                b.clipboard().set_text(&s);
            });
        }
        controls.append(&copy);

        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk4::PolicyType::Never);
        scroll.set_child(Some(&controls));

        let root = ui::hbox(0);
        ui::window::adopt(&root);
        root.append(&stage);
        root.append(&scroll);
        window.set_child(Some(&root));

        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        {
            let l = lab.clone();
            keys.connect_key_pressed(move |_, key, _, _| {
                match key {
                    gdk::Key::space => l.play(l.next_exit.get()),
                    gdk::Key::l => {
                        l.looping.set(!l.looping.get());
                        if l.looping.get() {
                            l.play(l.next_exit.get());
                        }
                    }
                    gdk::Key::c => println!("{}", literal(&l.bin.params())),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            });
        }
        window.add_controller(keys);
        window.present();
    });
    app.run_with_args::<&str>(&[])
}
