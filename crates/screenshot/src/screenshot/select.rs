//! Pick a region: a frozen screen you drag a rectangle on.
//!
//! This is the half of a screenshot that `slurp` used to be, and it does one
//! thing slurp cannot. Slurp draws on the live screen, so what you select and
//! what gets captured are two different moments — a notification arriving
//! between them lands in the file. Here the capture happens *first*, the
//! selector shows that frozen image, and the region is a crop of the bytes you
//! were looking at when you dragged.
//!
//! Freezing is also what makes a colour picker possible without a second tool:
//! the pixel under the pointer is already in hand (`super::capture::Image`),
//! so `hyprpicker` has nothing left to do.
//!
//! One surface per output, each showing its own capture. The surface is the
//! only one in the shell that must *not* be frosted — the whole point is
//! seeing the screen — so `swaypplet-screenshot` is deliberately absent from
//! the compositor's `layer_effects` list rather than disabled at map.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk4::prelude::*;
use gtk4::{gdk, graphene, gsk, pango};
use gtk4_layer_shell::KeyboardMode;

use swaypplet_tokens::Rgb;
use swaypplet_ui::shell::{Namespace, Surface};

use super::capture::Image;
use super::veil::Veil;

/// A chosen rectangle, in the buffer pixels of the output it was drawn on.
pub struct Selection {
    /// Which output it came from. Unused by the current callers and kept
    /// because a multi-output shot has to be able to say where it was taken.
    #[allow(dead_code)]
    pub output: String,
    pub image: Image,
    /// The dragged rectangle in the output's logical coordinates (x, y,
    /// width, height); `None` for the whole output or a picked colour. What
    /// a region pin needs to find the window under it.
    pub area: Option<(f64, f64, f64, f64)>,
}

/// A drag in progress: the two corners, in widget coordinates.
type Rect = (f64, f64, f64, f64);

/// The one-shot answer the selector was opened for.
type Done = Box<dyn FnOnce(Option<Selection>)>;

/// What the pointer is being used for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Drag out a rectangle; a click without a drag takes the whole output.
    Region,
    /// One click reports the colour under the pointer instead of a crop.
    Pick,
}

/// The frozen screen of one output, with the surface showing it.
struct Sheet {
    output: String,
    /// The one copy of the frozen pixels: the texture on screen and the
    /// loupe's draw function share it rather than holding copies of their
    /// own, which was another 33 MB to copy, per 4K output, before the
    /// selector could appear.
    image: Arc<Image>,
    /// Destroyed with the session, once `answer` has broken its cycles.
    surface: Surface,
    /// The frozen screen and everything drawn over it, as render nodes.
    area: Veil,
    /// Drag rectangle in widget (logical) coordinates, `None` until a drag
    /// starts. Shared with the draw function.
    rect: Rc<RefCell<Option<Rect>>>,
    /// Live pointer coordinates for the color picker loupe in `Mode::Pick`.
    pointer: Rc<RefCell<Option<(f64, f64)>>>,
    /// The controllers `wire` added, and the widget each is on. Teardown
    /// removes these and only these: a window also carries GTK's own
    /// controllers, and removing those left the window pointing at freed
    /// ones, which crashed on the next key press.
    controllers: RefCell<Vec<(gtk4::Widget, gtk4::EventController)>>,
}

impl Sheet {
    /// Buffer pixels per logical pixel, for this output's capture and surface.
    fn ratio(&self) -> (f64, f64) {
        ratio(
            (f64::from(self.image.width), f64::from(self.image.height)),
            f64::from(self.area.width()),
            f64::from(self.area.height()),
        )
    }
}

/// Everything the selector needs to answer once and then get out of the way.
struct Session {
    sheets: Vec<Sheet>,
    /// Dropped after it fires, so a second Escape cannot answer twice.
    done: RefCell<Option<Done>>,
}

/// Freeze every output and let the owner drag a region on one of them.
///
/// `done` runs exactly once: with the crop, or with `None` if the selection
/// was cancelled or ended up empty. Captures happen on worker threads, so the
/// call returns immediately and the surfaces appear when the pixels land.
pub fn region(app: &gtk4::Application, mode: Mode, done: impl FnOnce(Option<Selection>) + 'static) {
    let monitors = monitors();
    if monitors.is_empty() {
        done(None);
        return;
    }

    // Capture every output before showing anything: a surface that mapped
    // while its neighbour was still being copied would appear in the
    // neighbour's screenshot.
    let pending = Rc::new(RefCell::new(Vec::new()));
    let remaining = Rc::new(std::cell::Cell::new(monitors.len()));
    let done = Rc::new(RefCell::new(Some(Box::new(done) as Box<dyn FnOnce(_)>)));

    // The request's moment, for the debug log's "how long until the selector
    // was on screen" (dev/screenshot-bench.sh reads it).
    let asked = std::time::Instant::now();
    for name in monitors {
        let pending = pending.clone();
        let remaining = remaining.clone();
        let done = done.clone();
        let app = app.clone();
        let for_thread = name.clone();

        swaypplet_base::spawn::spawn_work(
            move || {
                let started = std::time::Instant::now();
                let image = super::capture::output(&for_thread);
                log::debug!(
                    "screenshot: captured {for_thread} in {:.1} ms",
                    started.elapsed().as_secs_f64() * 1e3
                );
                image
            },
            move |result| {
                match result {
                    Ok(image) => pending.borrow_mut().push((name, image)),
                    Err(e) => log::warn!("screenshot: {e}"),
                }
                remaining.set(remaining.get() - 1);
                if remaining.get() > 0 {
                    return;
                }
                let captured = std::mem::take(&mut *pending.borrow_mut());
                let Some(done) = done.borrow_mut().take() else {
                    return;
                };
                if captured.is_empty() {
                    done(None);
                    return;
                }
                present(&app, mode, captured, done, asked);
            },
        );
    }
}

/// Connector name of every monitor GDK knows about.
///
/// No scale factor travels with it. `gdk::Monitor::scale_factor()` is an
/// integer, so an output running Sway's fractional 1.5 answers 2; the number
/// a crop needs is measured later instead, by `Sheet::ratio`.
fn monitors() -> Vec<String> {
    let Some(display) = gdk::Display::default() else {
        return Vec::new();
    };
    display
        .monitors()
        .iter::<gdk::Monitor>()
        .filter_map(Result::ok)
        .filter_map(|m| m.connector().map(|c| c.to_string()))
        .collect()
}

fn present(
    app: &gtk4::Application,
    mode: Mode,
    captured: Vec<(String, Image)>,
    done: Done,
    asked: std::time::Instant,
) {
    let display = gdk::Display::default();
    let mut sheets = Vec::new();

    for (output, image) in captured {
        let monitor = display.as_ref().and_then(|d| {
            d.monitors()
                .iter::<gdk::Monitor>()
                .filter_map(Result::ok)
                .find(|m| m.connector().is_some_and(|c| c == output))
        });
        // Absent from the compositor's glass table on purpose: this is the
        // one surface that must show the screen, not frost it.
        let surface = Surface::builder(app, Namespace::Screenshot)
            .monitor(monitor.as_ref())
            .fill()
            // Ignore everyone else's exclusive zone. Anchored to all four
            // edges with the default zone of 0, the surface is shrunk by the
            // bar's reserved strip, which leaves the bar unselectable and
            // un-dimmed above a selector claiming to cover the screen.
            .over_exclusive_zones()
            // Fully opaque: the frozen screen is the background, and the
            // near-unity opacity the other surfaces need for compositor
            // blending would show the live screen through the still one.
            .opaque()
            // Escape has to reach the selector even though the panel below
            // it may want the keyboard.
            .keyboard(KeyboardMode::Exclusive)
            .no_card()
            .build();

        // Both expands: a bare widget's natural size is nothing at all,
        // which is a selector that silently covers zero pixels.
        let area = Veil::default();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_cursor(gdk::Cursor::from_name("crosshair", None).as_ref());
        surface.root().append(&area);

        sheets.push(Sheet {
            output,
            image: Arc::new(image),
            surface,
            area,
            rect: Rc::new(RefCell::new(None)),
            pointer: Rc::new(RefCell::new(None)),
            controllers: RefCell::new(Vec::new()),
        });
    }

    let session = Rc::new(Session {
        sheets,
        done: RefCell::new(Some(done)),
    });

    for index in 0..session.sheets.len() {
        wire(&session, index, mode);
    }
    for sheet in &session.sheets {
        seed_rect(sheet);
        sheet.surface.window().present();
        log_first_frame(sheet.surface.window(), asked);
    }
}

/// Log, once, when `window` has painted its first frame: the time from the
/// request to a selector on screen, which is the wait the owner feels.
fn log_first_frame(window: &gtk4::Window, asked: std::time::Instant) {
    if !log::log_enabled!(log::Level::Debug) {
        return;
    }
    let Some(clock) = window.frame_clock() else {
        return;
    };
    let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let slot = handler.clone();
    let id = clock.connect_after_paint(move |clock| {
        log::debug!(
            "screenshot: selector painted {:.1} ms after the request",
            asked.elapsed().as_secs_f64() * 1e3
        );
        if let Some(id) = slot.borrow_mut().take() {
            clock.disconnect(id);
        }
    });
    *handler.borrow_mut() = Some(id);
}

/// Dev hook: `SWPP_SELECT_RECT=x,y,w,h` starts the selector with a rectangle
/// already drawn, so the headless harness can screenshot the selection chrome
/// it has no pointer to drag out. Ignored when unset, which is always in a
/// real session.
fn seed_rect(sheet: &Sheet) {
    let Ok(spec) = std::env::var("SWPP_SELECT_RECT") else {
        return;
    };
    let parts: Vec<f64> = spec
        .split(',')
        .filter_map(|n| n.trim().parse().ok())
        .collect();
    if let [x, y, w, h] = parts[..] {
        *sheet.rect.borrow_mut() = Some((x, y, x + w, y + h));
        sheet.area.queue_draw();
    }
}

/// The capture as a texture over the same memory, not a copy of it.
fn texture_for(image: &Arc<Image>) -> gdk::MemoryTexture {
    /// The pixels of a shared capture, for `glib::Bytes` to hold.
    struct Pixels(Arc<Image>);
    impl AsRef<[u8]> for Pixels {
        fn as_ref(&self) -> &[u8] {
            &self.0.pixels
        }
    }
    gdk::MemoryTexture::new(
        image.width as i32,
        image.height as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(Pixels(image.clone())),
        (image.width * 4) as usize,
    )
}

/// A token colour at `alpha`, for a render node.
fn rgba(c: Rgb, alpha: f64) -> gdk::RGBA {
    gdk::RGBA::new(c.0 as f32, c.1 as f32, c.2 as f32, alpha as f32)
}

fn bounds(x: f64, y: f64, w: f64, h: f64) -> graphene::Rect {
    graphene::Rect::new(x as f32, y as f32, w as f32, h as f32)
}

/// A `width`-wide line just inside `rect`, as one border node.
fn outline(
    snapshot: &gtk4::Snapshot,
    rect: graphene::Rect,
    radius: f32,
    width: f32,
    colour: gdk::RGBA,
) {
    snapshot.append_border(
        &gsk::RoundedRect::from_rect(rect, radius),
        &[width; 4],
        &[colour; 4],
    );
}

/// The readouts' monospace at 12 px, as the Cairo toy font drew it.
fn readout(context: &pango::Context, text: &str, bold: bool) -> pango::Layout {
    let layout = pango::Layout::new(context);
    let mut font = pango::FontDescription::from_string("monospace");
    font.set_absolute_size(12.0 * f64::from(pango::SCALE));
    if bold {
        font.set_weight(pango::Weight::Bold);
    }
    layout.set_font_description(Some(&font));
    layout.set_text(text);
    layout
}

/// `layout` with its left edge at `x`, centred on a band from `y` of height `h`.
fn text_at(
    snapshot: &gtk4::Snapshot,
    layout: &pango::Layout,
    x: f64,
    y: f64,
    h: f64,
    colour: gdk::RGBA,
) {
    let (_, th) = layout.pixel_size();
    snapshot.save();
    snapshot.translate(&graphene::Point::new(
        x as f32,
        (y + (h - f64::from(th)) / 2.0) as f32,
    ));
    snapshot.append_layout(layout, &colour);
    snapshot.restore();
}

/// Hook up drawing, dragging, motion tracking, and the keys that end the session.
fn wire(session: &Rc<Session>, index: usize, mode: Mode) {
    let sheet = &session.sheets[index];

    // ── Motion Tracking (for loupe in Pick mode) ──
    let pointer = sheet.pointer.clone();
    let area = sheet.area.clone();
    let motion = gtk4::EventControllerMotion::new();
    motion.connect_motion(move |_, x, y| {
        *pointer.borrow_mut() = Some((x, y));
        area.queue_draw();
    });
    sheet.area.add_controller(motion.clone());
    sheet
        .controllers
        .borrow_mut()
        .push((sheet.area.clone().upcast(), motion.upcast()));

    // ── Drawing ──
    let rect = sheet.rect.clone();
    let pointer = sheet.pointer.clone();
    let image = sheet.image.clone();
    let texture = texture_for(&sheet.image);
    let buffer = (f64::from(sheet.image.width), f64::from(sheet.image.height));
    let context = sheet.area.pango_context();
    // The token colours, in the mode the selector opened in.
    let paint = swaypplet_ui::theme::paint();
    sheet.area.set_draw_func(move |snapshot, w, h| {
        let (w, h) = (f64::from(w), f64::from(h));
        let whole = bounds(0.0, 0.0, w, h);
        // The frozen screen, stretched to the surface as `ContentFit::Fill`
        // did, then dimmed. Black in either mode: this dims a picture, it
        // is not a surface.
        snapshot.append_texture(&texture, &whole);
        snapshot.append_color(&rgba(Rgb::BLACK, 0.42), &whole);

        if mode == Mode::Pick {
            if let Some((px, py)) = *pointer.borrow() {
                draw_color_loupe(
                    snapshot,
                    &context,
                    &paint,
                    &image,
                    ratio(buffer, w, h),
                    px,
                    py,
                    w,
                    h,
                );
            }
            return;
        }

        let Some((x, y, rw, rh)) = normalized(&rect.borrow(), w, h) else {
            return;
        };
        // The selection at full brightness: the same texture again, clipped
        // to it, rather than four dimming strips that could leave a seam.
        let selected = bounds(x, y, rw, rh);
        snapshot.push_clip(&selected);
        snapshot.append_texture(&texture, &whole);
        snapshot.pop();
        // The shell's accent — "this is the thing you are acting on".
        outline(snapshot, selected, 0.0, 1.0, rgba(paint.accent, 1.0));

        draw_size_chip(
            snapshot,
            &context,
            &paint,
            ratio(buffer, w, h),
            x,
            y,
            rw,
            rh,
            h,
        );
    });

    // ── Dragging / Clicking ──
    let drag = gtk4::GestureDrag::new();
    let start = Rc::new(std::cell::Cell::new((0.0, 0.0)));

    let rect = sheet.rect.clone();
    let area = sheet.area.clone();
    let start_c = start.clone();
    drag.connect_drag_begin(move |_, x, y| {
        start_c.set((x, y));
        *rect.borrow_mut() = Some((x, y, x, y));
        area.queue_draw();
    });

    let rect = sheet.rect.clone();
    let area = sheet.area.clone();
    let start_c = start.clone();
    drag.connect_drag_update(move |_, dx, dy| {
        let (sx, sy) = start_c.get();
        *rect.borrow_mut() = Some((sx, sy, sx + dx, sy + dy));
        area.queue_draw();
    });

    let session_c = session.clone();
    let start_c = start.clone();
    drag.connect_drag_end(move |_, dx, dy| {
        let (sx, sy) = start_c.get();
        session_c.finish(index, mode, (sx, sy), (sx + dx, sy + dy));
    });
    sheet.area.add_controller(drag.clone());
    sheet
        .controllers
        .borrow_mut()
        .push((sheet.area.clone().upcast(), drag.upcast()));

    // ── Keys ──
    let keys = gtk4::EventControllerKey::new();
    let session_c = session.clone();
    let pointer = sheet.pointer.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        match key {
            gdk::Key::Escape => session_c.cancel(),
            // 'c' or 'C' in pick mode immediately copies the color under the pointer
            gdk::Key::c | gdk::Key::C if mode == Mode::Pick => {
                if let Some(pos) = *pointer.borrow() {
                    session_c.finish(index, mode, pos, pos);
                }
            }
            // Enter with nothing dragged takes the whole output, which is the
            // fastest path to "the screen as it is".
            gdk::Key::Return | gdk::Key::KP_Enter => session_c.whole(index),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    sheet.surface.window().add_controller(keys.clone());
    sheet
        .controllers
        .borrow_mut()
        .push((sheet.surface.window().clone().upcast(), keys.upcast()));
}

/// Draw a magnified pixel loupe with live RGB/Hex readout for color picking.
#[allow(clippy::too_many_arguments)]
fn draw_color_loupe(
    snapshot: &gtk4::Snapshot,
    context: &pango::Context,
    paint: &swaypplet_ui::theme::Paint,
    image: &Image,
    (sx, sy): (f64, f64),
    px: f64,
    py: f64,
    max_w: f64,
    max_h: f64,
) {
    let (bx, by) = to_buffer((px, py), (sx, sy));
    let center_color = image.pixel(bx, by).unwrap_or((0, 0, 0));

    let radius = 64.0;
    // Offset the loupe so it doesn't hide the cursor target
    let offset_x = if px + radius + 40.0 > max_w {
        -(radius + 32.0)
    } else {
        radius + 32.0
    };
    let offset_y = if py - radius - 30.0 < 0.0 {
        radius + 32.0
    } else {
        -(radius + 32.0)
    };
    let lx = (px + offset_x).clamp(radius + 10.0, max_w - radius - 10.0);
    let ly = (py + offset_y).clamp(radius + 10.0, max_h - radius - 40.0);

    // 1. Clip to the loupe's circle
    let circle = bounds(lx - radius, ly - radius, radius * 2.0, radius * 2.0);
    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(circle, radius as f32));

    // 2. Render magnified 11x11 pixel grid
    let grid_dim = 11; // 11x11 grid
    let cell_size = (radius * 2.0) / grid_dim as f64;
    let half_grid = grid_dim / 2;

    for gy in 0..grid_dim {
        for gx in 0..grid_dim {
            let sample_x = (bx as i32 + (gx - half_grid))
                .clamp(0, image.width.saturating_sub(1) as i32) as u32;
            let sample_y = (by as i32 + (gy - half_grid))
                .clamp(0, image.height.saturating_sub(1) as i32) as u32;
            let (r, g, b) = image.pixel(sample_x, sample_y).unwrap_or((0, 0, 0));

            snapshot.append_color(
                &gdk::RGBA::new(
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                    1.0,
                ),
                &bounds(
                    lx - radius + (gx as f64 * cell_size),
                    ly - radius + (gy as f64 * cell_size),
                    cell_size + 0.5,
                    cell_size + 0.5,
                ),
            );
        }
    }

    // Grid lines inside loupe: a shade of the pixels, whatever they are.
    let line = rgba(Rgb::BLACK, 0.25);
    for i in 0..=grid_dim {
        let pos = -radius + (i as f64 * cell_size);
        snapshot.append_color(
            &line,
            &bounds(lx + pos - 0.25, ly - radius, 0.5, radius * 2.0),
        );
        snapshot.append_color(
            &line,
            &bounds(lx - radius, ly + pos - 0.25, radius * 2.0, 0.5),
        );
    }

    // 3. Highlight center targeted pixel: a 1.5 px line centred on the
    // cell's edge, as the stroke it replaces was.
    let center_cell_x = lx - (cell_size / 2.0);
    let center_cell_y = ly - (cell_size / 2.0);
    outline(
        snapshot,
        bounds(
            center_cell_x - 0.75,
            center_cell_y - 0.75,
            cell_size + 1.5,
            cell_size + 1.5,
        ),
        0.0,
        1.5,
        rgba(Rgb::WHITE, 1.0),
    );

    snapshot.pop();

    // 4. Outer chrome rim (Liquid glass bevel outline), centred on the circle.
    let rim = 2.5;
    outline(
        snapshot,
        bounds(
            lx - radius - rim / 2.0,
            ly - radius - rim / 2.0,
            radius * 2.0 + rim,
            radius * 2.0 + rim,
        ),
        (radius + rim / 2.0) as f32,
        rim as f32,
        rgba(paint.fg, 0.85),
    );

    // 5. Hex badge beneath loupe
    let hex_text = format!(
        "#{r:02x}{g:02x}{b:02x}",
        r = center_color.0,
        g = center_color.1,
        b = center_color.2
    );
    let layout = readout(context, &hex_text, true);
    let (tw, _) = layout.pixel_size();

    let bw = f64::from(tw) + 16.0;
    let bh = 22.0;
    let bx_pos = lx - (bw / 2.0);
    let by_pos = ly + radius + 8.0;

    let badge = bounds(bx_pos, by_pos, bw, bh);
    snapshot.append_color(&rgba(paint.ground, 0.95), &badge);
    outline(snapshot, badge, 0.0, 1.0, rgba(paint.accent, 1.0));
    text_at(
        snapshot,
        &layout,
        bx_pos + 8.0,
        by_pos,
        bh,
        rgba(paint.fg, 1.0),
    );
}

/// A drag rectangle as origin + size, dropped if it is too small to mean a
/// deliberate region.
fn normalized(rect: &Option<Rect>, max_w: f64, max_h: f64) -> Option<Rect> {
    let (x0, y0, x1, y1) = (*rect)?;
    let x = x0.min(x1).clamp(0.0, max_w);
    let y = y0.min(y1).clamp(0.0, max_h);
    let w = (x1 - x0).abs().min(max_w - x);
    let h = (y1 - y0).abs().min(max_h - y);
    (w >= 1.0 && h >= 1.0).then_some((x, y, w, h))
}

/// The pixel count, printed just outside the rectangle so it never covers the
/// thing being measured — and inside it when the rectangle is at the top edge.
#[allow(clippy::too_many_arguments)]
fn draw_size_chip(
    snapshot: &gtk4::Snapshot,
    context: &pango::Context,
    paint: &swaypplet_ui::theme::Paint,
    (sx, sy): (f64, f64),
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    max_h: f64,
) {
    let text = format!("{} × {}", (w * sx) as i64, (h * sy) as i64);
    let layout = readout(context, &text, false);
    let (tw, _) = layout.pixel_size();

    let pad = 5.0;
    let cw = f64::from(tw) + pad * 2.0;
    let ch = 20.0;
    let cx = x;
    let cy = if y >= ch + 4.0 {
        y - ch - 4.0
    } else if y + h + ch + 4.0 <= max_h {
        y + h + 4.0
    } else {
        y + 4.0
    };

    snapshot.append_color(&rgba(paint.ground, 0.92), &bounds(cx, cy, cw, ch));
    text_at(snapshot, &layout, cx + pad, cy, ch, rgba(paint.fg, 1.0));
}

impl Session {
    /// Tear every surface down before answering: the caller may put something
    /// on screen, and it must not land on top of a selector still mapped.
    fn answer(&self, selection: Option<Selection>) {
        let Some(done) = self.done.borrow_mut().take() else {
            return;
        };
        for sheet in &self.sheets {
            sheet.surface.window().set_visible(false);
            // Closing the window is not enough to free the pixels. They are
            // one shared copy per output now (`Sheet::image`), held by the
            // sheet, the draw closure and the texture it draws; it used to
            // be three copies, and on a 3840x2160 plus a
            // 2880x1800 that is ~152 MB, and it stayed for the life of the
            // process: the controllers wired in `wire` hold strong
            // `Rc<Session>` clones, so Session -> Sheet -> area -> controller
            // -> closure -> Session is a cycle that `window.close()` cannot
            // break. Measured before this teardown: 152 MB retained per
            // screenshot, 5.99 GiB of swap after 49 h of ordinary use.
            //
            // Order matters. Drop the draw func first (it owns the texture
            // and an Arc of the image), then the controllers (they own the
            // Rc<Session>), then unparent the child tree.
            sheet.area.clear_draw_func();
            // Both widgets carry controllers that captured `Rc<Session>`:
            // the drag and motion controllers on the area, and the key
            // controller on the window (Escape / Enter). Missing either one
            // leaves the cycle intact and one full copy of every output
            // behind, which measured 50 MB on this display pair.
            //
            // Only the ones `wire` added (`Sheet::controllers`), and on the
            // next idle: this runs from inside the key controller's own
            // handler (Escape, Enter), and removing a controller while it
            // dispatches, or removing GTK's own from the window, crashed the
            // process on the next event.
            let ours = std::mem::take(&mut *sheet.controllers.borrow_mut());
            let root = sheet.surface.root().clone();
            glib::idle_add_local_once(move || {
                for (widget, controller) in ours {
                    if controller.widget().as_ref() == Some(&widget) {
                        widget.remove_controller(&controller);
                    }
                }
                swaypplet_ui::ui::clear_children(&root);
            });
            // The window itself goes with the Surface, when the session
            // drops: the cycle above is what used to keep it.
        }
        done(selection);
    }

    fn cancel(&self) {
        self.answer(None);
    }

    /// The whole output, uncropped.
    fn whole(&self, index: usize) {
        let sheet = &self.sheets[index];
        self.answer(Some(Selection {
            output: sheet.output.clone(),
            image: Image::clone(&sheet.image),
            area: None,
        }));
    }

    /// Resolve a finished drag into a crop.
    ///
    /// A click that never moved is not an empty selection but a request for
    /// the whole output — the same gesture slurp treats as a cancel, which is
    /// the wrong default for a button labelled "screenshot".
    fn finish(&self, index: usize, mode: Mode, from: (f64, f64), to: (f64, f64)) {
        let sheet = &self.sheets[index];

        if mode == Mode::Pick {
            // A one-pixel crop carries the colour, so the picker and the
            // region share one result type; the caller reads `pixel(0, 0)`.
            let (px, py) = to_buffer(from, sheet.ratio());
            let image = sheet.image.crop(px as i32, py as i32, 1, 1);
            self.answer((!image.pixels.is_empty()).then(|| Selection {
                output: sheet.output.clone(),
                image,
                area: None,
            }));
            return;
        }

        let rect = Some((from.0, from.1, to.0, to.1));
        let (w, h) = (
            f64::from(sheet.area.width()),
            f64::from(sheet.area.height()),
        );
        match normalized(&rect, w, h) {
            Some((x, y, rw, rh)) => {
                let (sx, sy) = sheet.ratio();
                let (bx, by) = to_buffer((x, y), (sx, sy));
                let image = sheet.image.crop(
                    bx as i32,
                    by as i32,
                    (rw * sx).round() as u32,
                    (rh * sy).round() as u32,
                );
                if image.pixels.is_empty() {
                    self.answer(None);
                } else {
                    self.answer(Some(Selection {
                        output: sheet.output.clone(),
                        image,
                        area: Some((x, y, rw, rh)),
                    }));
                }
            }
            None => self.whole(index),
        }
    }
}

/// Logical widget coordinates to the buffer pixels the capture is in.
fn to_buffer((x, y): (f64, f64), (sx, sy): (f64, f64)) -> (u32, u32) {
    (
        (x * sx).round().max(0.0) as u32,
        (y * sy).round().max(0.0) as u32,
    )
}

/// Buffer pixels per logical pixel, measured from the capture against the
/// surface showing it.
///
/// Asking GDK gives the wrong answer on a fractionally scaled output:
/// `scale_factor()` is an integer, so Sway's 1.5 comes back as 2 and every
/// crop lands 4/3 too large, drifting further from the drag the nearer the
/// pointer gets to the far edge. A 3840×2160 capture on a 2560×1440 surface
/// says 1.5 without anyone having to ask.
///
/// Per axis, because a capture whose aspect ratio disagrees with its surface
/// should skew the crop the same way the `ContentFit::Fill` picture skews the
/// image the user is dragging on.
fn ratio((bw, bh): (f64, f64), w: f64, h: f64) -> (f64, f64) {
    let sx = if w > 0.0 { bw / w } else { 1.0 };
    let sy = if h > 0.0 { bh / h } else { 1.0 };
    (sx, sy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_normalizes_whichever_way_it_was_drawn() {
        let up_left = normalized(&Some((90.0, 80.0, 10.0, 20.0)), 100.0, 100.0);
        let down_right = normalized(&Some((10.0, 20.0, 90.0, 80.0)), 100.0, 100.0);
        assert_eq!(up_left, Some((10.0, 20.0, 80.0, 60.0)));
        assert_eq!(up_left, down_right);
    }

    #[test]
    fn a_click_without_a_drag_is_not_a_rectangle() {
        assert_eq!(
            normalized(&Some((10.0, 10.0, 10.0, 10.0)), 100.0, 100.0),
            None
        );
    }

    #[test]
    fn a_drag_off_the_edge_stays_on_the_output() {
        let r = normalized(&Some((50.0, 50.0, 300.0, 300.0)), 100.0, 100.0);
        assert_eq!(r, Some((50.0, 50.0, 50.0, 50.0)));
    }

    #[test]
    fn logical_coordinates_scale_up_to_buffer_pixels() {
        assert_eq!(to_buffer((10.0, 20.0), (2.0, 2.0)), (20, 40));
        assert_eq!(to_buffer((10.0, 20.0), (1.0, 1.0)), (10, 20));
    }

    #[test]
    fn a_fractional_output_measures_its_own_ratio() {
        // 3840×2160 captured, shown on a 2560×1440 surface: Sway scale 1.5,
        // which gdk::Monitor::scale_factor() would have called 2.
        assert_eq!(ratio((3840.0, 2160.0), 2560.0, 1440.0), (1.5, 1.5));
        assert_eq!(to_buffer((1000.0, 500.0), (1.5, 1.5)), (1500, 750));
    }

    #[test]
    fn an_integer_output_is_unchanged() {
        assert_eq!(ratio((2880.0, 1800.0), 1440.0, 900.0), (2.0, 2.0));
    }

    #[test]
    fn an_unmapped_surface_does_not_divide_by_zero() {
        assert_eq!(ratio((3840.0, 2160.0), 0.0, 0.0), (1.0, 1.0));
    }
}
