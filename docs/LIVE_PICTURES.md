# Live pictures

Pins, the bar's peek, the Helm's window results, the Displays page and the
share chooser show windows and screens live. The code is `crates/jump`:
`live.rs` (the capture worker), `gpu.rs` (the average on the GPU), `pace.rs`
(when the next picture is asked for), `feed.rs` (views shared by several
pictures) and `card.rs` (the widget).

## The rule

What is on screen plays at full speed, whatever its size: every picture the
window draws is shown, up to the screen's own refresh rate. There is no
frame-rate limit and no setting for one. Work is saved in other ways:

- One worker and one connection for the process, and one copy per window and
  picture, however many views it has and at whatever sizes.
- The compositor answers a copy only when the window has drawn.
- The next copy is asked for once a picture painted an earlier one. A hidden
  pin, a closed panel and a row that is scrolled out paint nothing, so they
  ask for nothing.
- A picture that looks as the last one did is not sent on.
- Nothing ticks. The worker sleeps until the compositor or the main thread
  wakes it.

Super+Tab needs none of this: the compositor draws the real windows.

A limit also slowed the windows themselves. A window out of sight is told to
draw its next picture only when a copy of it is made, so a pin at 30 a second
held a 60 a second video back to about 35.

## What it costs

`dev/live-bench.sh`, sway, 1920x1080 videos on a workspace out of sight,
shown in a pin on a 120 Hz screen, three seconds a scene, 2026-12-26. "GPU"
is the busy share of the render engine, compositor + Posture. The computer
was busier during the "before" runs of one video, so compare the pictures
there and not the percentages.

| Scene | Before: drawn / sent | GPU | After: drawn / sent | GPU |
|---|---|---|---|---|
| at rest | 0 / 0 | 0 | 0 / 0 | 0 |
| one at 30 | 98 / 98, 45 uneven | 5.8 + 2.3 % | 93 / 93, 0 uneven | 5.6 + 2.4 % |
| one at 60 | 104 / 102, 102 uneven | 5.9 + 2.4 % | 186 / 185, 6 uneven | 11.1 + 4.6 % |
| ten at 30 | 908 / 855 | 9.5 + 4.1 % | 928 / 928 | 18.4 + 5.9 % |
| ten at 60 | 1033 / 1019 | 10.0 + 4.6 % | 1722 / 1704 | 19.9 + 8.8 % |

The full-size copy in the compositor is the larger part in every row. Ten
windows are tiled side by side on one screen, so sway copies each at 192x1080
and the ten together are one full screen of pixels.

Under Poise a window out of sight was told to draw too late, so its pin was
slow whatever Posture did. Poise 0.9.0, then a build with that fixed, both
offscreen at 60 Hz with this Posture:

| Scene | Poise 0.9.0: drawn / sent | With the fix: drawn / sent |
|---|---|---|
| one at 30 | 55 / 55 | 91 / 91 |
| one at 60 | 80 / 79 | 140 / 141 |
| ten at 30 | 463 / 464 | 674 / 674 |

Poise copies the tiled ten at their own full 1920x1080, ten times the pixels
of sway's: 27 % of the GPU in Poise and 52 % in Posture with the fix, against
18 % and 6 % on sway. The ideas below would save most there.

`dev/live-bench.sh --gate` is in the push check. It fails when a video's
pictures are lost, or when a window at rest or a hidden pin causes copies or
repaints.

## Cheaper under Poise: two ideas

Neither is built or measured. Both need a change in Poise, and Posture would
keep the capture above for every other compositor.

1. **Copy at the size shown.** A capture source for a window with a crop and
   a size. Poise draws the window straight into Posture's small buffer. That
   removes the full-size copy and the average in Posture, and it fits the
   capture protocol as it is: the session's buffer size is the small one.
   The pin still repaints for each picture.
2. **No copy.** Posture places a subsurface and names a window, a crop, a
   size and corner radii; Poise draws the window itself there, as it does
   for Super+Tab. That removes the copy, the average and the pin's repaint,
   and leaves one more textured rectangle in the frame Poise draws anyway.
   Open questions: how it is averaged down to a small size without shimmer,
   and what a screenshot or a share of the pin contains.
