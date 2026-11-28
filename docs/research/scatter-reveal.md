# Gather / disperse reveal (experiment)

**Status: experiment.** The effect is `crates/ui/src/scatter.rs`
(`ScatterBin`), the lab is `crates/ui/examples/scatter_lab.rs`, the headless
lab frames come from `dev/scatter-lab.sh`. The shell uses it for the Helm
only, and only with `SWAYPPLET_SCATTER=1` in swaypplet's environment
(`shell::Builder::scatter`, which `app::panel_surface` asks for, and
`anim::Reveal::scatter`). Without the variable nothing changes.

## The idea

The panel fades in from nowhere: it condenses out of a faint mist where it
stands, and goes back into it. One function of progress `p` (0 whole, 1
gone) draws both directions, so the entrance is the exit played backwards.
Each particle runs the exit's `accelerate` on its own clock, which read
backwards is the entrance's `decelerate`: the pairing `docs/MOTION.md` asks
for, without a second choreography to keep in step.

## How it draws

- At rest it is a plain bin: the child draws itself, zero cost.
- The first frame off rest renders what the child draws (its render node's
  bounds, clipped to the bin's box, at device scale) into one texture and
  reads its alpha back once, to drop tiles with nothing in them. The picture
  is dropped again at rest, when the bin reaches `p = 1`, and on unrealize,
  so each transition starts from the card as it is then. It is taken again
  mid-transition when the child's drawn bounds move or change size by more
  than a pixel, so the tiles keep lining up with the live card.
- Every frame then draws two parts:
  - **What is still standing:** the child drawn live (not the picture),
    behind a blurred mask built from the tiles that have not let go yet. The
    card is eaten from the rim inward along a soft edge rather than a tile at
    a time, and a card that changes under its own entrance (the Helm switches
    its deck page right after `show_notifications` shows it) is seen
    changing, as under the plain fade.
  - **What has let go:** each tile as a puff, a feathered (roughly gaussian)
    disc of the picture around it. A puff swells, drifts, fades and blurs on
    one of five blur levels. It is split between the two levels around its
    own blur in plain proportion. That is not exact: two translucent copies
    composite to less than the sum of their alphas, so a puff thins by about
    a tenth mid-crossing. Solving for an exact total only holds where a puff
    is opaque and overshoots more in its soft halo; exact everywhere would be
    a cross-fade of two blurred copies per puff.
- The mask and the puff hand over across the first 20 % of a tile's life.
  Their composite is not exactly constant: the puff is larger than its tile
  and soft-edged, so the handover is a smooth swell in density, not a
  conserved one.
- If no picture can be made (no renderer yet, nothing drawn), the bin falls
  back to a plain fade of the child.

## Three looks, one mechanism

`Params::mist()` is the default and the direction. It has a short in/out
breath (puffs gather up to about 14 px inward, plus a 3 px sway, and settle
from 1.35x) and no travel, rise or plume. It must read as one coherent mist, not particles, so its
randomness is smooth noise over the card (`grain` 0): neighbouring puffs let
go together and the card thins and thickens in soft patches about a third of
its width across. White per-particle randomness (`grain` 1) reads as grain.

`Params::smoke()` (the card goes up in smoke) and `Params::dust()` (it flies
apart in dots) are the two earlier passes, kept as presets because they show
what each knob does at full strength. The lab switches between all three.

Hard tiles were tried first and dropped for anything soft: tiles that swell
overlap their neighbours, and the overlaps stack into a visible grid.

## Knobs

| knob | mist | smoke | dust | what it does |
|---|---|---|---|---|
| tile | 20 | 14 | 9 | particle size at rest, px |
| spread | 10 | 36 | 90 | outward travel of a rim particle, px; interior ones travel less |
| jitter | 0.2 | 0.8 | 0.55 | randomness of direction around straight-out |
| swirl | 0 | 0.35 | 0.18 | sideways share of the outward travel |
| drift | (0, 0) | (0, 0) | (0, -24) | shared drift, px |
| rise | 0 | 200 | 0 | buoyancy, px, on the accelerating curve |
| curl, curl_freq | 3, 0.7 | 36, 1.3 | 0, 1 | sway amplitude (px) and cycles over a particle's life |
| stagger | 0.35 | 0.45 | 0.45 | share of the timeline spent staggering starts (spread evenly by rank), at most 0.9 |
| rim_first | 0.45 | 0.6 | 0.7 | stagger order: rim first out, core first in |
| end_scale | 1.35 | 2.8 | 0.4 | particle scale when gone |
| round | 1 | 1 | 1 | hard tiles only: squares to dots |
| spin | 0 | 25 | 40 | max rotation, degrees |
| fade | 1.0 | 1.5 | 1.8 | particle alpha `1 - q^fade` |
| glow | 0.05 | 0.15 | 0.35 | white added as it leaves |
| desat | 0.15 | 0.7 | 0 | toward grey as it leaves |
| blur | 14 | 18 | 0 | blur when gone, px |
| haze | 0.8 | 0.35 | 0 | shared softening as the transition runs, 0..1: blurs what is still standing (up to `haze * blur`) and sets a floor under every puff's blur |
| soft | 1.4 | 1.0 | 0 | 0 = hard tiles; above 0 = eroding mask + feathered puffs of this extra radius |
| grain | 0 | 1 | 1 | 0 = smooth noise for stagger and direction (coherent patches), 1 = per-particle dice |
| bleed | 0.5 | 0.5 | 0.5 | hard tiles only: tile overlap at rest |

## On the real panel

`SWAYPPLET_SCATTER=1 dev/filmstrip.sh --surface panel --bin <release build>`
films the Helm in the nested sway, with the compositor's frost. (The harness
needs `grim` and ImageMagick on PATH; `nix shell nixpkgs#grim
nixpkgs#imagemagick` provides them.)

`Reveal::scatter` keeps the pane and the content opaque and runs the mist's
progress linearly in time over `enter`/`exit`, from wherever it is, so a
retrigger reverses. The slide does not run, and the Reveal tells sway the
namespace's motion distance is 0 (sway keeps a runtime `motion` from an
earlier run until it reloads; on the first show, before the capability
probe has answered, the zero is held and sent with the answer).

The whole element materialises, glass included. The surface alpha rides
`scatter::surface_alpha` (`1 - accelerate(p)`: decelerating in, accelerating
out) and takes the compositor's frost, the card's tint and the standing card
with it. The same alpha would thin the particles until the mist had no
structure left, so the particles compensate: with the alpha modifier bound
to the live surface, the bin multiplies the particles' alpha (only theirs)
by the inverse of the surface alpha, up to 4x, clamped at opaque. The
standing card is left out on purpose: its tint is translucent at rest, and
gained it would stay at full strength while the glass under it faded. The
cap keeps a late exit's puffs from flattening into discs; past it the last
stretch thins the mist twice, which reads as the mist going. The surface
alpha is set as pending state and rides the toolkit's commit with the
buffer drawn at the same progress. Without the alpha modifier the material
is the pane inside the mist's own picture, and the mist alone fades it. The
lab's `--frost` draws a stand-in plate and fades card and plate the same
way.

Tried and dropped on the way:

- `1 - p^3` on the surface alpha: the frost arrived early as a crisp rounded
  plate, and the entrance read as "glass, then mist on the glass".
- Holding the frost back by alpha: the alpha scales the mist too, so the first
  40 % of every entrance showed nothing.
- Growing the glass outline (`effect_shape`) in late from 60 % of the card:
  read as a zoom. The owner wants the whole element to materialise.

## Open questions, in the order they block shipping

1. **The glass's edge.** Solved with the compositor: swayfx's
   `wlrfx_background_effect_shape_v1` version 2 (nixos-config PR #17) takes a
   feather per shape, and `effect_shape` sends `scatter::feather(p)` (hard at
   rest, 48 px by a third of the way out) while the mist plays. A version-1
   compositor keeps the hard edge. Film it with
   `SWPP_GLASS=real dev/filmstrip.sh --sway <patched sway> --surface panel`.
2. **The fill-key step.** With the real liquid glass the mist showed a
   second hard edge: hard-edged blobs over the tiles. The cause is in
   scenefx's fill-key texture pass (`keyed_texture` in tex.frag): a pixel
   that is not pure key colour is drawn as it is while its alpha is under
   the key's alpha (0.50), and keyed out at or above it. The mist draws the
   card at a fraction of its alpha, so every tile pixel crosses 0.50
   somewhere and flips along a contour. nixos-config PR #18 adds
   `liquid_glass_fill_key_ramp <alpha width>` per namespace, which spreads
   the switch over that much alpha; at 0.15 the blobs are gone and a card
   at rest is unchanged (within render noise). It belongs in the sway
   config's `swaypplet` block, next to the patch that parses it, not in a
   runtime push: a sway without the patch drops a namespace's whole
   material on an effect it cannot parse. Not on `session-lock`: the lock
   card's antialiased rim would pass through the ramp and leave a ring.
3. **Cost.** Mist at 20 px tiles is several hundred puffs on the Helm: one
   mask node per puff, up to five puff blur passes, the haze blur over the
   standing card and one blurred mask a frame, plus a texture render and
   alpha readback of the card on the first frame of each transition. The
   A compensated transition adds a colour-matrix node over the particles,
   one more offscreen pass a frame. The lab prints the CPU snapshot time
   per frame. Measured on a release build
   (mist, the lab card, 24 poses per direction): at most 1.7 ms of CPU per
   frame at the peak of ~525 puffs and under 1 ms for most, plus ~5.7 ms on
   the first frame for the picture. The GPU side still needs
   `dev/frame-bench.sh`. If it is too heavy: one pre-rendered gaussian disc
   as the mask for every puff, and fewer blur levels.
4. **Duration.** The exit is 200 ms; the mist may want `emphasis` (400).
5. **Surface size.** Puffs that drift past the layer surface's edge are
   clipped. The Helm's surface is full-screen, so there it is free; the
   launcher's and a notification's are not.
