# The bar

What the bar shows, when it changes, and what it never does. The code cites
these rules by number.

## Principles

1. **P1. At rest the bar is grey and still.** Colour or motion on it is
   itself the message.
2. **P2. Motion at onset only.** One short move (150 to 300 ms) when
   something starts to matter, then a bright, still state. Nothing loops: a
   CSS keyframe loop rides the frame clock and draws a frame every refresh
   for as long as it runs.
3. **P3. Position and shape first, hue second.** Every state has a shape of
   its own, and the bar must still read through a greyscale filter. Red
   means "act now" and nothing else.
4. **P4. Fixed places.** A slot never moves; what changes is how prominent
   it is.
5. **P5. Two layers.** A mark at a glance, words on a click.
6. **P6. The same on every output.** Each bar shows the workspaces of
   all outputs, in one group per output.
7. **P7. No idle work.** Frame-clock ticks only for a single move. A
   repeating timer is aimed at the next moment something changes, and lives
   only while its condition holds. A new poll needs a written reason.
8. **P8. Nothing needs a hover.** Every popover opens by click, and the bar
   itself always carries enough to decide.
9. **P9. "No data" is a state of its own.** Unknown or missing status never
   looks like a known one.
10. **P10. Every signal has an end.** No loud state without the condition
    that clears it (the table below). Focusing the workspace is the usual one.

## Layout

One opaque card per output, at the bottom, 38 px high. Its alpha stays 1 and
marks come and go with a 200 ms Revealer inside it, so the compositor's glass
behind it never has to appear or vanish.

- **Left:** the start button and the workspaces.
- **Centre: the decision slot.** Empty means nothing needs you. Its one
  occupant is the critical battery. The volume and brightness card interrupts
  for 1.5 s and gives the slot back; over a fullscreen window it is a card on
  the screen instead.
- **Right:** media, pins, messages, the tray, the hazard lane, battery
  and clock.
- **Messages:** one mark per chat client in
  `posture_base_core::clients::CLIENTS`, only while it runs or has something
  waiting. The number unread stands beside it in a neutral badge, never red.
  The tray leaves these clients out while the cluster is on.
- **Tray:** every StatusNotifierItem but the `Passive` ones.
- **Hazard lane:** no width while all is well.
- **Battery:** a dim glyph; a percentage and amber from 30 %, red from 15 %.

A click on a mark opens its popover, one kind of popover for all of them.

## What clears a signal

| Signal | Starts with | Clears when |
|---|---|---|
| battery critical | a nudge, red, the decision slot | the charger is connected |
| battery low | the percentage, amber | above 30 %, or charging |
| urgent workspace | a nudge of its button | the workspace gets focus |
| caffeine, a sway mode | a glyph, amber | it is switched off, or the mode is left |
| unread messages | a number beside the client | the client's window gets focus |
| volume, brightness | the card | 1.5 s |

## Cadence

Workspaces: sway events only. Battery and decision slot: every 30 s. Clock: once
a minute. Media: when the player changes, and once a second while its popover
is open. Hazards: events.

## Left out

- App glyphs in place of the workspace labels: hard to read at 10 px, and the
  labels are the key bindings in print.
- Popups for notifications or media in the centre: too many changes an hour.
- An animation when you switch workspace: it is the most frequent event there
  is. The width changes in one step.
- A media progress line, a breathing mark, a spinner while something works:
  motion for hours with nothing to act on.
