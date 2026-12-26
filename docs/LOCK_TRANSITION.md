# Lock transition

A true cross-fade between the desktop and the lock screen, in both
directions: the real desktop, drawn live, dissolves into the real lock
screen. No screenshot of the session, and no fade to black.

The compositor has to help. It answers sway's `lock_fade on|off <ms>` command,
keeps the desktop visible under the lock surface, and sends `locked` once that
surface is opaque on every output. A compositor without it answers "unknown
command", and the lock then cuts instead of fading.

## Why the locker starts early

The transition is gated on one number: `T₀`, the time from the lock request to
the locker's first painted frame. The compositor holds the desktop visible and
defers `locked` until the lock surface is opaque, so `T₀` is exactly how long
the user stares at an unchanged desktop after pressing Super+L. The design
budgets 250 ms for it before falling back to today's hard cut.

Measured with `stage()` (`crates/lock/src/lib.rs`), nested sway on the **wayland**
backend so GTK used the real GPU and the Vulkan renderer:

```
entry                     0 ms
gtk init                 21 ms
css                      86 ms
monitor 1: built        103 ms      widget tree: 17 ms
monitor 1: assigned     984 ms      <-- 881 ms
monitor 2: built        985 ms
monitor 2: assigned     996 ms      <-- 11 ms
FIRST FRAME painted    1020 ms
```

`T₀ ≈ 1.0 s`, and **881 ms of it is a single call**:
`gtk_session_lock_instance_assign_window_to_monitor`, which ends by calling
`gtk_window_present()` itself (`gtk4-session-lock.c:260-317`).

What it is not, each ruled out by measurement:

- **Not the renderer.** `GSK_RENDERER=vulkan|ngl|cairo` gives 817 / 828 / 835
  ms. Pure software costs the same as Vulkan.
- **Not accessibility.** `GTK_A11Y=none` gives 883 ms, and the a11y bus is
  running in the real session anyway.
- **Not the wallpaper.** The 4K JPEG decode is 41-61 ms.
- **Not fontconfig.** The cache is warm and `fc-match` is fast.
- **Not waiting on the compositor.** Sampling `/proc/PID/stat` through the gap
  shows `state=R`, ~1.05 CPU-seconds accumulated across threads, `wchan =
  futex_do_wait`. It is genuine multi-threaded computation.

Two facts settle the design:

1. **It is one-time per process.** The second monitor's lock surface costs
   11 ms against the first one's 881 ms.
2. **It is not lock-specific.** Presenting a throwaway 1×1 layer-shell window
   before `instance.lock()` makes both real lock surfaces cost 14 ms and 15 ms
   — but the throwaway window then pays 1774 ms itself. It is generic
   first-GTK-window cost, and it is paid by whoever presents first.

So warming up inside the locker only moves the cost, and the process has to
exist before the lock.

## How it works

The locker is still **one lock per process**; it is simply born early.

- `posture lock` with `POSTURE_LOCK_WAIT=1` presents a 1×1 transparent
  background-layer window to absorb the first-window cost, destroys it, prints
  `READY`, and blocks reading stdin until it gets `LOCK <reason>`
  (`crates/lock/src/lib.rs`, `warm_and_wait`).
- The supervisor keeps one armed child in `ARMED` and hands it the reason on
  stdin (`crates/idle/src/locker.rs`, `prewarm` / `take_armed`). The idle manager arms
  one at startup and another after every `LockerGone`.
- The reason comes on the `LOCK` line, since the process exists before anyone
  knows why the next lock will happen. A `posture lock` started directly reads
  it from the environment.
- stdin stays open for the life of the lock. Before a sleep the supervisor
  writes `HOLD`, and the locker answers `HELD` (it accepts no unlock until
  `FREE`) unless it had already printed `UNLOCKING`. The sleep inhibitor is
  released on `LOCKED` plus `HELD`, never on a lock that is on its way out
  (`crates/base-core/src/lock_proto.rs`).

Measured end to end, nested sway:

```
warm: done            1948 ms      absorbed while idle
lock commanded        3970 ms
  build                 17 ms
  assign                15 ms
  present -> frame      31 ms
FIRST FRAME painted   4035 ms      T₀ = 65 ms
```

Costs:

- **113 MB RSS** for the parked process (`VmRSS` while blocked on stdin). The
  panel is ~50 MB. This is the price of the warm-up and it is paid for the
  whole time the session is unlocked.
  Measured again 2026-12-13 (nested, two 2x outputs): RSS 116 MB but PSS
  62 MB, 38 MB of it anonymous, and 0.3 wakeups a second while parked, so it
  costs memory and nothing else. It exits on unlock (one lock per process).
- **Locked and idle is still.** The armed fingerprint field's breathing loop
  used to run for the whole lock, a frame per output per refresh: ~250
  wakeups a second with a second monitor attached. It now holds on its
  resting frame 10 s after arming or the last input (`ARMED_BREATHES`,
  crates/auth-card), and input brings it back. Headless, two outputs: 126/s
  before, 0.12/s after.
- **Fallbacks are all cold, never broken.** No armed child, a child that died
  while parked, or a broken stdin pipe each fall through to spawning the old
  way. A crash-relaunch mid-lock also spawns cold, deliberately: it is the rare
  path and holding a spare for it would mean a second parked process.

Security position: the locker already runs as the user and can lock the session
at any time, so a parked one grants it nothing it did not have. It holds no
secrets before the lock it was spawned for.

## Count commits, not frames

The ramp value is `wp_alpha_modifier_v1` multiplier state, which is
double-buffered: it reaches the compositor only on the surface's next
`wl_surface.commit`. A lock surface may not be committed by hand
(`null_buffer`, `dimensions_mismatch`, both fatal), so `fade.rs` asks GTK for
the commit with `queue_draw` and rides GTK's own. **GTK produces no frame when
the render node tree is identical to the last one**, and a lock screen at rest
is pixel-identical frame to frame — the more so since `.lock-crossfade
.lock-card { animation: none }` removed the card's entrance.

Measured on the real session with `WAYLAND_DEBUG=1`:

```
entrance 356 ms:  38 multipliers set,  11 commits
    143 ms  COMMIT          <- last one for 185 ms
    145 ms  mult 0.220
    ...     0.25 ... 0.97 set, none of it leaving the client
    328 ms  COMMIT          <- screen jumps 0.22 -> 0.97
```

The screen held at a fifth opacity for 185 ms and then snapped to full. The
frame clock, meanwhile, was flawless: `after-paint` fired 20 times at a 16 ms
median, because GTK runs the frame cycle whether or not it draws. **Counting
frames measures nothing here; count commits.**

The fix is `SurfaceSet::pulse` — one pixel in the corner, alternating between
two alphas a 255th apart, invalidated on every broadcast. GSK sees a changed
node, damages it, and commits. Nested headless, same binary, same ramp:

```
before:  10 frames the compositor could act on, ramp visibly stalls at 0.28
after:   23 frames, one every 16.3 ms, 0.000 -> 1.000, biggest step 0.080
damage:  (0,0,1,1) per frame, and nothing else after the card settles
```

## How to check it

1. Lock. The desktop should dissolve into the lock screen over about 300 ms.
   Nothing flashes black, and the lock screen never appears at full opacity
   and then fades.
2. Unlock. The desktop should already be drawn when it becomes visible.
3. `journalctl --user -t posture-idle -g lock_fade` should be silent.
   "compositor has no lock_fade; cutting" means the compositor lacks the
   command.
4. Close the lid and open it. This path does not fade on purpose
   (`locker.rs` sends `nofade` for `sleep`), so that sleep is not delayed.

`POSTURE_LOCK_FADE=0` in the locker's environment turns the fade off.

Not tested: a 4K external screen, and the fade itself with more than one
screen. Test in a headless session (`dev/render.sh`): a nested compositor in a
window looks just like the real lock screen.

## Decisions already taken

- **No screenshot of the desktop.** hyprlock's approach: capture the session
  before locking and cross-fade against the image. Rejected because the locker
  would hold a full-resolution picture of the unlocked session for the whole
  locked period, with no memory hardening, and it delays the lock by the
  capture round trip.
- **No `session_lock_xray`.** Hyprland's escape hatch keeps rendering the
  desktop under a translucent lock surface for the entire lock. Off by default
  there for good reason.
- **`locked` is deferred rather than sent early.** `ext-session-lock-v1` requires that `locked` not be
  sent until a locked frame has been presented on every output, and stock sway
  sends it synchronously before any lock surface exists (`sway/lock.c:301`).
- **The unlock fade accepts a bounded deviation.** Normal surfaces are
  composited while `locked` is still in force, for ~285 ms, entered only after
  successful authentication and with input still routed to the lock client.
  Revealing the desktop early to someone who just authenticated is not an
  exposure; the blanking requirement exists to stop showing the session to
  someone who has not.

## The card must not move while the fade plays

A cross-fade can carry a card onto the screen. It cannot carry a card that
changes shape halfway through, and the lock card used to change shape twice on
every entrance: the fingerprint pill appeared when fprintd finished claiming
the reader (a few hundred milliseconds in, squarely inside the fade), and the
status and Caps Lock rows appeared and vanished under it afterwards. Each
arrival grew the card downward and re-centred the whole column, so the thing
the fade was ramping up was also sliding around.

The rule now, stated in `docs/AUTH_CARD.md` and kept by `crates/ui/src/auth_field.rs`:
**a card's geometry is decided when it
is built and never changes again.** Anything that can arrive late is laid out
from the first frame and only painted or not — a fingerprint pill in a
reserved row, one message line carrying the status and the Caps Lock warning
between them. Anything that genuinely differs card to card (a greeter's
user row, a polkit identity picker, whether there is a fingerprint reader
on this machine at all) is settled *before* the surface is presented, where a
size change costs nothing.

That last one is why the lock's warm-up asks fprintd whether this user has
enrolled prints (`fp::self_enrolled_blocking`) alongside the user list: the
answer decides whether there is a fingerprint row at all, and it has to be
known before the card exists rather than when the reader reports in.

Verify with the render harness — the card's bounding box must be identical in
every one of these:

    for st in "" fp fp,error fp,face; do
      POSTURE_PREVIEW_LOCK_STATE="$st" dev/render.sh --mode preview:lock --out /tmp/lock-$st.png
    done

`POSTURE_PREVIEW_CAPS=1` adds the Caps Lock line (headless sway has no
keyboard to latch), and `POSTURE_PREVIEW_POLKIT_STATE` does the same job for
`--mode preview:polkit`.
