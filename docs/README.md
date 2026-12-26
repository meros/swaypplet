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
| [DEVELOPMENT.md](DEVELOPMENT.md) | The render harness, the checks and the crate layout |
| [design-system.md](design-system.md) | Tokens, modes, the wallpaper tint, glass, contrast, components, enforcement |
| [MOTION.md](MOTION.md) | Motion tokens and what each duration means |
| [SETTINGS.md](SETTINGS.md) | The settings store, its layers and the panes |
| [LAUNCHER.md](LAUNCHER.md) | The launcher: sources, ranking, prefixes and keys |
| [BAR_VISION.md](BAR_VISION.md) | The bar's principles (P1–P10) and its layout; the code cites it throughout |
| [AUTH_CARD.md](AUTH_CARD.md) | The password, fingerprint and face card shared by the lock screen and polkit |
| [LOCK_TRANSITION.md](LOCK_TRANSITION.md) | The cross-fade between desktop and lock screen: built, with what is still unverified |
| [QUALITY.md](QUALITY.md) | Problem reports and crash reports, kept on this computer, and the Quality tab |
| [LEAKS.md](LEAKS.md) | Widget and GPU memory leaks: the rule, the tests and the gauges |

## Plans

| Document | Covers |
|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | A review of the code's structure, the target and the order to get there |
| [ROADMAP.md](ROADMAP.md) | What is in progress, what is next (ranked), and what was rejected and why |

## Research

| Document | Covers |
|---|---|
| [research/liquid-glass.md](research/liquid-glass.md) | The liquid-glass optics the compositor's shader follows |
| [research/adaptive-glass.md](research/adaptive-glass.md) | Glass that responds to its backdrop, beyond the photochromic term |
| [research/display-profiles.md](research/display-profiles.md) | Display profiles in the process, replacing kanshi |
| [research/scatter-reveal.md](research/scatter-reveal.md) | The gather and disperse reveal, an experiment |
| [research/reactive-state-store.md](research/reactive-state-store.md) | Why there is no state daemon, and what to publish instead |
| [research/passkey-cable.md](research/passkey-cable.md) | Why phone-as-passkey unlock (caBLE) is not built: the investigation |

## Prior art

| Document | Covers |
|---|---|
| [prior-art/README.md](prior-art/README.md) | 332 entries on shells, mobile UI, launchers, Wayland, theming, notifications and motion: what worked, what failed, and what posture takes from it. [INDEX.md](prior-art/INDEX.md) lists every entry |

## History

| Document | Covers |
|---|---|
| [helm/README.md](helm/README.md) | The November 2026 redesign of the control panel (the Helm), from census to spec |
| [history/shell-ideas-2026-08.md](history/shell-ideas-2026-08.md) | The August 2026 shell pass: what shipped and why (clipboard, screenshots, zbus and PipeWire, keybinds) |

## Zoos

Static pages that show components and options side by side. Open them in a
browser.

| Page | Shows |
|---|---|
| [design-system-zoo.html](design-system-zoo.html) | The design system's tokens and components, dark and light |
| [component-zoo.html](component-zoo.html) | Component decisions with every option rendered |
| [alternatives-zoo.html](alternatives-zoo.html) | Layout decisions with both options rendered |
| [liquid-glass-zoo.html](liquid-glass-zoo.html) | Liquid-glass physics and material variants |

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
- A document whose plan has shipped either becomes reference (it describes
  what the code does) or moves to `history/`.
- A rejected idea moves to the roadmap's Rejected list with the reason.
