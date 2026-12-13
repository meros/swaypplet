//! Gather / disperse: an experimental reveal in which a card breaks into
//! particles that drift apart and fade as it leaves, and condenses out of
//! them as it arrives.
//!
//! Three looks from one mechanism: [`Params::mist`] (the default: the card
//! condenses out of a faint haze in place and goes back into it),
//! [`Params::smoke`] (soft puffs that swell, blur, rise and sway together)
//! and [`Params::dust`] (crisp dots that fly apart).
//!
//! EXPERIMENT. The shell uses it only for the Helm, and only with
//! `SWAYPPLET_SCATTER=1` (`shell::Builder::scatter`, `anim::Reveal::scatter`);
//! `examples/scatter_lab.rs` is where it is tuned. See
//! `docs/research/scatter-reveal.md`.
//!
//! How it draws. At rest ([`ScatterBin::set_progress`] at 0) the child is
//! drawn as usual and this costs nothing. The first frame off rest renders
//! what the child draws once into a texture (at the device scale) and
//! measures which tiles of it hold anything: the picture. From then on the
//! particles are cut from that picture, each with its own offset, scale,
//! roundness and opacity. The soft looks also draw the live child, behind a
//! mask that erodes from the rim, for the part of the card still standing.
//! The picture is taken again when what the child draws changes size or
//! place, so the particles keep lining up with the live card.
//!
//! The motion is one function of progress `p` (0 = whole, 1 = gone), so an
//! exit plays `p` 0 -> 1 and an entrance plays the same frames 1 -> 0. Played
//! backwards, the exit's accelerate becomes the entrance's decelerate, which
//! is the pairing `docs/MOTION.md` asks for, without a second choreography.

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib, graphene, gsk};
use std::cell::{Cell, RefCell};

/// Whether the experiment is switched on for this process:
/// `SWAYPPLET_SCATTER=1` (read once). Off, nothing in the shell builds a
/// [`ScatterBin`].
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SWAYPPLET_SCATTER").is_ok_and(|v| v == "1"))
}

/// The surface alpha (compositor alpha modifier) to pair with mist progress
/// `p`: the whole element, glass included, materialises and dematerialises
/// together, decelerating in and accelerating out (`1 - accelerate(p)`, read
/// backwards on an entrance).
///
/// The modifier scales the frost and the mist alike, and there is no handle
/// on the frost alone. The standing card rides it with the glass; the
/// particles compensate: a bin told to ([`ScatterBin::set_compensate`])
/// multiplies the particles' alpha by the inverse of this, up to
/// [`GAIN_MAX`] and clamped at opaque, so the mist's structure still shows
/// while the element as a whole materialises. Tried and dropped: holding the frost back by alpha
/// (the mist went with it: nothing for 40 % of an entrance), and growing the
/// glass outline in late (a zoom).
pub fn surface_alpha(p: f64) -> f64 {
    1.0 - crate::anim::accelerate(p.clamp(0.0, 1.0))
}

/// The most the particles' alpha is raised to make up for the surface
/// alpha. Unbounded, a late exit's gain nears 50 and every puff denser than
/// the surface alpha flattens into a disc with a contour at that density;
/// capped, the last stretch of an exit fades the mist twice instead, which
/// reads as the mist thinning.
const GAIN_MAX: f64 = 4.0;

/// The widest the glass's soft edge gets, px.
const FEATHER_MAX: f64 = 48.0;

/// How soft the compositor's glass edge is at mist progress `p`, px
/// (`effect_shape`, protocol version 2). Hard at rest, as wide as
/// [`FEATHER_MAX`] by the time a third of the transition has gone, so the
/// glass loses its edge as soon as the card starts to leave and gets it back
/// only as the card settles. A compositor without feathers keeps the hard
/// edge.
pub fn feather(p: f64) -> f64 {
    FEATHER_MAX * smoothstep(0.0, 0.35, p.clamp(0.0, 1.0) as f32) as f64
}

/// The knobs. Every distance is in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Edge of one particle at rest.
    pub tile: f64,
    /// How far a rim particle travels by the time it is gone. Interior
    /// particles travel less, in proportion to how far from the centre they
    /// sit, so the card swells outward rather than translating.
    pub spread: f64,
    /// Random spread of the travel direction, 0 (straight out from the
    /// centre) to 1 (anywhere in the half-plane facing out).
    pub jitter: f64,
    /// Sideways component, as a fraction of the outward one: the cloud turns
    /// as it opens.
    pub swirl: f64,
    /// A drift every particle shares, added at full progress.
    pub drift_x: f64,
    pub drift_y: f64,
    /// Fraction of the timeline spent staggering starts. 0: every particle
    /// moves together; 0.6: the last one starts at 60 % and has 40 % to go.
    pub stagger: f64,
    /// What orders the stagger: 1 = strictly rim first (the card erodes
    /// inward as it leaves and condenses core-first as it arrives), 0 =
    /// random.
    pub rim_first: f64,
    /// Scale of a particle when it is gone: below 1 it is dust, above 1 a
    /// puff that swells as it thins.
    pub end_scale: f64,
    /// Corner roundness a particle reaches when it is gone, 0 (square) to 1
    /// (a dot): squares read as broken glass, dots as dust.
    pub round: f64,
    /// Maximum rotation, degrees.
    pub spin: f64,
    /// Opacity of one particle is `1 - q^fade`, q its own progress: below 1
    /// the particle dims early and travels mostly invisible, above it stays
    /// solid and blinks out late.
    pub fade: f64,
    /// Overlap between neighbouring tiles at rest, px, so a card barely off
    /// rest shows no seams.
    pub bleed: f64,
    /// How much a particle brightens as it leaves, 0..1 of white added to
    /// its colour: a dark card's dust otherwise reads as dirt.
    pub glow: f64,
    /// Blur a particle reaches when it is gone, px. Puffs that swell and
    /// soften overlap into one haze: the difference between smoke and dust.
    pub blur: f64,
    /// Buoyancy: how far up every particle has risen when it is gone, px,
    /// on the accelerating curve, so it lifts slowly and then goes.
    pub rise: f64,
    /// Sway amplitude, px. The phase follows position in the card, so
    /// neighbours sway together and the cloud forms wisps rather than noise.
    pub curl: f64,
    /// Sway cycles over a particle's life.
    pub curl_freq: f64,
    /// How far a particle's colour goes toward its own grey as it leaves,
    /// 0..1: smoke has no hue.
    pub desat: f64,
    /// Softening shared by the whole card as the transition runs, 0..1 of
    /// the way to full blur at the end of the timeline: the part still
    /// standing goes out of focus with the rest instead of staying a crisp
    /// mosaic beside its own smoke.
    pub haze: f64,
    /// 0: particles are hard-edged tiles (dust). Above 0: the card that is
    /// still standing is drawn whole behind a soft mask that eats it from
    /// the rim inward, and every particle that has let go is a round puff
    /// with a feathered edge, its radius this much larger than half a tile.
    /// Hard tiles that swell overlap into a visible grid; feathered puffs
    /// merge into one haze.
    pub soft: f64,
    /// The random part of the stagger and of each direction: 0 = smooth
    /// noise over the card (neighbours act together, the cloud thins in
    /// soft patches), 1 = independent per particle (grain).
    pub grain: f64,
}

/// Blur levels a frame draws particles in. Each particle is split between
/// the two levels around its own blur, so it softens without stepping.
const BLUR_LEVELS: usize = 5;

impl Params {
    /// The card condenses out of a faint haze where it stands, and goes back
    /// into it: a fade with a soft, grainy edge and a short in/out breath,
    /// no travel to speak of.
    pub fn mist() -> Self {
        Params {
            tile: 20.0,
            spread: 10.0,
            jitter: 0.2,
            swirl: 0.0,
            drift_x: 0.0,
            drift_y: 0.0,
            stagger: 0.35,
            rim_first: 0.45,
            end_scale: 1.35,
            round: 1.0,
            spin: 0.0,
            fade: 1.0,
            bleed: 0.5,
            glow: 0.05,
            blur: 14.0,
            rise: 0.0,
            curl: 3.0,
            curl_freq: 0.7,
            desat: 0.15,
            haze: 0.8,
            soft: 1.4,
            grain: 0.0,
        }
    }

    /// The card turns to smoke: soft puffs that swell, rise and sway
    /// together, losing their colour.
    pub fn smoke() -> Self {
        Params {
            tile: 14.0,
            spread: 36.0,
            jitter: 0.8,
            swirl: 0.35,
            drift_x: 0.0,
            drift_y: 0.0,
            stagger: 0.45,
            rim_first: 0.6,
            end_scale: 2.8,
            round: 1.0,
            spin: 25.0,
            fade: 1.5,
            bleed: 0.5,
            glow: 0.15,
            blur: 18.0,
            rise: 200.0,
            curl: 36.0,
            curl_freq: 1.3,
            desat: 0.7,
            haze: 0.35,
            soft: 1.0,
            grain: 1.0,
        }
    }

    /// The card turns to dust: crisp dots that fly apart and brighten.
    pub fn dust() -> Self {
        Params {
            tile: 9.0,
            spread: 90.0,
            jitter: 0.55,
            swirl: 0.18,
            drift_x: 0.0,
            drift_y: -24.0,
            stagger: 0.45,
            rim_first: 0.7,
            end_scale: 0.4,
            round: 1.0,
            spin: 40.0,
            fade: 1.8,
            bleed: 0.5,
            glow: 0.35,
            blur: 0.0,
            rise: 0.0,
            curl: 0.0,
            curl_freq: 1.0,
            desat: 0.0,
            haze: 0.0,
            soft: 0.0,
            grain: 1.0,
        }
    }
}

impl Default for Params {
    fn default() -> Self {
        Params::mist()
    }
}

/// One particle: where it sits at rest, and the dice it rolled.
#[derive(Clone, Copy, Debug)]
struct Tile {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    /// Outward direction (unit) times its travel multiplier.
    dx: f32,
    dy: f32,
    /// Start of its own motion, as a fraction of the timeline.
    delay: f32,
    /// Rotation at full progress, degrees.
    spin: f32,
    /// Where in its sway the particle starts, radians.
    phase: f32,
}

/// The card as a picture, and its particles.
struct Frozen {
    texture: gdk::Texture,
    /// Where the texture is drawn, in the bin's coordinates.
    bounds: graphene::Rect,
    tiles: Vec<Tile>,
    /// The params the tiles were rolled with.
    params: Params,
}

/// splitmix64, for dice that are the same every run.
fn hash(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn dice(i: u64, k: u64) -> f32 {
    (hash(i.wrapping_mul(0x1000_0001).wrapping_add(k)) >> 40) as f32 / (1u64 << 24) as f32
}

/// Smooth noise over the card, 0..1, from a few long sine waves: patches
/// about a third of the card across. `seed` picks an independent field.
fn field(x: f32, y: f32, seed: f32) -> f32 {
    let a = (3.1 * x + 1.7 * y + seed).sin();
    let b = (-2.3 * x + 3.7 * y + 2.1 * seed + 1.3).sin();
    let c = (5.3 * x - 4.1 * y + 0.7 * seed + 4.0).sin();
    0.5 + (a + b + 0.5 * c) / 5.0
}

/// Particles for a card `w` x `h` whose content covers `coverage(col, row)`
/// (0..1), centred on the covered area.
fn roll(
    w: f32,
    h: f32,
    p: &Params,
    coverage: impl Fn(usize, usize, f32, f32, f32, f32) -> f32,
) -> Vec<Tile> {
    let ts = p.tile.max(2.0) as f32;
    let cols = (w / ts).ceil().max(1.0) as usize;
    let rows = (h / ts).ceil().max(1.0) as usize;
    let mut kept = Vec::with_capacity(cols * rows);
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for r in 0..rows {
        for c in 0..cols {
            let x = c as f32 * ts;
            let y = r as f32 * ts;
            let tw = ts.min(w - x);
            let th = ts.min(h - y);
            if coverage(c, r, x, y, tw, th) < 0.02 {
                continue;
            }
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + tw);
            y1 = y1.max(y + th);
            kept.push((c, r, x, y, tw, th));
        }
    }
    if kept.is_empty() {
        return Vec::new();
    }
    let cx = (x0 + x1) / 2.0;
    let cy = (y0 + y1) / 2.0;
    let hx = ((x1 - x0) / 2.0).max(1.0);
    let hy = ((y1 - y0) / 2.0).max(1.0);
    let mut tiles: Vec<Tile> = kept
        .into_iter()
        .map(|(c, r, x, y, tw, th)| {
            let i = (r * 4096 + c) as u64;
            // Position in the card, -1..1 on each axis.
            let vx = (x + tw / 2.0 - cx) / hx;
            let vy = (y + th / 2.0 - cy) / hy;
            // Box distance to the rim: 1 on the edge, 0 at the centre. A
            // card is a rectangle, so a radial distance would make the
            // corners leave long after the middles of the sides.
            let rim = vx.abs().max(vy.abs()).min(1.0);
            let len = (vx * vx + vy * vy).sqrt();
            let base = if len < 1e-3 {
                dice(i, 7) * std::f32::consts::TAU
            } else {
                vy.atan2(vx)
            };
            let g = p.grain as f32;
            let rand = |k: u64, seed: f32| g * dice(i, k) + (1.0 - g) * field(vx, vy, seed);
            let a = base + (rand(1, 0.0) - 0.5) * std::f32::consts::PI * p.jitter as f32;
            let travel = (0.35 + 0.65 * rim) * (0.6 + 0.8 * rand(2, 5.0));
            let (s, co) = a.sin_cos();
            // Sideways: a quarter turn of the outward direction.
            let sw = p.swirl as f32;
            let dx = (co - s * sw) * travel;
            let dy = (s + co * sw) * travel;
            let key = p.rim_first as f32 * (1.0 - rim) + (1.0 - p.rim_first as f32) * rand(3, 11.0);
            Tile {
                x,
                y,
                w: tw,
                h: th,
                dx,
                dy,
                // The raw ordering key for now; ranked below.
                delay: key,
                spin: (dice(i, 4) - 0.5) * 2.0 * p.spin as f32,
                // Mostly from position, so neighbours sway as one.
                phase: vx * 2.2 + vy * 3.1 + (dice(i, 5) - 0.5) * 0.8,
            }
        })
        .collect();
    // Starts spread evenly over the whole stagger, by rank. The raw key
    // bunches (most of a card is neither rim nor centre), and a bunched
    // stagger finishes the cloud a third of the way before the timeline
    // does: frames of nothing at the end of every exit.
    let mut order: Vec<usize> = (0..tiles.len()).collect();
    order.sort_by(|&a, &b| tiles[a].delay.total_cmp(&tiles[b].delay));
    let last = (tiles.len() - 1).max(1) as f32;
    for (rank, &i) in order.iter().enumerate() {
        tiles[i].delay = p.stagger as f32 * rank as f32 / last;
    }
    tiles
}

/// The accelerate curve on the way out; read backwards, the decelerate on
/// the way in.
fn travel_curve(q: f32) -> f32 {
    crate::anim::accelerate(q as f64) as f32
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far into its own life a particle has to be before it has fully let
/// go of the card: the mask hands it over to its puff across this span.
const LET_GO: f32 = 0.2;

/// Where a particle has got to: its offset, rotation and scale.
fn place(t: &Tile, q: f32, params: &Params) -> (f32, f32, f32, f32) {
    let e = travel_curve(q);
    let sway = std::f32::consts::TAU * params.curl_freq as f32 * e + t.phase;
    let curl = params.curl as f32 * e;
    let ox = t.dx * params.spread as f32 * e + params.drift_x as f32 * e + curl * sway.sin();
    let oy = t.dy * params.spread as f32 * e + params.drift_y as f32 * e - params.rise as f32 * e
        + 0.4 * curl * sway.cos();
    // A puff swells as soon as it lets go and thins as it grows; dust
    // shrinks with its travel.
    let grow = if params.end_scale > 1.0 {
        q.powf(0.7)
    } else {
        e
    };
    let scale = 1.0 + (params.end_scale as f32 - 1.0) * grow;
    (ox, oy, t.spin * e, scale)
}

/// Move the snapshot to where particle `t` is drawn at `q`.
fn enter(snapshot: &gtk4::Snapshot, t: &Tile, q: f32, params: &Params) {
    let (ox, oy, spin, scale) = place(t, q, params);
    let cx = t.x + t.w / 2.0;
    let cy = t.y + t.h / 2.0;
    snapshot.save();
    snapshot.translate(&graphene::Point::new(cx + ox, cy + oy));
    if spin != 0.0 {
        snapshot.rotate(spin);
    }
    if scale != 1.0 {
        snapshot.scale(scale, scale);
    }
    snapshot.translate(&graphene::Point::new(-cx, -cy));
}

/// Push the particle's colour shift (toward grey, toward white) if it has
/// one; returns whether it pushed.
fn push_tint(snapshot: &gtk4::Snapshot, q: f32, params: &Params) -> bool {
    let lift = (params.glow as f32 * q.sqrt()).min(1.0);
    let grey = (params.desat as f32 * q.sqrt()).min(1.0);
    if lift <= 0.01 && grey <= 0.01 {
        return false;
    }
    // Row-vector convention (GSK multiplies colour * matrix): row i is what
    // input channel i gives each output. Toward Rec. 709 luma by `grey`,
    // then `lift` of white added, alpha untouched.
    let luma = [0.2126f32, 0.7152, 0.0722];
    let mut m = [0f32; 16];
    for (i, l) in luma.iter().enumerate() {
        for j in 0..3 {
            m[i * 4 + j] = grey * l + if i == j { 1.0 - grey } else { 0.0 };
        }
    }
    m[15] = 1.0;
    snapshot.push_color_matrix(
        &graphene::Matrix::from_float(m),
        &graphene::Vec4::new(lift, lift, lift, 0.0),
    );
    true
}

/// One soft particle: a feathered disc of the card around its tile.
fn draw_puff(snapshot: &gtk4::Snapshot, f: &Frozen, t: &Tile, q: f32, alpha: f32, params: &Params) {
    enter(snapshot, t, q, params);
    let cx = t.x + t.w / 2.0;
    let cy = t.y + t.h / 2.0;
    let r = t.w.max(t.h) / 2.0 * (1.0 + params.soft as f32);
    let region = graphene::Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r);
    // Mask stops: only their alpha counts (MaskMode::Alpha), so the colour
    // is no colour at all, and named rather than spelled.
    let white = |a: f32| gdk::RGBA::WHITE.with_alpha(a);
    snapshot.push_opacity(alpha as f64);
    snapshot.push_mask(gsk::MaskMode::Alpha);
    // Roughly gaussian, so overlapping puffs add up to a smooth density.
    snapshot.append_radial_gradient(
        &region,
        &graphene::Point::new(cx, cy),
        r,
        r,
        0.0,
        1.0,
        &[
            gsk::ColorStop::new(0.0, white(1.0)),
            gsk::ColorStop::new(0.35, white(0.8)),
            gsk::ColorStop::new(0.7, white(0.3)),
            gsk::ColorStop::new(1.0, white(0.0)),
        ],
    );
    snapshot.pop();
    snapshot.push_clip(&region);
    let tinted = push_tint(snapshot, q, params);
    snapshot.append_texture(&f.texture, &f.bounds);
    if tinted {
        snapshot.pop();
    }
    snapshot.pop();
    snapshot.pop();
    snapshot.pop();
    snapshot.restore();
}

/// What is left of the card: drawn whole, behind a blurred mask built from
/// the tiles that have not let go yet, so its edge is soft and eats inward
/// rather than stepping a tile at a time.
///
/// `live` draws the child as it is now, not the frozen picture: the Helm
/// often changes under its own entrance (`show_notifications` switches the
/// deck page right after the show, `open_page` types a prefix), and the
/// standing card is what the eye reads. Only the puffs, already soft and
/// fading, come from the picture.
fn draw_intact(
    snapshot: &gtk4::Snapshot,
    f: &Frozen,
    qs: &[f32],
    p: f32,
    params: &Params,
    live: impl Fn(&gtk4::Snapshot),
) {
    snapshot.push_mask(gsk::MaskMode::Alpha);
    // Crisp at the very start, so the card's own edge does not go soft the
    // instant the transition begins.
    let edge = params.tile as f32 * 1.2 * (p * 10.0).min(1.0);
    if edge > 0.3 {
        snapshot.push_blur(edge as f64);
    }
    for (t, &q) in f.tiles.iter().zip(qs) {
        let a = 1.0 - smoothstep(0.0, LET_GO, q);
        if a > 0.004 {
            snapshot.append_color(
                &gdk::RGBA::WHITE.with_alpha(a),
                &graphene::Rect::new(t.x, t.y, t.w, t.h),
            );
        }
    }
    if edge > 0.3 {
        snapshot.pop();
    }
    snapshot.pop();
    let haze = params.haze * p as f64 * params.blur;
    if haze > 0.3 {
        snapshot.push_blur(haze);
    }
    live(snapshot);
    if haze > 0.3 {
        snapshot.pop();
    }
    snapshot.pop();
}

/// One particle at its own progress `q`, at opacity `alpha`.
fn draw_tile(snapshot: &gtk4::Snapshot, f: &Frozen, t: &Tile, q: f32, alpha: f32, params: &Params) {
    // Roundness leads the travel: a particle looks like one before it has
    // gone anywhere.
    let radius = t.w.min(t.h) / 2.0 * params.round as f32 * q.sqrt();
    // Overlap only while (nearly) assembled, so the card shows no seam at
    // rest and particles do not grow lips as they part.
    let b = params.bleed as f32 * (1.0 - (q * 8.0).min(1.0));
    let clip = graphene::Rect::new(t.x - b, t.y - b, t.w + 2.0 * b, t.h + 2.0 * b);
    enter(snapshot, t, q, params);
    snapshot.push_opacity(alpha as f64);
    if radius > 0.25 {
        let corner = graphene::Size::new(radius, radius);
        snapshot.push_rounded_clip(&gsk::RoundedRect::new(clip, corner, corner, corner, corner));
    } else {
        snapshot.push_clip(&clip);
    }
    let tinted = push_tint(snapshot, q, params);
    snapshot.append_texture(&f.texture, &f.bounds);
    if tinted {
        snapshot.pop();
    }
    snapshot.pop();
    snapshot.pop();
    snapshot.restore();
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ScatterBin {
        pub progress: Cell<f64>,
        /// Whether the surface alpha is [`super::surface_alpha`] and the mist
        /// should make up for it.
        pub compensate: Cell<bool>,
        pub params: Cell<Params>,
        pub(super) frozen: RefCell<Option<Frozen>>,
        /// Microseconds the last snapshot took, for the lab's readout.
        pub last_us: Cell<i64>,
        pub tiles_drawn: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ScatterBin {
        const NAME: &'static str = "SwayppletScatterBin";
        type Type = super::ScatterBin;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for ScatterBin {
        fn dispose(&self) {
            crate::ui::clear_children(&*self.obj());
        }
    }

    impl WidgetImpl for ScatterBin {
        fn unrealize(&self) {
            // The texture belongs to this surface's renderer.
            self.frozen.take();
            self.parent_unrealize();
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let clock = glib::monotonic_time();
            let p = self.progress.get();
            let widget = self.obj();
            if p <= 0.0 {
                self.frozen.take();
                let mut child = widget.first_child();
                while let Some(c) = child {
                    widget.snapshot_child(&c, snapshot);
                    child = c.next_sibling();
                }
                self.tiles_drawn.set(0);
                self.last_us.set(glib::monotonic_time() - clock);
                return;
            }
            if p >= 1.0 {
                // Gone: the picture goes too. Kept, it would be the first
                // frame of the next entrance, showing the card as it was
                // when it last left (a slider since moved, a toggle since
                // flipped), and would hold megabytes while hidden.
                self.frozen.take();
                self.tiles_drawn.set(0);
                return;
            }
            self.draw_moving(snapshot, p, clock);
        }
    }

    impl ScatterBin {
        /// Everything between rest and gone: the standing card and the
        /// particles at progress `p`.
        fn draw_moving(&self, snapshot: &gtk4::Snapshot, p: f64, clock: i64) {
            let widget = self.obj();
            let params = self.params.get();
            // The child as it is this frame: the standing card is drawn from
            // it, and its bounds say whether the picture still lines up. A
            // card that grows under its own entrance (the Helm's deck page
            // switching) must get new tiles, or its new part stays masked
            // out until the end and then pops in. GTK caches the child's
            // render node, so this is not a second draw.
            let live = {
                let s = gtk4::Snapshot::new();
                let mut child = widget.first_child();
                while let Some(c) = child {
                    widget.snapshot_child(&c, &s);
                    child = c.next_sibling();
                }
                s.to_node()
            };
            let live_bounds = live.as_ref().and_then(|n| {
                n.bounds().intersection(&graphene::Rect::new(
                    0.0,
                    0.0,
                    widget.width() as f32,
                    widget.height() as f32,
                ))
            });
            let moved = |f: &Frozen| match &live_bounds {
                Some(b) => {
                    (b.x() - f.bounds.x()).abs() > 1.0
                        || (b.y() - f.bounds.y()).abs() > 1.0
                        || (b.width() - f.bounds.width()).abs() > 1.0
                        || (b.height() - f.bounds.height()).abs() > 1.0
                }
                None => false,
            };
            let stale = self
                .frozen
                .borrow()
                .as_ref()
                .is_none_or(|f| f.params != params || moved(f));
            if stale {
                let fresh = self.freeze(params);
                self.frozen.replace(fresh);
            }
            let frozen = self.frozen.borrow();
            let Some(f) = frozen.as_ref() else {
                // No picture (no renderer yet, or nothing drawn): a plain
                // fade, rather than nothing at all for the whole transition.
                snapshot.push_opacity(1.0 - p);
                let mut child = widget.first_child();
                while let Some(c) = child {
                    widget.snapshot_child(&c, snapshot);
                    child = c.next_sibling();
                }
                snapshot.pop();
                self.tiles_drawn.set(0);
                self.last_us.set(glib::monotonic_time() - clock);
                return;
            };
            let p = p as f32;
            let span = (1.0 - params.stagger as f32).max(0.05);
            let levels = if params.blur > 0.0 { BLUR_LEVELS } else { 0 };
            // Per blur level: (tile, its progress, its share of opacity).
            let mut layers: Vec<Vec<(usize, f32, f32)>> = vec![Vec::new(); levels + 1];
            let soft = params.soft > 0.0;
            let qs: Vec<f32> = f
                .tiles
                .iter()
                .map(|t| ((p - t.delay) / span).clamp(0.0, 1.0))
                .collect();
            if soft {
                draw_intact(snapshot, f, &qs, p, &params, |s| {
                    if let Some(node) = &live {
                        s.append_node(node);
                    }
                });
            }
            let mut drawn = 0;
            for (i, _) in f.tiles.iter().enumerate() {
                let q = qs[i];
                if soft && q <= 0.0 {
                    // Still part of the card, which draw_intact drew.
                    continue;
                }
                let mut alpha = 1.0 - q.powf(params.fade.max(0.05) as f32);
                if soft {
                    // The puff takes over exactly as the mask lets go.
                    alpha *= smoothstep(0.0, LET_GO, q);
                }
                if alpha <= 0.004 {
                    continue;
                }
                drawn += 1;
                if levels == 0 {
                    layers[0].push((i, q, alpha));
                    continue;
                }
                // Blur leads the travel by a long way: a puff is soft the
                // moment it lets go, or the card reads as a mosaic first and
                // smoke only later. `haze` softens even the tiles still
                // waiting their turn.
                let level =
                    (q.powf(0.4).max(params.haze as f32 * p) * levels as f32).min(levels as f32);
                let lo = (level.floor() as usize).min(levels);
                let frac = (level - lo as f32).clamp(0.0, 1.0);
                // Shared between the two levels around its blur, in plain
                // proportion. Not exact: two translucent copies composite to
                // less than the sum of their alphas, so a puff thins a
                // little mid-crossing (about a tenth for mist's soft puffs).
                // Solving for an exact total only holds where a puff is
                // opaque; in its soft halo, which is most of a puff, it
                // overshoots by more than this undershoots. Exact would be a
                // cross-fade of two blurred copies per puff, at two blurs
                // per puff.
                layers[lo].push((i, q, alpha * (1.0 - frac)));
                if lo < levels && frac > 0.0 {
                    layers[lo + 1].push((i, q, alpha * frac));
                }
            }
            // Making up for the surface alpha (`surface_alpha`), for the
            // particles only: their alpha times the inverse, up to
            // GAIN_MAX, clamped at opaque by GSK. Not the standing card: its
            // tint is translucent at rest, and gained it would stay at full
            // strength while the glass under it faded, a flat tinted slab
            // over a clear backdrop. The standing card rides the surface
            // alpha with the glass, which is the materialising.
            let gain = if self.compensate.get() {
                (1.0 / surface_alpha(f64::from(p)).max(1e-3)).min(GAIN_MAX)
            } else {
                1.0
            };
            if gain > 1.0 {
                let mut m = [0f32; 16];
                m[0] = 1.0;
                m[5] = 1.0;
                m[10] = 1.0;
                m[15] = gain as f32;
                snapshot
                    .push_color_matrix(&graphene::Matrix::from_float(m), &graphene::Vec4::zero());
            }
            for (k, layer) in layers.iter().enumerate() {
                if layer.is_empty() {
                    continue;
                }
                let radius = params.blur * k as f64 / levels.max(1) as f64;
                if k > 0 {
                    snapshot.push_blur(radius);
                }
                for &(i, q, alpha) in layer {
                    if alpha > 0.004 {
                        if soft {
                            draw_puff(snapshot, f, &f.tiles[i], q, alpha, &params);
                        } else {
                            draw_tile(snapshot, f, &f.tiles[i], q, alpha, &params);
                        }
                    }
                }
                if k > 0 {
                    snapshot.pop();
                }
            }
            if gain > 1.0 {
                snapshot.pop();
            }
            self.tiles_drawn.set(drawn);
            self.last_us.set(glib::monotonic_time() - clock);
        }

        /// Render the child once, and roll its particles.
        fn freeze(&self, params: Params) -> Option<Frozen> {
            let widget = self.obj();
            let w = widget.width() as f32;
            let h = widget.height() as f32;
            if w < 1.0 || h < 1.0 {
                return None;
            }
            let scale = widget.scale_factor().max(1) as f32;
            let inner = gtk4::Snapshot::new();
            inner.scale(scale, scale);
            let mut child = widget.first_child();
            while let Some(c) = child {
                widget.snapshot_child(&c, &inner);
                child = c.next_sibling();
            }
            let node = inner.to_node()?;
            let renderer = widget.native()?.renderer()?;
            // Only what is drawn, inside the bin's own box. The bin can span
            // the whole output (the Helm's surface does) while the card is a
            // fraction of it, and the texture is rendered and read back on
            // the first frame of the transition: a 4K output would be 33 MB
            // for a card of 2. A shadow drawn past the box would be a
            // particle with nowhere to come from, so the box clips.
            let device =
                node.bounds()
                    .intersection(&graphene::Rect::new(0.0, 0.0, w * scale, h * scale))?;
            let device = graphene::Rect::new(
                device.x().floor(),
                device.y().floor(),
                (device.x() + device.width()).ceil() - device.x().floor(),
                (device.y() + device.height()).ceil() - device.y().floor(),
            );
            if device.width() < 1.0 || device.height() < 1.0 {
                return None;
            }
            let texture = renderer.render_texture(&node, Some(&device));
            let pw = texture.width() as usize;
            let ph = texture.height() as usize;
            let mut bytes = vec![0u8; pw * ph * 4];
            texture.download(&mut bytes, pw * 4);
            // `download` writes GDK_MEMORY_DEFAULT, premultiplied B8G8R8A8 on
            // little-endian (A8R8G8B8 on big-endian, which this does not
            // target): alpha is byte 3.
            let coverage = |_: usize, _: usize, x: f32, y: f32, tw: f32, th: f32| {
                let px0 = (x * scale) as usize;
                let py0 = (y * scale) as usize;
                let px1 = (((x + tw) * scale) as usize).min(pw);
                let py1 = (((y + th) * scale) as usize).min(ph);
                let mut sum = 0u64;
                let mut n = 0u64;
                // Every other pixel is plenty for "is anything here".
                for py in (py0..py1).step_by(2) {
                    for px in (px0..px1).step_by(2) {
                        sum += bytes[(py * pw + px) * 4 + 3] as u64;
                        n += 1;
                    }
                }
                if n == 0 {
                    0.0
                } else {
                    sum as f32 / (n as f32 * 255.0)
                }
            };
            // In logical pixels, in the bin's coordinates.
            let bounds = graphene::Rect::new(
                device.x() / scale,
                device.y() / scale,
                device.width() / scale,
                device.height() / scale,
            );
            let mut tiles = roll(bounds.width(), bounds.height(), &params, coverage);
            for t in &mut tiles {
                t.x += bounds.x();
                t.y += bounds.y();
            }
            Some(Frozen {
                texture,
                bounds,
                tiles,
                params,
            })
        }
    }
}

glib::wrapper! {
    /// Draws its child whole at progress 0 and as a dispersing cloud of
    /// particles above it, up to nothing at 1. Layout passes straight
    /// through; only the render nodes change.
    pub struct ScatterBin(ObjectSubclass<imp::ScatterBin>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl ScatterBin {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn set_child(&self, child: &impl IsA<gtk4::Widget>) {
        child.set_parent(self);
    }

    /// 0 = whole, 1 = gone.
    pub fn progress(&self) -> f64 {
        self.imp().progress.get()
    }

    pub fn set_progress(&self, p: f64) {
        let p = p.clamp(0.0, 1.0);
        if p >= 1.0 {
            // See the p >= 1 branch of `snapshot`: an undrawn hidden bin must
            // not keep the last picture either.
            self.imp().frozen.take();
        }
        if self.imp().progress.replace(p) != p {
            self.queue_draw();
            // The glass's soft edge goes with progress, and the outline is
            // measured after layout: ask for that phase, as a SlideBin does
            // when it moves.
            crate::effect_shape::moved(self);
        }
    }

    /// The soft edge the compositor's glass should have now ([`feather`]).
    pub fn feather(&self) -> f64 {
        feather(self.imp().progress.get())
    }

    /// Make up for a surface alpha of [`surface_alpha`]: set by a Reveal
    /// that drives the compositor's alpha modifier with it.
    pub fn set_compensate(&self, on: bool) {
        if self.imp().compensate.replace(on) != on {
            self.queue_draw();
        }
    }

    pub fn params(&self) -> Params {
        self.imp().params.get()
    }

    /// Values outside what the drawing can take are pulled in: a stagger
    /// near 1 leaves the last particles no time to leave (the card pops off
    /// at the end), and a zero scale is a singular transform.
    pub fn set_params(&self, p: Params) {
        let p = Params {
            tile: p.tile.max(2.0),
            stagger: p.stagger.clamp(0.0, 0.9),
            end_scale: p.end_scale.max(0.01),
            fade: p.fade.max(0.05),
            blur: p.blur.max(0.0),
            haze: p.haze.clamp(0.0, 1.0),
            ..p
        };
        self.imp().params.set(p);
        self.queue_draw();
    }

    /// Take a new picture of the child on the next frame off rest.
    pub fn refreeze(&self) {
        self.imp().frozen.take();
        self.queue_draw();
    }

    /// The last snapshot's cost and how many particles it drew.
    pub fn last_frame(&self) -> (i64, usize) {
        (self.imp().last_us.get(), self.imp().tiles_drawn.get())
    }

    /// Particles the current picture holds (0 when at rest).
    pub fn tile_count(&self) -> usize {
        self.imp()
            .frozen
            .borrow()
            .as_ref()
            .map_or(0, |f| f.tiles.len())
    }
}

impl Default for ScatterBin {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(_: usize, _: usize, _: f32, _: f32, _: f32, _: f32) -> f32 {
        1.0
    }

    #[test]
    fn rolls_one_tile_per_covered_cell_and_skips_empty_ones() {
        let p = Params {
            tile: 10.0,
            ..Params::default()
        };
        assert_eq!(roll(100.0, 50.0, &p, full).len(), 50);
        let half =
            |c: usize, _: usize, _: f32, _: f32, _: f32, _: f32| if c < 5 { 1.0 } else { 0.0 };
        assert_eq!(roll(100.0, 50.0, &p, half).len(), 25);
    }

    #[test]
    fn rim_first_orders_the_stagger_from_the_edge_inward() {
        let p = Params {
            tile: 10.0,
            rim_first: 1.0,
            stagger: 0.5,
            ..Params::default()
        };
        let tiles = roll(110.0, 110.0, &p, full);
        let corner = tiles.iter().find(|t| t.x == 0.0 && t.y == 0.0).unwrap();
        let centre = tiles.iter().find(|t| t.x == 50.0 && t.y == 50.0).unwrap();
        // Every rim tile starts in the first third of the stagger, the
        // centre one last.
        assert!(corner.delay < 0.5 / 3.0, "{}", corner.delay);
        assert!(centre.delay > 0.49, "{}", centre.delay);
        let latest = tiles.iter().map(|t| t.delay).fold(0.0, f32::max);
        assert!(
            (latest - 0.5).abs() < 1e-6,
            "the stagger is used to its end: {latest}"
        );
    }

    #[test]
    fn the_glass_is_hard_at_rest_and_soft_in_the_mist() {
        assert_eq!(feather(0.0), 0.0);
        assert_eq!(feather(0.35), FEATHER_MAX);
        assert_eq!(feather(1.0), FEATHER_MAX);
        assert!(feather(0.1) > 0.0 && feather(0.1) < FEATHER_MAX);
    }

    #[test]
    fn the_surface_materialises_with_the_mist() {
        assert_eq!(surface_alpha(0.0), 1.0);
        assert!(surface_alpha(1.0).abs() < 1e-9);
        let mut last = 1.0;
        for i in 0..=100 {
            let a = surface_alpha(i as f64 / 100.0);
            assert!(a <= last + 1e-9, "not monotonic at {i}");
            last = a;
        }
    }

    #[test]
    fn the_dice_are_the_same_every_run() {
        let p = Params::default();
        let a = roll(200.0, 120.0, &p, full);
        let b = roll(200.0, 120.0, &p, full);
        assert!(
            a.iter()
                .zip(&b)
                .all(|(x, y)| x.dx == y.dx && x.delay == y.delay)
        );
    }

    #[test]
    fn a_dropped_scatter_bin_is_freed_with_its_child() {
        crate::gtk_test::run("scatter bin freed", || {
            let bin = ScatterBin::new();
            bin.set_child(&crate::ui::row("x", "Title", "Sub").root);
            bin.set_progress(0.5);
            crate::gtk_test::assert_freed("scatter bin", bin);
        });
    }
}
