//! Live pictures of workspaces: the picture itself, for `view.rs` (a pin,
//! the bar's peek) and the pins popover.
//!
//! A picture is composed, not captured whole. Every window on the workspace
//! gets a [`LivePicture`] at the spot `scene.rs` computed, scaled into the
//! tile's fixed preview box, on a plain ground. Frames from `live.rs` land on
//! those pictures by window identifier, so each window updates on its own and
//! an idle one costs nothing after its first frame.
//!
//! Until a window's first frame arrives, its spot shows the app icon on a
//! plain panel. That is also what stays when a capture never arrives, so a
//! slow client degrades the tile and does not blank it.
//!

use std::collections::{HashMap, HashSet};

use gtk4::prelude::*;
use gtk4::{gdk, glib};

use super::live::{Crop, Frame, Want};
use super::pace::Due;
use super::scene::{self, Scene};
use posture_ui::window_view::{Shape, View};

/// Where a picture that is gone shows its window.
const NOTHING: Shape = Shape {
    w: 0.0,
    h: 0.0,
    radii: [0.0; 4],
};

/// Every picture a window's frames land on, by window identifier. Each
/// workspace view keeps one, fed through `feed.rs`.
#[derive(Default)]
pub struct Live {
    pictures: HashMap<String, Vec<LivePicture>>,
    /// The windows in the order their pictures were added, bottom first.
    order: Vec<String>,
    /// Neither reads nor feeds [`LAST`] ([`Live::private`]).
    private: bool,
}

/// Most windows kept in [`LAST`]; past it the cache starts over, which only
/// costs a grey box until each window next draws.
const LAST_MAX: usize = 64;

thread_local! {
    /// The last picture of every window any surface has shown, by window.
    ///
    /// The compositor sends a frame only when a window has damage, so a
    /// capture started again for an idle window - a launcher row rebuilt on
    /// the next keystroke, a pin that followed focus to another output, the
    /// peek opened a second time - gets no first frame, and its picture
    /// stayed the grey placeholder until the window next drew. A new picture
    /// starts from this instead. Thumbnails, so the memory is small.
    static LAST: std::cell::RefCell<HashMap<String, gdk::Texture>> =
        std::cell::RefCell::new(HashMap::new());
}

impl Live {
    /// Pictures that stay out of [`LAST`]: for large ones, which it would
    /// hold on to long after they are gone, and which its thumbnails would
    /// not fill.
    pub fn private() -> Live {
        Live {
            private: true,
            ..Live::default()
        }
    }

    /// Every window identifier drawn, for the capture to ask for.
    pub fn window_ids(&self) -> Vec<String> {
        self.pictures.keys().cloned().collect()
    }

    /// What to capture for every window drawn: each cut to the largest box
    /// any of its pictures is drawn in, in device pixels (its own device
    /// box, or its size at `scale` device pixels to one of GTK's), and to
    /// `crop` of it when given.
    pub fn wants(&self, crop: Option<Crop>, scale: f64) -> Vec<Want> {
        self.pictures
            .iter()
            .map(|(id, pics)| {
                let (w, h) = pics.iter().fold((1, 1), |(w, h), p| {
                    let (pw, ph) = p
                        .device_box()
                        .unwrap_or_else(|| draw_size(p.width_request(), p.height_request(), scale));
                    (w.max(pw), h.max(ph))
                });
                Want {
                    id: id.clone(),
                    crop,
                    size: (w, h),
                }
            })
            .collect()
    }

    /// Device pixels to one of GTK's where the pictures are drawn, from the
    /// first one on a surface; 1 before any is.
    pub fn device_scale(&self) -> f64 {
        self.pictures
            .values()
            .flatten()
            .find(|p| p.native().is_some())
            .map_or(1.0, device_scale)
    }

    /// Register a picture for a window's frames, drawn by the caller. It
    /// starts from the window's last picture, when one was ever shown.
    pub fn add(&mut self, id: String, picture: LivePicture) {
        let last = (!self.private)
            .then(|| LAST.with(|l| l.borrow().get(&id).cloned()))
            .flatten();
        if let Some(texture) = last {
            picture.set_texture(texture);
            // Not parented yet: the caller appends it after this returns.
            let weak = picture.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(parent) = weak.upgrade().and_then(|p| p.parent()) {
                    parent.add_css_class("live");
                }
            });
        }
        if !self.pictures.contains_key(&id) {
            self.order.push(id.clone());
        }
        self.pictures.entry(id).or_default().push(picture);
    }

    /// Let the compositor draw every window where its pictures are, a piece
    /// of it when `piece` says so: the piece, and the window's size. `None`
    /// when it cannot, or there is nothing to draw.
    pub fn draw_by_compositor(&self, piece: Option<(Crop, (i32, i32))>) -> Option<Vec<View>> {
        let source = piece.map(|((x, y, w, h), (ww, wh))| {
            let (ww, wh) = (f64::from(ww), f64::from(wh));
            [x * ww, y * wh, w * ww, h * wh]
        });
        // A screen is no window: it is captured, and all with it.
        if self
            .order
            .iter()
            .any(|id| id.starts_with(super::live::OUTPUT))
        {
            return None;
        }
        let mut views = Vec::new();
        for id in &self.order {
            for picture in &self.pictures[id] {
                let weak = picture.downgrade();
                let shape = move || weak.upgrade().map_or(NOTHING, |p| p.shape());
                views.push(View::new(picture, id, source, shape)?);
                // A window can be see-through: nothing may lie under it.
                picture.clear_texture();
                if let Some(slot) = picture.parent() {
                    slot.add_css_class("drawn");
                }
            }
        }
        (!views.is_empty()).then_some(views)
    }

    /// Put a frame on every picture of its window, and hand back the
    /// texture it became, for a caller that keeps the last one.
    pub fn frame(&self, mut frame: Frame) -> Option<gdk::Texture> {
        if !self.pictures.contains_key(&frame.id) {
            return None;
        }
        let due = Due::new(std::mem::take(&mut frame.permits));
        let (id, texture) = if self.private {
            texture(frame)
        } else {
            remember(frame)
        }?;
        self.show_due(&id, &texture, &due);
        Some(texture)
    }

    /// Put a texture on every picture of a window.
    pub fn show(&self, id: &str, texture: &gdk::Texture) {
        self.show_due(id, texture, &Due::default());
    }

    /// [`Self::show`] for a live frame: the first picture to paint it lets
    /// the next one be asked for.
    pub fn show_due(&self, id: &str, texture: &gdk::Texture, due: &Due) {
        let Some(pics) = self.pictures.get(id) else {
            return;
        };
        for pic in pics {
            pic.set_frame(texture.clone(), due.clone());
            // The icon under it stops being visible once there are pixels;
            // the class lets the stylesheet drop the placeholder's panel too.
            if let Some(parent) = pic.parent() {
                parent.add_css_class("live");
            }
        }
    }
}

/// A box `w` by `h` in GTK's pixels, in device pixels at `scale`. Rounded
/// up, so a fractional scale never cuts a frame below what it is drawn at.
fn draw_size(w: i32, h: i32, scale: f64) -> (u32, u32) {
    let px = |v: i32| (f64::from(v.max(1)) * scale.max(1.0)).ceil() as u32;
    (px(w), px(h))
}

/// Device pixels to one of GTK's where `widget` is drawn: its surface's
/// scale, fractional when the output is, or the whole-number scale factor
/// before it has a surface.
pub fn device_scale(widget: &impl IsA<gtk4::Widget>) -> f64 {
    widget
        .native()
        .and_then(|n| n.surface())
        .map_or(f64::from(widget.scale_factor()), |s| s.scale())
}

/// A frame as a texture, and the window it is of.
///
/// `None` when GTK would not take the frame's dmabuf; live frames then
/// stop for a while (`gpu::refuse`), and the pictures keep what they had.
pub fn texture(frame: Frame) -> Option<(String, gdk::Texture)> {
    if super::gpu::refused_until().is_some() {
        // Dropped: its output buffer goes back at once.
        return None;
    }
    let texture = match frame.buffer.into_texture() {
        Ok(texture) => texture,
        Err(e) => {
            super::gpu::refuse(&e);
            return None;
        }
    };
    Some((frame.id, texture))
}

/// [`texture`], kept as its window's last picture ([`LAST`]).
pub fn remember(frame: Frame) -> Option<(String, gdk::Texture)> {
    let (id, texture) = texture(frame)?;
    LAST.with(|l| {
        let mut last = l.borrow_mut();
        if last.len() >= LAST_MAX && !last.contains_key(&id) {
            last.clear();
        }
        last.insert(id.clone(), texture.clone());
    });
    Some((id, texture))
}

pub use posture_ui::ui::corners::Radius as Corners;

/// The corners of a `w` by `h` slot at `(x, y)` that lie on the corners of
/// `bounds` (left, top, right, bottom): the windows' own extent, top left
/// first and clockwise.
///
/// The windows' extent, not the box's: sway's gaps keep every window off
/// the workspace's edges, and `scene::fit` centres a workspace whose aspect
/// is not the box's, so a window almost never reaches the box's corner, and
/// a picture measured against the box kept all its corners square.
fn outer_corners(
    (x, y): (f64, f64),
    (w, h): (i32, i32),
    bounds: (f64, f64, f64, f64),
) -> [bool; 4] {
    let (bl, bt, br, bb) = bounds;
    // A slot is rounded down to whole GTK pixels (`on_grid`), so its far
    // edge can stop a pixel short of the extent's.
    let left = x < bl + 1.0;
    let top = y < bt + 1.0;
    let right = x + f64::from(w) > br - 1.5;
    let bottom = y + f64::from(h) > bb - 1.5;
    [top && left, top && right, bottom && right, bottom && left]
}

/// The corner radii, top left first and clockwise, that keep a `w` by `h`
/// piece at `(x, y)` inside a box whose corners are `radius` round: the
/// whole radius in the box's corner, less by as much as the piece is in from
/// the nearer edge, none from there on.
fn inner_corners(
    (x, y): (f64, f64),
    (w, h): (i32, i32),
    (bw, bh): (i32, i32),
    radius: f32,
) -> [f32; 4] {
    let left = x;
    let top = y;
    let right = f64::from(bw) - x - f64::from(w);
    let bottom = f64::from(bh) - y - f64::from(h);
    let cap = w.min(h) as f32 / 2.0;
    [(left, top), (right, top), (right, bottom), (left, bottom)]
        .map(|(a, b)| (radius - a.min(b).max(0.0) as f32).clamp(0.0, cap.max(0.0)))
}

/// A window's slot in a picture: its corner and its size.
type Slot = ((f64, f64), (i32, i32));

/// The extent of `slots`: left, top, right, bottom.
fn extent(slots: &[Slot]) -> (f64, f64, f64, f64) {
    slots.iter().fold(
        (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ),
        |(l, t, r, b), &((x, y), (w, h))| {
            (
                l.min(x),
                t.min(y),
                r.max(x + f64::from(w)),
                b.max(y + f64::from(h)),
            )
        },
    )
}

/// A live picture of a workspace in a box of `w` by `h`: every window at
/// its place (`scene::fit`), each registered in `live` for its frames. An
/// empty or vanished workspace says so.
///
/// The picture is one rounded shape: the windows' corners on their own
/// extent's corners take `corners`, concentric with the card it sits in
/// (`Corners::Tile` in a card's corner, `Corners::Mark` in a row), and the
/// corners where windows meet stay square. A square picture in a round card
/// read as a screenshot pasted in.
///
/// Windows are placed on the device grid at `scale`, not on GTK's: a
/// rectangle rounded to whole GTK pixels was up to a device pixel off the
/// window's shape at 2x, and its frame, contained in it, left a sliver of
/// panel at one edge. Each picture carries its box in device pixels, which
/// the capture is cut to and the frame is drawn in.
pub fn preview(
    scene: Option<&Scene>,
    w: i32,
    h: i32,
    scale: f64,
    corners: Corners,
    live: &mut Live,
) -> gtk4::Widget {
    // No clip anywhere in a picture: GTK draws a clipped node through an
    // offscreen, which is where resolution goes missing (see
    // `LivePicture::snapshot` for the one that did). So the box is a plain
    // `Fixed`, and every window is kept inside it by arithmetic instead:
    // `scene::fit` never crops, and the rectangle is clamped here against
    // rounding and the 4 px floor, so the `Fixed` never asks for more than
    // `w` by `h`.
    let fixed = gtk4::Fixed::new();
    fixed.add_css_class("jump-preview");
    fixed.set_size_request(w, h);
    fixed.set_halign(gtk4::Align::Center);
    fixed.set_valign(gtk4::Align::Start);

    match scene {
        Some(scene) if !scene.windows.is_empty() => {
            let (s, dx, dy) = scene::fit(scene.width, scene.height, w, h);
            let placed: Vec<_> = scene
                .windows
                .iter()
                .map(|win| {
                    let rect = (
                        dx + f64::from(win.x) * s,
                        dy + f64::from(win.y) * s,
                        f64::from(win.w) * s,
                        f64::from(win.h) * s,
                    );
                    on_grid(rect, w, h, scale)
                })
                .collect();
            let bounds = extent(
                &placed
                    .iter()
                    .map(|&(at, size, _)| (at, size))
                    .collect::<Vec<_>>(),
            );
            for (win, &((x, y), (lw, lh), (dw, dh))) in scene.windows.iter().zip(&placed) {
                let outer = outer_corners((x, y), (lw, lh), bounds);
                let (slot, pic) = window_slot(&win.app, lw, lh, corners, outer);
                pic.set_device_box(dw, dh);
                fixed.put(&slot, x, y);
                if let Some(id) = &win.id {
                    live.add(id.clone(), pic);
                }
            }
        }
        _ => {
            let empty = gtk4::Label::new(Some("empty"));
            posture_ui::ui::set_text_style(
                &empty,
                posture_ui::ui::Text::Label,
                posture_ui::ui::Tone::Faint,
            );
            empty.set_size_request(w, h);
            fixed.put(&empty, 0.0, 0.0);
        }
    }
    fixed.upcast()
}

/// A live picture of a whole screen that has a surface of ours on it, in a
/// box of `w` by `h`: `still`, one frame of the screen from before the
/// surface was there, with the live windows of `scene` over it at their
/// places in `screen` (its rectangle in the layout).
///
/// Not a capture of the screen: that has the surface in it, which has the
/// picture in it, and every frame of it would be cause for the next. A
/// window that reaches past the screen's edge stays in the still.
///
/// The windows in `covered` are plain, as a share of the screen has them.
pub fn desktop(
    scene: Option<&Scene>,
    screen: (i32, i32, i32, i32),
    (w, h): (i32, i32),
    scale: f64,
    still: Option<&gdk::Texture>,
    covered: &HashSet<String>,
    live: &mut Live,
) -> gtk4::Widget {
    let fixed = gtk4::Fixed::new();
    fixed.add_css_class("jump-preview");
    fixed.set_size_request(w, h);

    let ground = posture_ui::ui::vbox(0);
    posture_ui::ui::corners::adopt(&ground, Corners::Tile, [true; 4]);
    posture_ui::ui::placeholder::adopt(&ground);
    ground.set_size_request(w, h);
    fixed.put(&ground, 0.0, 0.0);
    if let Some(still) = still {
        let picture = LivePicture::new();
        picture.set_size_request(w, h);
        picture.set_corners([Corners::Tile.px(); 4]);
        picture.set_texture(still.clone());
        fixed.put(&picture, 0.0, 0.0);
    }

    let (sx, sy, sw, sh) = screen;
    let s = f64::from(w) / f64::from(sw.max(1));
    for win in scene.iter().flat_map(|scene| &scene.windows) {
        let (Some(id), Some(scene)) = (&win.id, scene) else {
            continue;
        };
        let (x, y) = (scene.x + win.x - sx, scene.y + win.y - sy);
        let covered = covered.contains(id);
        // The still has the private window in it, also one past the edge.
        let (x, y, ww, wh) = if covered {
            let (left, top) = (x.clamp(0, sw), y.clamp(0, sh));
            let (right, bottom) = ((x + win.w).clamp(0, sw), (y + win.h).clamp(0, sh));
            (left, top, right - left, bottom - top)
        } else {
            (x, y, win.w, win.h)
        };
        if ww <= 0 || wh <= 0 {
            continue;
        }
        if x < 0 || y < 0 || x + ww > sw || y + wh > sh {
            continue;
        }
        let rect = (
            f64::from(x) * s,
            f64::from(y) * s,
            f64::from(ww) * s,
            f64::from(wh) * s,
        );
        let (at, size, (dw, dh)) = on_grid(rect, w, h, scale);
        if covered {
            let cover = posture_ui::ui::vbox(0);
            // Round only where the picture is, or the still shows at a corner.
            let round = inner_corners(at, size, (w, h), Corners::Tile.px())
                .map(|r| r >= Corners::Tile.px());
            posture_ui::ui::corners::adopt(&cover, Corners::Tile, round);
            posture_ui::ui::placeholder::adopt(&cover);
            cover.set_size_request(size.0, size.1);
            fixed.put(&cover, at.0, at.1);
            continue;
        }
        let picture = LivePicture::new();
        picture.set_size_request(size.0, size.1);
        picture.set_device_box(dw, dh);
        picture.set_corners(inner_corners(at, size, (w, h), Corners::Tile.px()));
        fixed.put(&picture, at.0, at.1);
        live.add(id.clone(), picture);
    }
    fixed.upcast()
}

/// A window's rectangle in whole pixels, at least 4 by 4 so a tiny float is
/// still a mark, and inside the `w` by `h` box.
fn place_in((x, y, ww, wh): (f64, f64, f64, f64), w: i32, h: i32) -> (i32, i32, i32, i32) {
    let ww = (ww.round() as i32).clamp(4.min(w), w);
    let wh = (wh.round() as i32).clamp(4.min(h), h);
    let x = (x.round() as i32).clamp(0, w - ww);
    let y = (y.round() as i32).clamp(0, h - wh);
    (x, y, ww, wh)
}

/// A window's rectangle in a `w` by `h` box, in GTK's pixels, placed on the
/// device grid at `scale`: its corner in GTK's pixels (on a device pixel),
/// its slot in whole GTK pixels, and its box in device pixels.
///
/// The slot is the device box rounded down, so the preview never asks for
/// more than `w` by `h`; the picture draws its whole device box from the
/// slot's corner, past the slot by less than one of GTK's pixels, and
/// nothing clips it (see `preview`).
fn on_grid(
    rect: (f64, f64, f64, f64),
    w: i32,
    h: i32,
    scale: f64,
) -> ((f64, f64), (i32, i32), (u32, u32)) {
    let scale = scale.max(1.0);
    let device = |v: i32| (f64::from(v) * scale).floor() as i32;
    let (x, y, dw, dh) = place_in(
        (
            rect.0 * scale,
            rect.1 * scale,
            rect.2 * scale,
            rect.3 * scale,
        ),
        device(w),
        device(h),
    );
    let slot = |v: i32| ((f64::from(v) / scale).floor() as i32).max(1);
    (
        (f64::from(x) / scale, f64::from(y) / scale),
        (slot(dw), slot(dh)),
        (dw as u32, dh as u32),
    )
}

/// A window's spot: the app icon on a panel, with the live picture over it.
/// The corners on the picture's own corners (`outer`) take `corners`, the
/// rest stay square; the panel and the frame both follow.
fn window_slot(
    app: &str,
    w: i32,
    h: i32,
    corners: Corners,
    outer: [bool; 4],
) -> (gtk4::Overlay, LivePicture) {
    let panel = posture_ui::ui::vbox(0);
    posture_ui::ui::corners::adopt(&panel, corners, outer);
    posture_ui::ui::placeholder::adopt(&panel);
    panel.add_css_class("jump-window-panel");
    panel.set_size_request(w, h);
    let icon = gtk4::Image::from_icon_name(&icon_name(app));
    icon.set_pixel_size((w.min(h) / 2).clamp(12, 40));
    icon.set_vexpand(true);
    icon.set_valign(gtk4::Align::Center);
    panel.append(&icon);

    let pic = LivePicture::new();
    pic.set_size_request(w, h);
    // Never more than half the slot, or a small window's corners overlap.
    let cap = (w.min(h) as f32 / 2.0).max(0.0);
    pic.set_corners(outer.map(|on| if on { corners.px().min(cap) } else { 0.0 }));

    let slot = gtk4::Overlay::new();
    slot.add_css_class("jump-window");
    posture_ui::ui::corners::adopt(&slot, corners, outer);
    // No shadow (`ui::lifted`): a slot's shadow showed only inside its own
    // square, so all it drew was a dark plate in the rounded corners'
    // cut-outs, square behind the round window. And a pin and the peek
    // sit on glass, which takes no shadows (card.css).
    slot.set_child(Some(&panel));
    slot.add_overlay(&pic);
    (slot, pic)
}

fn icon_name(app: &str) -> String {
    let lower = app.to_lowercase();
    let known = gdk::Display::default()
        .map(|display| gtk4::IconTheme::for_display(&display).has_icon(&lower))
        .unwrap_or(false);
    if known {
        lower
    } else {
        "application-x-executable".to_string()
    }
}

/// Where a `tw` by `th` frame is drawn in a `w` by `h` picture on a surface
/// at `scale`, and whether it lands one frame pixel to one device pixel.
///
/// The worker cuts a frame to fit the picture in device pixels
/// (`live::out_size`), so it is drawn at its own size: one pixel to one,
/// from a corner on the device grid, with nothing for a filter to blend.
/// Stretched to fill instead, a frame one pixel short of the box was scaled
/// by 491/492 and centred on a half pixel, and the linear filter blurred
/// all of it. A frame larger than the box (a window grown since it was
/// cut) is contained: shown whole, with a sliver of the panel beside it
/// when its aspect differs from sway's rect.
fn placed((w, h): (f32, f32), (tw, th): (f32, f32), scale: f32) -> ((f32, f32, f32, f32), bool) {
    let scale = scale.max(1.0);
    let (nw, nh) = (tw / scale, th / scale);
    let exact = nw <= w + 1e-3 && nh <= h + 1e-3;
    let (dw, dh) = if exact {
        (nw, nh)
    } else {
        let s = (w / tw).min(h / th);
        (tw * s, th * s)
    };
    let snap = |v: f32| (v * scale).round() / scale;
    ((snap((w - dw) / 2.0), snap((h - dh) / 2.0), dw, dh), exact)
}

#[cfg(test)]
mod tests {
    use super::{
        Due, LivePicture, draw_size, extent, inner_corners, on_grid, outer_corners, place_in,
        placed,
    };
    use gtk4::prelude::*;
    use gtk4::{gdk, glib};

    #[test]
    fn only_the_windows_on_the_pictures_corners_take_its_radius() {
        // Two windows side by side in a 400 by 250 picture, the right one
        // a pixel short of the edge after rounding down.
        let whole = (0.0, 0.0, 400.0, 250.0);
        assert_eq!(
            outer_corners((0.0, 0.0), (199, 250), whole),
            [true, false, false, true]
        );
        assert_eq!(
            outer_corners((200.5, 0.0), (199, 250), whole),
            [false, true, true, false]
        );
        // A floating window in the middle touches none.
        assert_eq!(outer_corners((100.0, 60.0), (200, 120), whole), [false; 4]);
        // One window that is the whole picture takes all four.
        assert_eq!(outer_corners((0.0, 0.0), (400, 250), whole), [true; 4]);
    }

    #[test]
    fn a_window_near_the_screens_corner_stays_inside_its_curve() {
        let r = |x, y| inner_corners((x, y), (100, 100), (400, 250), 20.0)[0];
        assert_eq!((r(0.0, 0.0), r(5.0, 8.0), r(30.0, 30.0)), (20.0, 15.0, 0.0));
        // Its corner is on or inside the box's own arc, in from both edges
        // by different amounts too.
        for (x, y) in [(5.0, 5.0), (3.0, 12.0), (0.0, 40.0), (14.0, 2.0)] {
            let r = f64::from(r(x, y));
            // The nearest its curve comes to the corner, along the diagonal.
            let reach = r * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
            let (px, py) = (x + reach, y + reach);
            let out = (20.0 - px).max(0.0).hypot((20.0 - py).max(0.0));
            assert!(out <= 20.0 + 1e-6, "{x} {y}: {out}");
        }
        // Along the far edges it is measured from those.
        assert_eq!(
            inner_corners((300.0, 150.0), (100, 100), (400, 250), 20.0),
            [0.0, 20.0, 20.0, 20.0]
        );
    }

    #[test]
    fn windows_inside_gaps_still_round_the_pictures_corners() {
        // sway's gaps, and a workspace centred in a box of another aspect:
        // two windows that reach no edge of the box still make the
        // picture's outline, so its corners are theirs.
        let slots = [((6.0, 20.0), (190, 210)), ((204.0, 20.0), (190, 210))];
        let bounds = extent(&slots);
        assert_eq!(bounds, (6.0, 20.0, 394.0, 230.0));
        assert_eq!(
            outer_corners(slots[0].0, slots[0].1, bounds),
            [true, false, false, true]
        );
        assert_eq!(
            outer_corners(slots[1].0, slots[1].1, bounds),
            [false, true, true, false]
        );
        // One window alone, inset: all four.
        let one = [((6.0, 20.0), (388, 210))];
        assert_eq!(outer_corners(one[0].0, one[0].1, extent(&one)), [true; 4]);
    }

    #[test]
    fn a_frame_cut_to_the_box_is_drawn_one_pixel_to_one_on_the_grid() {
        // 2x: a 396 by 491 frame in a 198 by 246 picture. Stretched, it was
        // 492 device pixels tall and began half a device pixel down.
        let ((x, y, w, h), exact) = placed((198.0, 246.0), (396.0, 491.0), 2.0);
        assert!(exact);
        assert_eq!((w * 2.0, h * 2.0), (396.0, 491.0));
        assert_eq!(((x * 2.0).fract(), (y * 2.0).fract()), (0.0, 0.0));
        // 1.5x: the corner still falls on a device pixel.
        let ((x, y, _, _), exact) = placed((200.0, 125.0), (297.0, 186.0), 1.5);
        assert!(exact);
        assert!((x * 1.5 - (x * 1.5).round()).abs() < 1e-4);
        assert!((y * 1.5 - (y * 1.5).round()).abs() < 1e-4);
    }

    #[test]
    fn a_frame_larger_than_the_box_is_contained() {
        let ((x, y, w, h), exact) = placed((200.0, 125.0), (800.0, 400.0), 2.0);
        assert!(!exact);
        assert_eq!((w, h), (200.0, 100.0));
        assert_eq!((x, y), (0.0, 12.5));
    }

    #[test]
    fn a_window_is_placed_on_the_device_grid() {
        // At 2x, a window 180.3 by 100.6 at 10.3, 20.2: to the nearest
        // device pixel, where whole GTK pixels were up to one device pixel
        // off each way.
        let ((x, y), slot, device) = on_grid((10.3, 20.2, 180.3, 100.6), 400, 250, 2.0);
        assert_eq!(device, (361, 201));
        assert_eq!((x, y), (10.5, 20.0));
        assert_eq!(slot, (180, 100));
        // At the box's edge the slot, rounded down, stays inside it.
        let ((x, _), (sw, _), (dw, _)) = on_grid((219.7, 0.0, 180.3, 50.0), 400, 250, 2.0);
        assert!(x + f64::from(sw) <= 400.0);
        assert!(x * 2.0 + f64::from(dw) <= 800.0);
        // 1.5x: the corner is on a device pixel.
        let ((x, y), _, _) = on_grid((10.3, 20.2, 100.0, 60.0), 400, 250, 1.5);
        assert_eq!(((x * 1.5).fract(), (y * 1.5).fract()), (0.0, 0.0));
    }

    #[test]
    fn a_draw_box_is_in_device_pixels_rounded_up() {
        assert_eq!(draw_size(200, 125, 2.0), (400, 250));
        assert_eq!(draw_size(201, 125, 1.5), (302, 188));
        // Never below one pixel, never below 1x.
        assert_eq!(draw_size(0, -3, 0.5), (1, 1));
    }

    #[test]
    fn a_window_is_kept_inside_the_box() {
        // Rounding up at the right edge.
        assert_eq!(
            place_in((219.6, 0.0, 220.6, 100.0), 440, 275),
            (219, 0, 221, 100)
        );
        // The 4 px floor at the bottom edge.
        assert_eq!(place_in((10.0, 274.0, 1.0, 1.0), 440, 275), (10, 271, 4, 4));
        // A window as big as the box.
        assert_eq!(
            place_in((0.0, 0.0, 440.4, 275.4), 440, 275),
            (0, 0, 440, 275)
        );
    }

    /// A row out of view is drawn by GTK and clipped away: it must not ask
    /// for frames, and must go on by itself once it is scrolled in.
    #[test]
    fn a_picture_scrolled_out_of_view_asks_for_no_frames() {
        use crate::jump::pace::{Bell, Gate};
        posture_ui::gtk_test::run("scrolled-out live picture", || {
            let texture = || {
                let bytes = glib::Bytes::from_owned(vec![255u8; 4 * 4 * 4]);
                gdk::MemoryTexture::new(4, 4, gdk::MemoryFormat::R8g8b8a8, &bytes, 16)
                    .upcast::<gdk::Texture>()
            };
            let list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            let pictures = [(); 2].map(|()| {
                let picture = LivePicture::new();
                picture.set_size_request(100, 100);
                list.append(&picture);
                // Far apart, so the second starts below the edge.
                let gap = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
                gap.set_size_request(100, 400);
                list.append(&gap);
                picture
            });
            let view = gtk4::ScrolledWindow::new();
            view.set_child(Some(&list));
            view.set_propagate_natural_height(false);
            view.set_size_request(120, 150);
            view.set_valign(gtk4::Align::Start);
            view.set_vexpand(false);
            let window = gtk4::Window::new();
            window.set_child(Some(&view));
            window.present();
            let gates = [(); 2].map(|()| Gate::new(Bell::new().unwrap()));
            for (picture, gate) in pictures.iter().zip(&gates) {
                while gate.open() {
                    picture.set_frame(texture(), Due::new(vec![gate.take()]));
                }
            }
            posture_ui::gtk_test::wait_until("the one in view is painted", || gates[0].open());
            posture_ui::gtk_test::settle(200);
            assert!(!gates[1].open(), "it asked for frames out of view");
            view.vadjustment().set_value(450.0);
            posture_ui::gtk_test::wait_until("scrolled in, it goes on", || gates[1].open());
            window.destroy();
        });
    }
}

mod picture_imp {
    use std::cell::RefCell;

    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use gtk4::{gdk, glib, graphene, gsk};

    use super::Due;

    #[derive(Default)]
    pub struct LivePicture {
        pub texture: RefCell<Option<gdk::Texture>>,
        /// The box the frame is drawn in, in device pixels, when the caller
        /// placed the picture on the device grid (`preview`); otherwise the
        /// widget's own size.
        pub device_box: std::cell::Cell<Option<(u32, u32)>>,
        /// Corner radii, top left first and clockwise; all 0 is square.
        pub corners: std::cell::Cell<[f32; 4]>,
        /// What the frames set since the last paint hold.
        pub due: RefCell<Vec<Due>>,
        /// The scrolled window it is in, while mapped, and what listens to
        /// its scrolling.
        pub scrolled: RefCell<Option<(gtk4::ScrolledWindow, Vec<glib::SignalHandlerId>)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LivePicture {
        const NAME: &'static str = "PostureLivePicture";
        type Type = super::LivePicture;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for LivePicture {}

    impl LivePicture {
        /// Whether any of it is inside the scrolled window it is in.
        fn in_view(&self) -> bool {
            let scrolled = self.scrolled.borrow();
            let Some((view, _)) = &*scrolled else {
                return true;
            };
            self.obj().compute_bounds(view).is_none_or(|b| {
                let (w, h) = (view.width() as f32, view.height() as f32);
                b.x() < w && b.y() < h && b.x() + b.width() > 0.0 && b.y() + b.height() > 0.0
            })
        }
    }

    impl WidgetImpl for LivePicture {
        fn map(&self) {
            self.parent_map();
            let obj = self.obj();
            let Some(view) = obj
                .ancestor(gtk4::ScrolledWindow::static_type())
                .and_downcast::<gtk4::ScrolledWindow>()
            else {
                return;
            };
            // GTK keeps what a row drew and only moves it when the list
            // scrolls. A picture that comes into view has to paint again to
            // ask for the frames it did without.
            let listeners = [view.vadjustment(), view.hadjustment()]
                .iter()
                .map(|adjustment| {
                    let weak = obj.downgrade();
                    adjustment.connect_value_changed(move |_| {
                        if let Some(pic) = weak.upgrade()
                            && !pic.imp().due.borrow().is_empty()
                        {
                            pic.queue_draw();
                        }
                    })
                })
                .collect();
            self.scrolled.replace(Some((view, listeners)));
        }

        fn unmap(&self) {
            if let Some((view, listeners)) = self.scrolled.take() {
                for (adjustment, id) in [view.vadjustment(), view.hadjustment()]
                    .iter()
                    .zip(listeners)
                {
                    adjustment.disconnect(id);
                }
            }
            self.parent_unmap();
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            // Seen: the frames it was sent since the last paint make room
            // for the next. GTK draws a row that is scrolled out too, and
            // clips it away; that one is sent no more.
            if !self.due.borrow().is_empty() && self.in_view() {
                for due in self.due.take() {
                    due.painted();
                }
            }
            let Some(texture) = &*self.texture.borrow() else {
                return;
            };
            let obj = self.obj();
            let scale = super::device_scale(&*obj) as f32;
            let (w, h) = match self.device_box.get() {
                Some((bw, bh)) => (bw as f32 / scale.max(1.0), bh as f32 / scale.max(1.0)),
                None => (obj.width() as f32, obj.height() as f32),
            };
            let (tw, th) = (texture.width() as f32, texture.height() as f32);
            if w <= 0.0 || h <= 0.0 || tw <= 0.0 || th <= 0.0 {
                return;
            }
            let ((x, y, dw, dh), _) = super::placed((w, h), (tw, th), scale);
            // A plain texture node, never a scaled one. GTK 4.22's GPU
            // renderer draws a scaled texture node (`append_scaled_texture`,
            // any filter) through an offscreen at scale 1 and stretches that
            // onto the 2x surface: every live picture came out at half the
            // display's resolution, its pixels doubled, while the text
            // around it stayed sharp. A one-pixel checkerboard drawn one to
            // one showed it: a scaled node turned it white with moiré
            // (nearest) or flat grey (linear); a plain node keeps it
            // (dev/render.sh with PSTR_SCALE=2). One to one, a plain node
            // samples the frame's own pixels; contained, it filters linearly.
            //
            // The rounded clip is a clip, not an offscreen: the GPU renderer
            // draws a texture under a rounded clip in its own shader, one to
            // one (`dev/render.sh` with PSTR_SCALE=2 keeps the checkerboard).
            let corners = self.corners.get();
            let clipped = corners.iter().any(|r| *r > 0.0);
            if clipped {
                let size = |r: f32| graphene::Size::new(r, r);
                snapshot.push_rounded_clip(&gsk::RoundedRect::new(
                    graphene::Rect::new(0.0, 0.0, w, h),
                    size(corners[0]),
                    size(corners[1]),
                    size(corners[2]),
                    size(corners[3]),
                ));
            }
            snapshot.append_texture(texture, &graphene::Rect::new(x, y, dw, dh));
            if clipped {
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    /// A window's live frame, one frame pixel to one device pixel.
    ///
    /// Not a `GtkPicture`, which sizes and places its paintable itself:
    /// the frame is already cut to the picture's box in device pixels
    /// (`live.rs`), and is drawn at that size from a corner on the device
    /// grid (`placed`), as a plain texture node (`snapshot`, for why not a
    /// scaled one).
    pub struct LivePicture(ObjectSubclass<picture_imp::LivePicture>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl LivePicture {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Draw the frame in a box of `w` by `h` device pixels from the
    /// picture's corner, which may reach past its allocation by less than
    /// one of GTK's pixels.
    pub fn set_device_box(&self, w: u32, h: u32) {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        self.imp().device_box.set(Some((w.max(1), h.max(1))));
        self.queue_draw();
    }

    /// The box set by [`Self::set_device_box`].
    pub fn device_box(&self) -> Option<(u32, u32)> {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        self.imp().device_box.get()
    }

    /// The box a frame is drawn in, in the widget's own pixels, and its
    /// corners.
    fn shape(&self) -> Shape {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        let scale = device_scale(self).max(1.0);
        let (w, h) = match self.device_box() {
            Some((w, h)) => (f64::from(w) / scale, f64::from(h) / scale),
            None => (f64::from(self.width()), f64::from(self.height())),
        };
        Shape {
            w,
            h,
            radii: self.imp().corners.get().map(f64::from),
        }
    }

    fn clear_texture(&self) {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        if self.imp().texture.take().is_some() {
            self.queue_draw();
        }
    }

    /// Round the frame's corners, top left first and clockwise.
    pub fn set_corners(&self, corners: [f32; 4]) {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        self.imp().corners.set(corners);
        self.queue_draw();
    }

    pub fn set_texture(&self, texture: gdk::Texture) {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        self.imp().texture.replace(Some(texture));
        self.queue_draw();
    }

    /// [`Self::set_texture`] with a live frame's, whose permits are given
    /// back when it is painted. Those of a frame it replaces stay too.
    fn set_frame(&self, texture: gdk::Texture, due: Due) {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        self.imp().due.borrow_mut().push(due);
        self.set_texture(texture);
    }
}

impl Default for LivePicture {
    fn default() -> Self {
        Self::new()
    }
}
