# Roadmap

**The one list of what posture builds next, ranked.** Each item says what
it is, why it is worth doing now, and where its detail lives. What shipped
is in the code and the git log; what was decided against is under
[Rejected](#rejected), with the reason, so it is not proposed again.

Sizes: S is a day or less, M a few days, L a week or more.

## Next

### 1. Shared-element motion between surfaces (M–L)

An element that lives in two places moves between them instead of fading
out in one and in at the other: a notification popup into the notification
centre, a bar segment into its panel section, a Super+Tab tile into the full
workspace. Two concrete pieces, smallest first:

- **Sliding focus caret** (S). A 3 px accent caret under the workspace
  buttons slides to the focused one over `move` (300 ms); task workspaces
  colour it with their categorical colour. Needs `SlideBin` to take a 2-axis
  offset, which the tile piece also needs. [BAR](BAR.md) leaves
  room for it.
- **Workspace tile to workspace** (L). Super+Tab's chosen tile grows into
  the real workspace. Uses the per-output node restriction swayfx already
  has for the switcher strip.

Why now: the motion tokens (`move`, `travel`) and `anim::Reveal` exist, and
the design system says what each duration means, so this is the last
motion piece without a home.

### 2. The overview with a real start (L)

A long Super hold opens a full-screen overlay whose first frame is an output
capture, identical to the screen; the windows then fly from their real
positions into a grid of workspaces. Needs the dmabuf capture path first
(`GdkDmabufTextureBuilder`, gtk4 `v4_16`): full-size frames through shm cost
a CPU copy and a box filter each, which the Super+Tab tiles can afford and a
full screen cannot. Builds on item 1's motion.

### 3. Emoji and character picker that types (M)

`zwp_input_method_manager_v2` and `zwp_virtual_keyboard_manager_v1` are
both advertised, so the picker inserts into the focused surface instead of
going through the clipboard. The dmenu chassis is most of the UI. Could
also be a launcher prefix.

## Candidates

Not yet ranked against the items above.

| Candidate | Size | Why |
|---|---|---|
| Per-app demotion of critical ("this app's critical is not critical"): the rest of the interruption levels shipped with quiet by context | S | freedesktop has no entitlement gate, so some apps send critical for trivia |
| The lock screen's summary row for quiet by context: the "N while you were presenting" count, per app, under the clock | S | the one part of the context item not built; the card covers the unlocked case |
| Frame gate v2: lateness relative to refresh, per-animation tags, the compositor's render time, the shipped glass settings, a cold first open | S–M | the gate should say who dropped the frame |
| Launcher learns (prefix → item), fallback rows, per-row actions, `nucleo` fuzzy matching | S–M each | fewer keys to what you use most |
| A solid twin of the glass for Reduce Transparency, high contrast and power saving | M | Apple and Microsoft both keep one |
| Export the tokens (base16, libadwaita `gtk.css`, Qt palette, ANSI) so terminals and apps follow | M | the apps already follow the mode and accent, not the colours |
| Velocity kept when an animation is interrupted (`Reveal` keeps position only) | M | interruptions read as a jolt |
| `ext-background-effect-v1` in the swayfx patch: per-card blur regions | L | fixes frost on transparent gaps; KWin, niri, Mutter have it |
| `xdg-activation-v1` tokens from the launcher, pins and notification actions | S | correct focus for what posture raises |

### Glass that answers to a busy backdrop

The photochromic term already follows how bright the backdrop is, but not how
busy it is. One experiment is worth running: four more samples in the
compositor's shader that add frost and body over a busy backdrop and nothing
over a flat one, so every contrast test holds. Stop if text does not get
clearly easier to read. Not worth it: reading the picture back per surface, or
a card that flips between dark and light by itself.

## Rejected

Each was proposed at least once. The reason is why it stays out.

- **Bar-to-panel morph** (the panel card growing out of the start
  button). Tried and dropped.
- **Weather, calendar, agenda, clock calendar popover.** A network poll or a
  per-minute tick for a surface opened twice a day (docs/BAR.md P7).
- **Notification bell with an unread badge.** A count on the bar is colour
  and change at rest; docs/BAR.md P1 keeps the nominal bar still. DND lives
  in the panel, and quiet by context (`crates/notifyd/src/context.rs`)
  switches it by itself.
- **Bar toggle segments (night light, caffeine) on the bar.** Bar width is
  for state, not controls; the panel holds the tiles.
- **Media playback underline and hover controls on the bar.** Continuous
  motion for a state that needs no action, and controls reachable only by
  hover (docs/BAR.md P2, P8). The media popover has seek and controls.
- **Indeterminate working arc and breathing pulses.** Frame-clock loops for
  hours (docs/BAR.md P2).
- **Per-app context segment.** Reshapes the bar on the most frequent event
  in the workflow.
- **Clipboard persistence across restarts.** How clipboard managers leak
  passwords to disk. Revisit only with an encryption story.
- **Image entries in clipboard history.** A real want, but the preview,
  memory cap and eviction are a separate design; not worth it yet.
- **A daemon that holds all shared state.** One more process the lock screen
  would depend on. D-Bus properties, as the presence sensor publishes them,
  already give one owner, a snapshot and change events.
- **Unlocking with a passkey on a phone** (CTAP hybrid). It works, but Android
  does not send the linking data a computer needs to reconnect, so every
  unlock would need a new QR scan.
- **Matching the display to a profile outside the panel** (kanshi). The panel
  does it over `zwlr_output_manager_v1`, which reports a failed change; sway's
  IPC does not.
