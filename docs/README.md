# Posture docs

Posture is the desktop shell made as a pair with the Poise compositor; it
runs on any sway-compatible window manager. It was called swaypplet until
December 2026, and commits and issues from before then use that name.

**Start with [ROADMAP.md](ROADMAP.md) for what comes next, and
[design-system.md](design-system.md) for how anything on screen is built.**

## Reference: how it works now

| Document | Covers |
|---|---|
| [INSTALL.md](INSTALL.md) | Installing Posture on NixOS, updating, going back, and what to do when something is wrong |
| [TOUR.md](TOUR.md) | Pictures of the parts that the README does not show |
| [COMMANDS.md](COMMANDS.md) | What each `posture` command does |
| [DEVELOPMENT.md](DEVELOPMENT.md) | The render harness, the checks and the crate layout |
| [design-system.md](design-system.md) | Tokens, modes, the wallpaper tint, glass, contrast, components, enforcement |
| [MOTION.md](MOTION.md) | Motion tokens and what each duration means |
| [SETTINGS.md](SETTINGS.md) | The settings store, its layers and the panes |
| [LAUNCHER.md](LAUNCHER.md) | The launcher: sources, ranking, prefixes and keys |
| [BAR.md](BAR.md) | The bar's rules (P1 to P10), its layout and what clears each signal |
| [AUTH_CARD.md](AUTH_CARD.md) | The password, fingerprint and face card shared by the lock screen and polkit |
| [LOCK_TRANSITION.md](LOCK_TRANSITION.md) | The cross-fade between desktop and lock screen |
| [QUALITY.md](QUALITY.md) | Problem reports and crash reports, kept on this computer, and the Quality tab |
| [SHARING.md](SHARING.md) | The chooser for screen sharing |
| [LIVE_PICTURES.md](LIVE_PICTURES.md) | Live pictures of windows and workspaces: how they are made and what they cost |
| [LEAKS.md](LEAKS.md) | Widget and GPU memory leaks: the rule, the tests and the gauges |

## Plans

| Document | Covers |
|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | A review of the code's structure, the target and the order to get there |
| [ROADMAP.md](ROADMAP.md) | What is next (ranked), and what was rejected and why |

## Tools

Every one that boots a nested sway does it in a session of its own
(`dev/private-session.sh`): runtime directory, bus without services, and
copies of the panel's cache and state, so a run changes nothing in yours.
It draws in software, so that a run in the background cannot hold up the
desktop's frames; `PSTR_GPU=1` draws on the GPU. The tools that time frames
or count GPU buffers do so by themselves.

- `dev/frame-bench.sh`: frame timing for the transitions, per frame, from
  `POSTURE_FRAME_STATS` (`crates/base-gtk/src/frame_stats.rs`). `--gate` fails over the
  limits; `dev/gate.sh` runs it, before an install.
- `dev/hidden-buffers.sh`: GPU buffers the size of the screen that hidden
  surfaces still hold (docs/LEAKS.md, GPU memory). Fails on any.
- `dev/render.sh`, `dev/render-all.sh`: screenshots in a nested sway.
- `dev/filmstrip.sh`: every frame of one transition, as a contact sheet.

## Rules for this folder

- One list of future work: [ROADMAP.md](ROADMAP.md). A new idea goes there
  with a size and a reason, not into a new `*_IDEAS.md`.
- A page describes what the code does now. When a plan has shipped, delete it
  or turn it into such a page; git keeps the rest.
- A rejected idea moves to the roadmap's Rejected list with the reason.
