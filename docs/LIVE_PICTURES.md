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

## Under Poise: no pictures at all

A compositor with `poise_window_view_v1` draws the windows itself, in the
panel, where the panel says (`posture_ui::window_view`). Then there is no
capture, no average and no repaint: a pin that stands still sends nothing
while its video plays. Pins, the bar's peek, the pins popover and the share
menu use it for windows. `Live::draw_by_compositor` is the one switch.
`POSTURE_LIVE=capture` turns it off, to compare.

A Poise without the protocol gets the capture, as sway does. Poise can also
be replaced while Posture runs (`poise-host ctl switch` and `ctl back`). A
pin on screen then asks again as soon as Posture is connected to the new
one, and gets what that one can do.

These still capture, also under Poise:

- **Pictures of whole screens** (the Displays page, another screen in the
  share menu): the protocol shows windows.
- **Rows of a list that scrolls** (the launcher, the Helm's results): Poise
  draws above all that we paint, and the list would not clip it.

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
18 % and 6 % on sway.

Now Poise draws the windows itself. The same Poise, offscreen at 60 Hz, with
`POSTURE_LIVE=capture` and without, one run each:

| Scene | Captured: drawn / sent | GPU | Drawn by Poise: drawn / sent | GPU |
|---|---|---|---|---|
| one at 30 | 72 / 72 | 6.0 + 1.8 % | 93 / 0 | 8.2 + 0 % |
| one at 60 | 68 / 68 | 5.9 + 1.8 % | 182 / 0 | 16.3 + 0 % |
| ten at 30 | 628 / 623 | 23.8 + 54.3 % | 920 / 0 | 20.8 + 0 % |
| ten at 60 | 797 / 793 | 24.1 + 47.6 % | 1107 / 0 | 24.8 + 0 % |

One video uses more of the GPU than before, because now every picture of it
is shown; for each picture it uses less.

`dev/gate.sh` runs `dev/live-bench.sh --gate`. It fails when a video's
pictures are lost, or when a window at rest or a hidden pin causes copies or
repaints. Under a Poise that draws the windows (`--compositor poise`) any copy
or picture sent for a pin fails too.

## Not built: a copy at the size shown

For the pictures that are still captured under Poise, a capture source with
a crop and a size would remove the full-size copy and the average in
Posture: Poise would draw the window straight into the small buffer. It fits
the capture protocol as it is. The picture would still repaint each time.
